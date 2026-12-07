use std::sync::{Arc, atomic::Ordering};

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
use super::{BlockingAnalysis, demo, wait_for_terminal};

#[derive(Debug, Default)]
struct StoppingAnalysis {
    entered: tokio::sync::Notify,
    cancellation_seen: tokio::sync::Notify,
    allow_stop: tokio::sync::Notify,
}

#[async_trait]
impl crate::AnalysisPort for StoppingAnalysis {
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
        self.allow_stop.notified().await;
        Err(DomainError::Conflict(
            "analysis_cancelled_by_user".to_owned(),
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
async fn disappearing_run_during_runtime_stop_releases_cancel_waiters_without_fabrication() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(StoppingAnalysis::default());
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
    .expect("runtime observed cancellation");
    assert!(storage.delete_demo(demo_id).await.unwrap());
    analysis.allow_stop.notify_one();

    let response = tokio::time::timeout(std::time::Duration::from_secs(2), cancel)
        .await
        .expect("cancel endpoint must not hang")
        .unwrap();
    assert!(!response.status().is_success());
    assert!(!state.analysis_tasks.has_owner(accepted.id));
    assert!(
        storage
            .get_analysis_run(accepted.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn cancellation_waiter_and_owner_survive_transient_storage_lock_until_durable_terminal() {
    let root = tempfile::tempdir().unwrap();
    let database_path = root.path().join("cancel-retry.sqlite");
    let storage = vibe_cs_storage::Storage::open(&database_path)
        .await
        .unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(StoppingAnalysis::default());
    let state =
        AppState::new(storage.clone(), root.path().join("data")).with_analysis(analysis.clone());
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
    .expect("runtime observed cancellation");

    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (unlock_tx, unlock_rx) = std::sync::mpsc::channel();
    let lock_path = database_path.clone();
    let connection_holder = tokio::task::spawn_blocking(move || {
        let connection = rusqlite::Connection::open(lock_path)?;
        connection.execute_batch("PRAGMA foreign_keys = ON; BEGIN EXCLUSIVE;")?;
        locked_tx.send(()).unwrap();
        unlock_rx.recv().unwrap();
        connection.execute_batch("ROLLBACK")?;
        Ok::<_, rusqlite::Error>(())
    });
    locked_rx.recv().unwrap();
    analysis.allow_stop.notify_one();

    tokio::time::sleep(std::time::Duration::from_secs(11)).await;
    assert!(
        !cancel.is_finished(),
        "waiter must span repeated busy timeouts"
    );
    assert!(
        state.analysis_tasks.has_owner(accepted.id),
        "owner must remain until Cancelled is durable"
    );

    unlock_tx.send(()).unwrap();
    connection_holder.await.unwrap().unwrap();
    let response = tokio::time::timeout(std::time::Duration::from_secs(7), cancel)
        .await
        .expect("cancel retry completion")
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let detail = storage
        .get_analysis_run(accepted.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.run.status, AnalysisRunStatus::Cancelled);
    assert!(!state.analysis_tasks.has_owner(accepted.id));
}

#[tokio::test]
async fn permanent_storage_corruption_releases_owner_at_an_explicit_health_boundary() {
    let root = tempfile::tempdir().unwrap();
    let database_path = root.path().join("corrupt-cancel.sqlite");
    let storage = vibe_cs_storage::Storage::open(&database_path)
        .await
        .unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(StoppingAnalysis::default());
    let state =
        AppState::new(storage.clone(), root.path().join("data")).with_analysis(analysis.clone());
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
    .expect("runtime observed cancellation");
    rusqlite::Connection::open(&database_path)
        .unwrap()
        .execute(
            "UPDATE analysis_runs SET document_json = '{' WHERE id = ?1",
            [accepted.id.to_string()],
        )
        .unwrap();
    analysis.allow_stop.notify_one();

    let response = tokio::time::timeout(std::time::Duration::from_secs(2), cancel)
        .await
        .expect("permanent corruption must not hot-loop")
        .unwrap();
    assert!(!response.status().is_success());
    assert!(!state.analysis_tasks.has_owner(accepted.id));
    let raw_status: String = rusqlite::Connection::open(database_path)
        .unwrap()
        .query_row(
            "SELECT status FROM analysis_runs WHERE id = ?1",
            [accepted.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        raw_status, "running",
        "corruption must not be fabricated away"
    );
}

#[tokio::test]
async fn aborting_the_http_waiter_while_claim_is_blocked_does_not_orphan_the_run() {
    let root = tempfile::tempdir().unwrap();
    let database_path = root.path().join("analysis.sqlite");
    let storage = vibe_cs_storage::Storage::open(&database_path)
        .await
        .unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(BlockingAnalysis::default());
    let state =
        AppState::new(storage.clone(), root.path().join("data")).with_analysis(analysis.clone());

    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let lock_path = database_path.clone();
    let connection_holder = tokio::task::spawn_blocking(move || {
        let connection = rusqlite::Connection::open(lock_path)?;
        connection.execute_batch("PRAGMA foreign_keys = ON; BEGIN EXCLUSIVE;")?;
        entered_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        connection.execute_batch("ROLLBACK")?;
        Ok::<_, rusqlite::Error>(())
    });
    entered_rx.recv().unwrap();

    let request_state = state.clone();
    let request = tokio::spawn(async move {
        start_analysis_run(State(request_state), AxumPath(demo_id.to_string())).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    request.abort();
    let _ = request.await;
    release_tx.send(()).unwrap();
    connection_holder.await.unwrap().unwrap();

    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        analysis.entered.notified(),
    )
    .await
    .expect("analysis entered after claim");
    let run_id = storage.list_analysis_runs(demo_id).await.unwrap()[0].id;
    analysis.release.notify_one();
    let detail = wait_for_terminal(&storage, run_id).await;
    assert_eq!(detail.run.status, AnalysisRunStatus::Completed);
    assert_eq!(analysis.calls.load(Ordering::SeqCst), 1);

    let duplicate = start_analysis_run(State(state), AxumPath(demo_id.to_string())).await;
    assert!(
        duplicate.is_err(),
        "completed analysis must not be started again"
    );
    assert_eq!(analysis.calls.load(Ordering::SeqCst), 1);
}
