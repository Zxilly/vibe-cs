use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::IntoResponse,
};
use uuid::Uuid;
use vibe_cs_domain::{
    DemoStatus, DomainError, LlmConfig, MatchDownloadJob, MatchHistoryQuery, Page, SteamMatchRecord,
};

use crate::{
    ApiJson, AppState, DemoPlaybackLaunch, DemoPlaybackLaunchRequest, DemoPlaybackStop,
    LlmTestResult, MatchHistorySyncResult,
};

use super::super::playback::{DemoPlaybackRequest, StopPlaybackRequest, play_demo, stop_playback};
use super::super::scan::build_demo_record;

#[derive(Debug, Default)]
struct EchoIntegrations;

#[async_trait]
impl crate::IntegrationPort for EchoIntegrations {
    async fn llm_test(&self, _config: LlmConfig) -> Result<LlmTestResult, DomainError> {
        Err(DomainError::DependencyUnavailable("llm_test".to_owned()))
    }

    async fn play_demo(
        &self,
        request: DemoPlaybackLaunchRequest,
    ) -> Result<DemoPlaybackLaunch, DomainError> {
        Ok(DemoPlaybackLaunch {
            started: true,
            process_id: 7,
            demo_id: Some(request.demo_id.to_string()),
        })
    }

    async fn stop_demo(&self, _session_token: Uuid) -> Result<DemoPlaybackStop, DomainError> {
        Ok(DemoPlaybackStop {
            stopped: true,
            process_id: Some(7),
            already_stopped: false,
            forced_process_stop: false,
        })
    }

    async fn list_match_history(
        &self,
        _query: MatchHistoryQuery,
    ) -> Result<Page<SteamMatchRecord>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history".to_owned(),
        ))
    }

    async fn sync_match_history(&self) -> Result<MatchHistorySyncResult, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_sync".to_owned(),
        ))
    }

    async fn start_match_download(
        &self,
        _match_id: String,
    ) -> Result<MatchDownloadJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_download".to_owned(),
        ))
    }

    async fn list_active_match_downloads(&self) -> Result<Vec<MatchDownloadJob>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_downloads_active".to_owned(),
        ))
    }

    async fn cancel_match_download(&self, _job_id: Uuid) -> Result<MatchDownloadJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_download_cancel".to_owned(),
        ))
    }
}

#[derive(Debug, Default)]
struct BlockingIntegrations {
    play_entered: tokio::sync::Notify,
    play_release: tokio::sync::Notify,
}

#[async_trait]
impl crate::IntegrationPort for BlockingIntegrations {
    async fn llm_test(&self, _config: LlmConfig) -> Result<LlmTestResult, DomainError> {
        Err(DomainError::DependencyUnavailable("llm_test".to_owned()))
    }

    async fn play_demo(
        &self,
        request: DemoPlaybackLaunchRequest,
    ) -> Result<DemoPlaybackLaunch, DomainError> {
        self.play_entered.notify_one();
        self.play_release.notified().await;
        Ok(DemoPlaybackLaunch {
            started: true,
            process_id: 7,
            demo_id: Some(request.demo_id.to_string()),
        })
    }

    async fn stop_demo(&self, _session_token: Uuid) -> Result<DemoPlaybackStop, DomainError> {
        Ok(DemoPlaybackStop {
            stopped: true,
            process_id: Some(7),
            already_stopped: false,
            forced_process_stop: false,
        })
    }

    async fn list_match_history(
        &self,
        _query: MatchHistoryQuery,
    ) -> Result<Page<SteamMatchRecord>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history".to_owned(),
        ))
    }

    async fn sync_match_history(&self) -> Result<MatchHistorySyncResult, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_sync".to_owned(),
        ))
    }

    async fn start_match_download(
        &self,
        _match_id: String,
    ) -> Result<MatchDownloadJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_download".to_owned(),
        ))
    }

    async fn list_active_match_downloads(&self) -> Result<Vec<MatchDownloadJob>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_downloads_active".to_owned(),
        ))
    }

    async fn cancel_match_download(&self, _job_id: Uuid) -> Result<MatchDownloadJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_download_cancel".to_owned(),
        ))
    }
}

#[tokio::test]
async fn playback_launch_is_rejected_while_recording_is_active() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().join("data"));
    state
        .reserve_recording_session(Uuid::new_v4(), false)
        .await
        .expect("reserve recording");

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
    assert_eq!(state.runtime_session_snapshot().await.0, "idle");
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
async fn verified_stop_releases_only_the_active_playback_session() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().join("data"))
        .with_integrations(Arc::new(EchoIntegrations));
    let _token = state.reserve_playback_session().await.expect("reservation");

    let Json(response) = stop_playback(
        State(state.clone()),
        ApiJson(StopPlaybackRequest::default()),
    )
    .await
    .expect("verified stop");

    assert!(response.stopped);
    assert_eq!(state.runtime_session_snapshot().await.0, "idle");
    let error = stop_playback(State(state), ApiJson(StopPlaybackRequest::default()))
        .await
        .expect_err("a stale stop must not release a future session");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);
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
