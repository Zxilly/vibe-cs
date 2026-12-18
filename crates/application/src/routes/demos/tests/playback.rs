use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::DemoStatus;

use crate::{ApiJson, AppState};

use super::super::playback::{
    DemoPlaybackRequest, StopPlaybackRequest, play_demo, preflight_demo, stop_playback,
};
use super::super::scan::build_demo_record;

#[derive(Debug, Default)]
struct EchoIntegrations;

#[async_trait]
impl crate::IntegrationPort for EchoIntegrations {
    async fn request(
        &self,
        capability: &str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, vibe_cs_domain::DomainError> {
        if capability == "demo_stop" {
            Ok(json!({
                "stopped": true,
                "process_id": 7,
                "already_stopped": false,
            }))
        } else {
            Ok(json!({ "capability": capability, "request": request }))
        }
    }
}

#[derive(Debug, Default)]
struct BlockingIntegrations {
    play_entered: tokio::sync::Notify,
    play_release: tokio::sync::Notify,
    stop_entered: tokio::sync::Notify,
    stop_release: tokio::sync::Notify,
}

#[derive(Debug, Default)]
struct BlockingStopIntegrations {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    completed: tokio::sync::Notify,
    calls: AtomicUsize,
}

#[async_trait]
impl crate::IntegrationPort for BlockingStopIntegrations {
    async fn request(
        &self,
        capability: &str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, vibe_cs_domain::DomainError> {
        assert_eq!(capability, "demo_stop");
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(
            request
                .get("session_token")
                .and_then(serde_json::Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
                .is_some()
        );
        self.entered.notify_one();
        self.release.notified().await;
        self.completed.notify_one();
        Ok(json!({
            "stopped": true,
            "process_id": 7,
            "already_stopped": false,
        }))
    }
}

#[async_trait]
impl crate::IntegrationPort for BlockingIntegrations {
    async fn request(
        &self,
        capability: &str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, vibe_cs_domain::DomainError> {
        match capability {
            "demo_play" => {
                self.play_entered.notify_one();
                self.play_release.notified().await;
                Ok(json!({ "capability": capability, "request": request }))
            }
            "demo_stop" => {
                assert!(
                    request
                        .get("session_token")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|value| Uuid::parse_str(value).ok())
                        .is_some()
                );
                self.stop_entered.notify_one();
                self.stop_release.notified().await;
                Ok(json!({
                    "stopped": true,
                    "process_id": 7,
                    "already_stopped": false,
                }))
            }
            other => panic!("unexpected integration capability: {other}"),
        }
    }
}

#[tokio::test]
async fn playback_preflight_forwards_the_indexed_content_identity() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("playable.dem");
    std::fs::write(&path, b"PBDEMS2\0fixture!").expect("demo fixture");
    let mut demo = build_demo_record(&path.to_string_lossy(), "local")
        .await
        .expect("demo record");
    demo.status = DemoStatus::Ready;
    let expected_hash = demo.content_sha256.clone().expect("content hash");
    let demo_id = demo.id;
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    storage.put_demo(demo).await.expect("persist demo");
    let state = AppState::new(storage, directory.path().join("data"))
        .with_integrations(Arc::new(EchoIntegrations));

    let Json(response) = preflight_demo(
        State(state),
        AxumPath(demo_id.to_string()),
        ApiJson(DemoPlaybackRequest {
            start_tick: Some(4_096),
            player: Some("Player One".to_owned()),
            timescale: Some(0.5),
        }),
    )
    .await
    .expect("preflight route");

    assert_eq!(response["capability"], "demo_playback_preflight");
    assert_eq!(response["request"]["demo_id"], demo_id.to_string());
    assert_eq!(response["request"]["expected_sha256"], expected_hash);
    assert_eq!(response["request"]["start_tick"], 4_096);
    assert_eq!(response["request"]["player"], "Player One");
    assert_eq!(response["request"]["timescale"], 0.5);
}

#[tokio::test]
async fn playback_launch_is_rejected_while_recording_is_active() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().join("data"));
    *state.active_recording.lock().await = Some(Uuid::new_v4());

    let error = play_demo(
        State(state),
        AxumPath(Uuid::new_v4().to_string()),
        ApiJson(DemoPlaybackRequest::default()),
    )
    .await
    .expect_err("active recording must own the local game session");

    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn playback_lookup_failure_releases_the_prelaunch_reservation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().join("data"));

    let error = play_demo(
        State(state.clone()),
        AxumPath(Uuid::new_v4().to_string()),
        ApiJson(DemoPlaybackRequest::default()),
    )
    .await
    .expect_err("missing demo must fail before runtime launch");
    assert_eq!(error.into_response().status(), StatusCode::NOT_FOUND);

    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if state.runtime_session_snapshot().await.0 == "idle" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("prelaunch failure must release its session reservation");
    assert!(
        state
            .reserve_recording_session(Uuid::new_v4(), false)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn playback_reservation_wins_a_concurrent_recording_race() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("race.dem");
    std::fs::write(&path, b"PBDEMS2\0fixture!").expect("demo fixture");
    let mut demo = build_demo_record(&path.to_string_lossy(), "local")
        .await
        .expect("demo record");
    demo.status = DemoStatus::Ready;
    let demo_id = demo.id;
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    storage.put_demo(demo).await.expect("persist demo");
    let blocking = Arc::new(BlockingIntegrations::default());
    let state =
        AppState::new(storage, directory.path().join("data")).with_integrations(blocking.clone());
    let playback_state = state.clone();
    let playback = tokio::spawn(async move {
        play_demo(
            State(playback_state),
            AxumPath(demo_id.to_string()),
            ApiJson(DemoPlaybackRequest::default()),
        )
        .await
    });

    blocking.play_entered.notified().await;
    let error = state
        .reserve_recording_session(Uuid::new_v4(), false)
        .await
        .expect_err("playback must own the local game session before its await points");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);
    blocking.play_release.notify_one();
    let _response = playback
        .await
        .expect("playback task")
        .expect("playback response");

    let error = state
        .reserve_recording_session(Uuid::new_v4(), false)
        .await
        .expect_err("the successful launch lease must remain reserved");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn cancelled_playback_launch_is_stopped_before_the_session_is_released() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("cancelled.dem");
    std::fs::write(&path, b"PBDEMS2\0fixture!").expect("demo fixture");
    let mut demo = build_demo_record(&path.to_string_lossy(), "local")
        .await
        .expect("demo record");
    demo.status = DemoStatus::Ready;
    let demo_id = demo.id;
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    storage.put_demo(demo).await.expect("persist demo");
    let blocking = Arc::new(BlockingIntegrations::default());
    let state =
        AppState::new(storage, directory.path().join("data")).with_integrations(blocking.clone());
    let playback_state = state.clone();
    let playback = tokio::spawn(async move {
        play_demo(
            State(playback_state),
            AxumPath(demo_id.to_string()),
            ApiJson(DemoPlaybackRequest::default()),
        )
        .await
    });

    blocking.play_entered.notified().await;
    playback.abort();
    assert!(
        playback
            .await
            .expect_err("the request task must be cancelled")
            .is_cancelled()
    );
    blocking.stop_entered.notified().await;
    assert_eq!(
        state.runtime_session_snapshot().await.0,
        "playback_stopping"
    );
    assert!(state.reserve_playback_session().await.is_err());
    assert!(
        state
            .reserve_recording_session(Uuid::new_v4(), false)
            .await
            .is_err()
    );

    blocking.stop_release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if state.runtime_session_snapshot().await.0 == "idle" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancel cleanup must release the stopped playback session");
}

#[tokio::test]
async fn verified_stop_releases_only_the_active_playback_session() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().join("data"))
        .with_integrations(Arc::new(EchoIntegrations));
    assert!(
        state
            .reserve_playback_session()
            .await
            .expect("reservation")
            .mark_active()
            .await
    );

    let Json(response) = stop_playback(
        State(state.clone()),
        ApiJson(StopPlaybackRequest::default()),
    )
    .await
    .expect("verified stop");

    assert_eq!(response["stopped"], true);
    assert_eq!(state.runtime_session_snapshot().await.0, "idle");
    let error = stop_playback(State(state), ApiJson(StopPlaybackRequest::default()))
        .await
        .expect_err("a stale stop must not release a future session");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn stop_is_serialized_and_cannot_claim_a_launching_session() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let blocking = Arc::new(BlockingStopIntegrations::default());
    let state =
        AppState::new(storage, directory.path().join("data")).with_integrations(blocking.clone());
    let launching = state
        .reserve_playback_session()
        .await
        .expect("launching reservation");
    let error = stop_playback(
        State(state.clone()),
        ApiJson(StopPlaybackRequest::default()),
    )
    .await
    .expect_err("a launch without a process identity cannot be stopped");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);
    assert!(launching.mark_active().await);

    let stop_state = state.clone();
    let stop = tokio::spawn(async move {
        stop_playback(State(stop_state), ApiJson(StopPlaybackRequest::default())).await
    });
    blocking.entered.notified().await;
    let error = stop_playback(
        State(state.clone()),
        ApiJson(StopPlaybackRequest::default()),
    )
    .await
    .expect_err("only one stop may own a playback token");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);
    assert!(state.reserve_playback_session().await.is_err());
    assert!(
        state
            .reserve_recording_session(Uuid::new_v4(), false)
            .await
            .is_err()
    );

    blocking.release.notify_one();
    let _response = stop.await.expect("stop task").expect("verified stop");
    assert_eq!(state.runtime_session_snapshot().await.0, "idle");
    drop(
        state
            .reserve_playback_session()
            .await
            .expect("new playback after completed stop"),
    );
}

#[tokio::test]
async fn cancelled_stop_after_runtime_completion_reconciles_to_idle() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let blocking = Arc::new(BlockingStopIntegrations::default());
    let state =
        AppState::new(storage, directory.path().join("data")).with_integrations(blocking.clone());
    assert!(
        state
            .reserve_playback_session()
            .await
            .expect("playback reservation")
            .mark_active()
            .await
    );

    let stop_state = state.clone();
    let stop = tokio::spawn(async move {
        stop_playback(State(stop_state), ApiJson(StopPlaybackRequest::default())).await
    });
    blocking.entered.notified().await;
    let session_lock = state.lock_runtime_session_for_test().await;
    blocking.release.notify_one();
    blocking.completed.notified().await;
    tokio::task::yield_now().await;
    stop.abort();
    assert!(
        stop.await
            .expect_err("the stop handler must be cancelled before its state commit")
            .is_cancelled()
    );
    drop(session_lock);

    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if blocking.calls.load(Ordering::SeqCst) >= 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the cancellation guard must retry the token-scoped stop");
    assert_eq!(
        state.runtime_session_snapshot().await.0,
        "playback_stopping"
    );
    blocking.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if state.runtime_session_snapshot().await.0 == "idle" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("an idempotent runtime stop must complete API reconciliation");
}

#[derive(Debug)]
struct StubThumbnailPreview {
    png: Vec<u8>,
    etag: String,
}

#[async_trait]
impl crate::CameraPreviewPort for StubThumbnailPreview {
    async fn preview(
        &self,
        _request: vibe_cs_domain::RecordingRequest,
    ) -> Result<crate::CameraPreview, vibe_cs_domain::DomainError> {
        Err(vibe_cs_domain::DomainError::DependencyUnavailable(
            "stub".to_owned(),
        ))
    }

    async fn preview_thumbnail(
        &self,
        _request: crate::DemoPreviewThumbnailRequest,
    ) -> Result<crate::DemoPreviewThumbnail, vibe_cs_domain::DomainError> {
        Ok(crate::DemoPreviewThumbnail {
            png: self.png.clone(),
            etag: self.etag.clone(),
            cached: false,
        })
    }
}

#[tokio::test]
async fn preview_thumbnail_route_serves_png_honors_etag_and_validates_query() {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, header},
    };
    use tower::ServiceExt;

    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let png = b"\x89PNG\r\n\x1a\nfixture-frame".to_vec();
    let state = AppState::new(storage, directory.path().join("data")).with_camera_preview(
        Arc::new(StubThumbnailPreview {
            png: png.clone(),
            etag: "\"demo-thumb-1\"".to_owned(),
        }),
    );
    let app = super::super::router().with_state(state);
    let demo_id = Uuid::new_v4();

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/demos/{demo_id}/preview-thumbnail?tick=1024&player_id=p1&camera_style=free&camera_fingerprint=k1&width=192&height=108"
                ))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("thumbnail response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(response.headers()[header::ETAG], "\"demo-thumb-1\"");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.expect("body"),
        png
    );

    let not_modified = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/demos/{demo_id}/preview-thumbnail?tick=1024&width=192&height=108"
                ))
                .header(header::IF_NONE_MATCH, "\"demo-thumb-1\"")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("304 response");
    assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);

    let bad_bounds = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/demos/{demo_id}/preview-thumbnail?tick=1024&width=16&height=108"
                ))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("bad bounds response");
    assert_eq!(bad_bounds.status(), StatusCode::BAD_REQUEST);

    let bad_style = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/demos/{demo_id}/preview-thumbnail?tick=1024&camera_style=../bad"
                ))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("bad style response");
    assert_eq!(bad_style.status(), StatusCode::BAD_REQUEST);
}
