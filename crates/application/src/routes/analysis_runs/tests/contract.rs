use std::sync::{Arc, atomic::Ordering};

use axum::{
    body::{Body, to_bytes},
    extract::{Path as AxumPath, State},
    http::{Method, Request, StatusCode, header},
    response::IntoResponse as _,
};
use tower::ServiceExt as _;
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisRun, AnalysisRunDetail, AnalysisRunStage, AnalysisRunStatus, DemoStatus, MatchAnalysis,
};

use crate::AppState;

use super::super::runner::start_analysis_run;
use super::{BlockingAnalysis, demo, round_replay_artifact, wait_for_terminal};

#[tokio::test]
async fn exact_run_round_replay_route_returns_the_versioned_bounded_envelope() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let directory = tempfile::TempDir::new().unwrap();
    let run_id = Uuid::new_v4();
    let response = crate::build_dispatcher(
        AppState::new(storage, directory.path().join("data"))
            .with_analysis(Arc::new(BlockingAnalysis::default())),
    )
    .oneshot(
        Request::builder()
            .uri(format!(
                "/api/analysis-runs/{run_id}/replay/rounds/20/replay.bin"
            ))
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/vnd.vibe-cs.round-replay"
    );
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(&bytes[..4], b"RRPL");
    assert_eq!(u16::from_le_bytes(bytes[4..6].try_into().unwrap()), 4);
    assert_eq!(u16::from_le_bytes(bytes[6..8].try_into().unwrap()), 0);
    let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    assert_eq!(length, bytes.len() - 12);
    let artifact: vibe_cs_domain::RoundReplayArtifact =
        rmp_serde::from_slice(&bytes[12..]).unwrap();
    assert_eq!(artifact.metadata.producer_run_id, run_id);
    assert_eq!(artifact.metadata.round, 20);
    assert_eq!(
        artifact.dynamic_props,
        round_replay_artifact(run_id, 20).dynamic_props
    );
}

#[tokio::test]
async fn exact_run_replay_uses_the_shared_arpl_encoder() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let directory = tempfile::TempDir::new().unwrap();
    let run_id = Uuid::new_v4();
    let response = crate::build_dispatcher(
        AppState::new(storage, directory.path().join("data"))
            .with_analysis(Arc::new(BlockingAnalysis::default())),
    )
    .oneshot(
        Request::builder()
            .uri(format!("/api/analysis-runs/{run_id}/replay.bin"))
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/vnd.vibe-cs.replay"
    );
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(&bytes[..8], b"ARPL\x0e\0\x01\0");
    let mut decoded = Vec::new();
    std::io::Read::read_to_end(
        &mut flate2::read::ZlibDecoder::new(&bytes[16..]),
        &mut decoded,
    )
    .unwrap();
    let cache_len = u32::from_le_bytes(decoded[..4].try_into().unwrap()) as usize;
    let cache: crate::ReplayCacheMetadata =
        serde_json::from_slice(&decoded[4..4 + cache_len]).unwrap();
    assert_eq!(cache.key, Some(run_id.to_string()));
    let offset = 4 + cache_len;
    let fidelity_len = u32::from_le_bytes(decoded[offset..offset + 4].try_into().unwrap()) as usize;
    let fidelity: vibe_cs_domain::ReplayFidelityMetadata =
        serde_json::from_slice(&decoded[offset + 4..offset + 4 + fidelity_len]).unwrap();
    assert_eq!(fidelity.start_tick, 100);
    assert_eq!(fidelity.end_tick, 100);
    assert_eq!(fidelity.frame_count, 1);
}

#[tokio::test]
async fn accepted_request_does_not_own_or_cancel_the_background_analysis() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(BlockingAnalysis::default());
    let directory = tempfile::tempdir().unwrap();
    let state = AppState::new(storage.clone(), directory.path().join("data"))
        .with_analysis(analysis.clone());

    let response = start_analysis_run(State(state.clone()), AxumPath(demo_id.to_string()))
        .await
        .expect("accepted")
        .into_response();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        analysis.entered.notified(),
    )
    .await
    .expect("analysis entered");
    let runs = storage.list_analysis_runs(demo_id).await.unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].stage, AnalysisRunStage::ParserRunning);

    let duplicate = start_analysis_run(State(state), AxumPath(demo_id.to_string()))
        .await
        .expect("duplicate accepted")
        .into_response();
    assert_eq!(duplicate.status(), StatusCode::ACCEPTED);
    assert_eq!(analysis.calls.load(Ordering::SeqCst), 1);

    analysis.release.notify_one();
    let detail = wait_for_terminal(&storage, runs[0].id).await;
    assert_eq!(detail.run.status, AnalysisRunStatus::Completed);
    assert!(detail.result_available);
    assert_eq!(analysis.validations.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn dispatcher_exposes_only_the_current_analysis_run_http_contract() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(BlockingAnalysis::default());
    let directory = tempfile::tempdir().unwrap();
    let dispatcher = crate::build_dispatcher(
        AppState::new(storage.clone(), directory.path().join("data"))
            .with_analysis(analysis.clone()),
    );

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
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);
    let accepted: AnalysisRun =
        serde_json::from_slice(&to_bytes(accepted.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(accepted.demo_id, demo_id);
    assert_eq!(accepted.status, AnalysisRunStatus::Queued);
    assert_eq!(accepted.stage, AnalysisRunStage::ValidatingInput);
    assert_eq!(accepted.input_sha256, None);
    assert_eq!(accepted.input_size, None);

    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        analysis.entered.notified(),
    )
    .await
    .expect("analysis entered");
    let active = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/demos/{demo_id}/analysis-runs/active"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(active.status(), StatusCode::OK);
    let active: AnalysisRunDetail =
        serde_json::from_slice(&to_bytes(active.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(active.run.id, accepted.id);
    assert_eq!(active.run.stage, AnalysisRunStage::ParserRunning);
    assert_eq!(active.events.len(), 3);
    assert!(!active.result_available);

    let detail = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/analysis-runs/{}", accepted.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(detail.status(), StatusCode::OK);
    let detail: AnalysisRunDetail =
        serde_json::from_slice(&to_bytes(detail.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(detail.run.id, accepted.id);

    let unavailable_result = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/analysis-runs/{}/result", accepted.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unavailable_result.status(), StatusCode::NOT_FOUND);

    let invalid = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/analysis-runs/not-a-uuid")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let retired = dispatcher
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/demos/{demo_id}/analysis"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(retired.status(), StatusCode::METHOD_NOT_ALLOWED);

    analysis.release.notify_one();
    let terminal = wait_for_terminal(&storage, accepted.id).await;
    assert_eq!(terminal.run.status, AnalysisRunStatus::Completed);

    let result = crate::build_dispatcher(
        AppState::new(storage, directory.path().join("result-data")).with_analysis(analysis),
    )
    .oneshot(
        Request::builder()
            .uri(format!("/api/analysis-runs/{}/result", accepted.id))
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(result.status(), StatusCode::OK);
    let result: MatchAnalysis =
        serde_json::from_slice(&to_bytes(result.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(result.demo_id, demo_id);
}

#[tokio::test]
async fn exact_cancel_waits_for_the_owner_and_persists_cancelled_without_a_result() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let demo = demo();
    let demo_id = demo.id;
    storage.put_demo(demo).await.unwrap();
    let analysis = Arc::new(BlockingAnalysis::default());
    let directory = tempfile::tempdir().unwrap();
    let dispatcher = crate::build_dispatcher(
        AppState::new(storage.clone(), directory.path().join("data"))
            .with_analysis(analysis.clone()),
    );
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

    let cancelled = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        dispatcher.clone().oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/analysis-runs/{}/cancel", accepted.id))
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await
    .expect("cancel owner stopped")
    .unwrap();

    assert_eq!(cancelled.status(), StatusCode::OK);
    let cancelled: AnalysisRunDetail =
        serde_json::from_slice(&to_bytes(cancelled.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(cancelled.run.id, accepted.id);
    assert_eq!(cancelled.run.status, AnalysisRunStatus::Cancelled);
    assert_eq!(cancelled.run.stage, AnalysisRunStage::Cancelled);
    assert_eq!(cancelled.run.error, None);
    assert!(!cancelled.result_available);
    assert_eq!(
        cancelled.events.last().unwrap().message_code,
        vibe_cs_domain::AnalysisRunEventCode::Cancelled
    );
    assert_eq!(
        cancelled.events.last().unwrap().detail.as_deref(),
        Some("analysis_cancelled_by_user")
    );
    assert!(
        storage
            .get_analysis_for_run(accepted.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        storage.get_demo(demo_id).await.unwrap().unwrap().status,
        DemoStatus::Discovered
    );
}
