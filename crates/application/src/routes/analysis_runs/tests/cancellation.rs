use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use tower::ServiceExt as _;
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRun, AnalysisRunDetail, AnalysisRunStage, AnalysisRunStatus,
    DemoRecord, DomainError, HeatPoint, MatchAnalysis,
};

use crate::{AnalysisCancellation, AnalysisProgressReporter, AppState};

use super::super::runner::ensure_not_cancelled;
use super::demo;

#[tokio::test]
async fn cancel_route_is_idempotent_only_for_cancelled_and_rejects_other_exact_states() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let mut records = (0..5)
        .map(|index| {
            let mut record = demo();
            record.id = Uuid::new_v4();
            record.path = format!("C:/matches/cancel-contract-{index}.dem");
            record.file_name = format!("cancel-contract-{index}.dem");
            record.content_sha256 = Some(format!("{:064x}", index + 1));
            record
        })
        .collect::<Vec<_>>();
    let cancelled_demo = records.remove(0);
    let failed_demo = records.remove(0);
    let interrupted_demo = records.remove(0);
    let completed_demo = records.remove(0);
    let active_demo = records.remove(0);
    storage
        .put_demos(vec![
            cancelled_demo.clone(),
            failed_demo.clone(),
            interrupted_demo.clone(),
            completed_demo.clone(),
            active_demo.clone(),
        ])
        .await
        .unwrap();

    let cancelled = storage
        .start_analysis_run(cancelled_demo.id)
        .await
        .unwrap()
        .run;
    storage.cancel_analysis_run(cancelled.id).await.unwrap();
    let failed = storage
        .start_analysis_run(failed_demo.id)
        .await
        .unwrap()
        .run;
    storage
        .fail_analysis_run(
            failed.id,
            "parser failed".to_owned(),
            vibe_cs_domain::JobFailureCode::DependencyFailed,
        )
        .await
        .unwrap();
    let interrupted = storage
        .start_analysis_run(interrupted_demo.id)
        .await
        .unwrap()
        .run;
    assert_eq!(storage.recover_orphaned_analysis_runs().await.unwrap(), 1);
    let completed = storage
        .start_analysis_run(completed_demo.id)
        .await
        .unwrap()
        .run;
    let fingerprint = AnalysisInputFingerprint {
        sha256: completed_demo.content_sha256.clone().unwrap(),
        size: completed_demo.file_size,
    };
    storage
        .bind_analysis_run_input(completed.id, fingerprint.clone())
        .await
        .unwrap();
    storage
        .mark_analysis_parser_started(completed.id)
        .await
        .unwrap();
    storage
        .mark_analysis_input_revalidation_started(completed.id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(completed.id)
        .await
        .unwrap();
    storage
        .complete_analysis_run(
            completed.id,
            MatchAnalysis {
                demo_id: completed_demo.id,
                map_name: "de_mirage".to_owned(),
                tick_rate: 64.0,
                duration_seconds: 1.0,
                verified_total_ticks: None,
                timeline_events: std::collections::BTreeMap::new(),
                teams: Vec::new(),
                players: Vec::new(),
                rounds: Vec::new(),
                highlights: Vec::new(),
            },
            fingerprint,
        )
        .await
        .unwrap();
    let active = storage
        .start_analysis_run(active_demo.id)
        .await
        .unwrap()
        .run;

    let directory = tempfile::tempdir().unwrap();
    let dispatcher = crate::build_dispatcher(AppState::new(storage, directory.path().join("data")));
    let cancelled_response = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/analysis-runs/{}/cancel", cancelled.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cancelled_response.status(), StatusCode::OK);
    let detail: AnalysisRunDetail = serde_json::from_slice(
        &to_bytes(cancelled_response.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(detail.run.status, AnalysisRunStatus::Cancelled);
    assert!(!detail.result_available);

    for run_id in [failed.id, interrupted.id, completed.id, active.id] {
        let response = dispatcher
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/api/analysis-runs/{run_id}/cancel"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }
}

#[derive(Debug, Default)]
struct CancellationRacingParserFailure {
    entered: tokio::sync::Notify,
    cancellation_seen: tokio::sync::Notify,
    allow_failure: tokio::sync::Notify,
}

#[async_trait]
impl crate::AnalysisPort for CancellationRacingParserFailure {
    async fn validate_input(
        &self,
        demo: DemoRecord,
        cancellation: AnalysisCancellation,
    ) -> Result<AnalysisInputFingerprint, DomainError> {
        ensure_not_cancelled(&cancellation)?;
        Ok(AnalysisInputFingerprint {
            sha256: demo.content_sha256.unwrap(),
            size: demo.file_size,
        })
    }

    async fn analyze(
        &self,
        _demo: DemoRecord,
        progress: Arc<dyn AnalysisProgressReporter>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        progress.parser_started().await?;
        self.entered.notify_one();
        cancellation.cancelled().await;
        self.cancellation_seen.notify_one();
        self.allow_failure.notified().await;
        Err(DomainError::Internal(
            "parser failed concurrently with cancellation".to_owned(),
        ))
    }

    async fn replay(&self, _: DemoRecord) -> Result<crate::ReplayPayload, DomainError> {
        unreachable!()
    }
    async fn heatmap(&self, _: DemoRecord) -> Result<Vec<HeatPoint>, DomainError> {
        unreachable!()
    }
    async fn replay_cache_status(&self) -> Result<crate::ReplayCacheStatus, DomainError> {
        unreachable!()
    }
    async fn clear_replay_cache(&self) -> Result<crate::ReplayCacheCleanup, DomainError> {
        unreachable!()
    }
}

#[tokio::test]
async fn cancellation_claim_wins_over_a_parser_error_ready_before_settlement() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(CancellationRacingParserFailure::default());
    let directory = tempfile::tempdir().unwrap();
    let state = AppState::new(storage.clone(), directory.path().join("data"))
        .with_analysis(analysis.clone());
    let dispatcher = crate::build_dispatcher(state.clone());
    let accepted = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/demos/{demo_id}/analysis-runs"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let accepted: AnalysisRun =
        serde_json::from_slice(&to_bytes(accepted.into_body(), 64 * 1024).await.unwrap()).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        analysis.entered.notified(),
    )
    .await
    .expect("parser entered");

    let cancel_dispatcher = dispatcher.clone();
    let cancel = tokio::spawn(async move {
        cancel_dispatcher
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/api/analysis-runs/{}/cancel", accepted.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        analysis.cancellation_seen.notified(),
    )
    .await
    .expect("cancellation won the registry phase");
    analysis.allow_failure.notify_one();

    let response = tokio::time::timeout(std::time::Duration::from_secs(2), cancel)
        .await
        .expect("shared waiter must receive the durable winner")
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let detail: AnalysisRunDetail =
        serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(detail.run.status, AnalysisRunStatus::Cancelled);
    assert_eq!(
        detail
            .events
            .iter()
            .filter(|event| event.stage.is_terminal())
            .count(),
        1
    );
    assert!(!state.analysis_tasks.has_owner(accepted.id));
}

#[derive(Debug, Default)]
struct CleanupFailingAnalysis {
    entered: tokio::sync::Notify,
}

#[async_trait]
impl crate::AnalysisPort for CleanupFailingAnalysis {
    async fn validate_input(
        &self,
        demo: DemoRecord,
        cancellation: AnalysisCancellation,
    ) -> Result<AnalysisInputFingerprint, DomainError> {
        ensure_not_cancelled(&cancellation)?;
        Ok(AnalysisInputFingerprint {
            sha256: demo.content_sha256.unwrap(),
            size: demo.file_size,
        })
    }

    async fn analyze(
        &self,
        _demo: DemoRecord,
        progress: Arc<dyn AnalysisProgressReporter>,
        cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        progress.parser_started().await?;
        self.entered.notify_one();
        cancellation.cancelled().await;
        Err(DomainError::CleanupFailed(
            "exact worker request file is still locked".to_owned(),
        ))
    }

    async fn replay(&self, _: DemoRecord) -> Result<crate::ReplayPayload, DomainError> {
        unreachable!()
    }
    async fn heatmap(&self, _: DemoRecord) -> Result<Vec<HeatPoint>, DomainError> {
        unreachable!()
    }
    async fn replay_cache_status(&self) -> Result<crate::ReplayCacheStatus, DomainError> {
        unreachable!()
    }
    async fn clear_replay_cache(&self) -> Result<crate::ReplayCacheCleanup, DomainError> {
        unreachable!()
    }
}

#[tokio::test]
async fn cancellation_cleanup_failure_is_durable_failed_and_never_claimed_cancelled() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(CleanupFailingAnalysis::default());
    let directory = tempfile::tempdir().unwrap();
    let state = AppState::new(storage.clone(), directory.path().join("data"))
        .with_analysis(analysis.clone());
    let dispatcher = crate::build_dispatcher(state.clone());
    let accepted = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/demos/{demo_id}/analysis-runs"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let accepted: AnalysisRun =
        serde_json::from_slice(&to_bytes(accepted.into_body(), 64 * 1024).await.unwrap()).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        analysis.entered.notified(),
    )
    .await
    .expect("parser entered");

    let response = dispatcher
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/analysis-runs/{}/cancel", accepted.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let detail = storage
        .get_analysis_run(accepted.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.run.status, AnalysisRunStatus::Failed);
    assert_eq!(detail.run.stage, AnalysisRunStage::Failed);
    assert!(
        detail
            .run
            .error
            .as_deref()
            .is_some_and(|error| error.contains("cancellation cleanup failed"))
    );
    assert_eq!(
        detail.events.last().unwrap().message_code,
        vibe_cs_domain::AnalysisRunEventCode::Failed
    );
    assert!(!state.analysis_tasks.has_owner(accepted.id));
}
