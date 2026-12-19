use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    extract::{Path as AxumPath, State},
    http::{Method, Request, StatusCode},
};
use tower::ServiceExt as _;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRun, AnalysisRunStatus, DemoRecord, DomainError, HeatPoint,
    MatchAnalysis,
};

use crate::{AnalysisCancellation, AnalysisProgressReporter, AppState};

use super::super::runner::{ensure_not_cancelled, start_analysis_run};
use super::{demo, wait_for_terminal};

#[derive(Debug, Default)]
struct PanickingAnalysis;

#[async_trait]
impl crate::AnalysisPort for PanickingAnalysis {
    async fn validate_input(
        &self,
        demo: DemoRecord,
        _cancellation: AnalysisCancellation,
    ) -> Result<AnalysisInputFingerprint, DomainError> {
        Ok(AnalysisInputFingerprint {
            sha256: demo.content_sha256.unwrap(),
            size: demo.file_size,
        })
    }

    async fn analyze(
        &self,
        _demo: DemoRecord,
        progress: Arc<dyn AnalysisProgressReporter>,
        _cancellation: AnalysisCancellation,
    ) -> Result<MatchAnalysis, DomainError> {
        progress.parser_started().await?;
        panic!("parser task panic fixture")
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
async fn supervisor_terminalizes_an_inner_analysis_panic() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let state = AppState::new(storage.clone(), directory.path().join("data"))
        .with_analysis(Arc::new(PanickingAnalysis));

    start_analysis_run(State(state), AxumPath(demo_id.to_string()))
        .await
        .expect("accepted");
    let run_id = storage.list_analysis_runs(demo_id).await.unwrap()[0].id;
    let detail = wait_for_terminal(&storage, run_id).await;
    assert_eq!(detail.run.status, AnalysisRunStatus::Failed);
    assert!(
        detail
            .run
            .error
            .as_deref()
            .unwrap()
            .contains("stopped without a cleanup acknowledgement")
    );
    assert!(storage.get_analysis(demo_id).await.unwrap().is_none());
}

#[derive(Debug, Default)]
struct CancellationRacingPanicAnalysis {
    entered: tokio::sync::Notify,
    cancellation_seen: tokio::sync::Notify,
    allow_panic: tokio::sync::Notify,
}

#[async_trait]
impl crate::AnalysisPort for CancellationRacingPanicAnalysis {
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
        self.allow_panic.notified().await;
        panic!("parser panicked before cleanup acknowledgement")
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
async fn cancellation_concurrent_with_worker_panic_is_failed_never_cancelled() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(CancellationRacingPanicAnalysis::default());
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
    .expect("cancellation reached the worker");
    analysis.allow_panic.notify_one();

    // The cancellation path deliberately waits for panic cleanup and a
    // durable terminal write. Keep the assertion bounded without tying it
    // to a two-second hosted-runner scheduling window.
    let response = tokio::time::timeout(std::time::Duration::from_secs(10), cancel)
        .await
        .expect("panic cleanup boundary")
        .unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let detail = storage
        .get_analysis_run(accepted.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.run.status, AnalysisRunStatus::Failed);
    assert_eq!(
        detail.events.last().unwrap().message_code,
        vibe_cs_domain::AnalysisRunEventCode::Failed
    );
    assert!(!state.analysis_tasks.has_owner(accepted.id));
}
