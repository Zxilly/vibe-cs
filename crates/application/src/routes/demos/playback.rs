use axum::{
    Json,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, Response, StatusCode, header},
};
use serde::Deserialize;
use serde_json::json;
use ts_rs::TS;
use vibe_cs_domain::{DemoRecord, DemoStatus, MatchAnalysis};

use crate::{ApiError, ApiJson, ApiQuery, ApiResult, AppState, DemoPreviewThumbnailRequest};

use super::{get_demo_record, parse_id};

pub(super) async fn get_analysis(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<MatchAnalysis>> {
    let id = parse_id(&id)?;
    state
        .storage
        .get_analysis(id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("analysis"))
}

pub(super) async fn get_replay_binary(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Response<Body>> {
    let demo = get_demo_record(&state, &id).await?;
    let bytes = state.analysis.replay_binary(demo).await?;
    Response::builder()
        .header(header::CONTENT_TYPE, "application/vnd.vibe-cs.replay")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(Body::from(bytes))
        .map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "response_error",
                error.to_string(),
            )
        })
}

pub(super) async fn get_replay_cache_status(
    State(state): State<AppState>,
) -> ApiResult<Json<crate::ReplayCacheStatus>> {
    Ok(Json(state.analysis.replay_cache_status().await?))
}

pub(super) async fn clear_replay_cache(
    State(state): State<AppState>,
) -> ApiResult<Json<crate::ReplayCacheCleanup>> {
    Ok(Json(state.analysis.clear_replay_cache().await?))
}

pub(super) async fn get_heatmap(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Vec<vibe_cs_domain::HeatPoint>>> {
    let demo = get_demo_record(&state, &id).await?;
    Ok(Json(state.analysis.heatmap(demo).await?))
}

#[derive(Debug, Default, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(super) struct DemoPlaybackRequest {
    #[ts(optional)]
    pub(super) start_tick: Option<u64>,
    #[ts(optional)]
    pub(super) player: Option<String>,
    #[ts(optional)]
    pub(super) timescale: Option<f64>,
}

pub(super) async fn preflight_demo(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(request): ApiJson<DemoPlaybackRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let demo = get_demo_record(&state, &id).await?;
    ensure_demo_playable(&demo)?;
    Ok(Json(
        state
            .integrations
            .request("demo_playback_preflight", playback_request(&demo, &request))
            .await?,
    ))
}

pub(super) async fn play_demo(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(request): ApiJson<DemoPlaybackRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let mut reservation = state.reserve_playback_session().await?;
    let session_token = reservation.token();
    let demo = get_demo_record(&state, &id).await?;
    ensure_demo_playable(&demo)?;
    let mut launch_request = playback_request(&demo, &request);
    launch_request
        .as_object_mut()
        .expect("playback request is always an object")
        .insert(
            "session_token".to_owned(),
            serde_json::Value::String(session_token.to_string()),
        );
    reservation.begin_runtime_launch();
    let response = state
        .integrations
        .request("demo_play", launch_request)
        .await?;
    if !reservation.mark_active().await {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "playback_session_changed",
            "Playback launched after its session changed and is being stopped",
        ));
    }
    Ok(Json(response))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StopPlaybackRequest {}

pub(super) async fn stop_playback(
    State(state): State<AppState>,
    ApiJson(_request): ApiJson<StopPlaybackRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let reservation = state.begin_playback_stop().await?;
    let token = reservation.token();
    let response = state
        .integrations
        .request("demo_stop", json!({ "session_token": token }))
        .await?;
    if response.get("stopped").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "playback_stop_unverified",
            "The runtime did not confirm that demo playback stopped",
        ));
    }
    reservation.complete().await;
    Ok(Json(response))
}

fn ensure_demo_playable(demo: &DemoRecord) -> ApiResult<()> {
    if demo.status == DemoStatus::Missing {
        Err(ApiError::not_found("demo file"))
    } else {
        Ok(())
    }
}

fn playback_request(demo: &DemoRecord, request: &DemoPlaybackRequest) -> serde_json::Value {
    json!({
        "demo_id": demo.id,
        "path": demo.path,
        "expected_sha256": demo.content_sha256,
        "start_tick": request.start_tick,
        "player": request.player,
        "timescale": request.timescale,
    })
}

pub(super) async fn get_timeline_events(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<vibe_cs_domain::DemoTimelineEvents>> {
    state
        .storage
        .get_timeline_events(parse_id(&id)?)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("timeline events"))
}

const DEFAULT_DEMO_THUMBNAIL_WIDTH: u32 = 192;
const DEFAULT_DEMO_THUMBNAIL_HEIGHT: u32 = 108;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DemoPreviewThumbnailQuery {
    #[serde(default)]
    pub(super) tick: u64,
    #[serde(default)]
    pub(super) player_id: Option<String>,
    #[serde(default = "default_camera_style")]
    pub(super) camera_style: String,
    #[serde(default)]
    pub(super) camera_fingerprint: Option<String>,
    #[serde(default = "default_demo_thumbnail_width")]
    pub(super) width: u32,
    #[serde(default = "default_demo_thumbnail_height")]
    pub(super) height: u32,
}

fn default_camera_style() -> String {
    "pov".to_owned()
}

const fn default_demo_thumbnail_width() -> u32 {
    DEFAULT_DEMO_THUMBNAIL_WIDTH
}

const fn default_demo_thumbnail_height() -> u32 {
    DEFAULT_DEMO_THUMBNAIL_HEIGHT
}

fn validate_demo_thumbnail_query(query: &DemoPreviewThumbnailQuery) -> ApiResult<()> {
    if !(32..=384).contains(&query.width) || !(18..=216).contains(&query.height) {
        return Err(ApiError::invalid(
            "demo preview thumbnail bounds must be within 32x18 and 384x216",
        ));
    }
    if query.camera_style.is_empty()
        || query.camera_style.len() > 32
        || !query
            .camera_style
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ApiError::invalid("camera_style must be an identifier"));
    }
    if query
        .player_id
        .as_deref()
        .is_some_and(|value| value.len() > 128)
    {
        return Err(ApiError::invalid("player_id exceeds maximum length"));
    }
    if query.camera_fingerprint.as_deref().is_some_and(|value| {
        value.len() > 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    }) {
        return Err(ApiError::invalid(
            "camera_fingerprint must be an ASCII identifier up to 64 chars",
        ));
    }
    Ok(())
}

pub(super) async fn get_preview_thumbnail(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiQuery(query): ApiQuery<DemoPreviewThumbnailQuery>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    validate_demo_thumbnail_query(&query)?;
    let demo_id = parse_id(&id)?;
    let request = DemoPreviewThumbnailRequest {
        demo_id,
        tick: query.tick,
        player_id: query.player_id.filter(|value| !value.trim().is_empty()),
        camera_style: query.camera_style,
        camera_fingerprint: query
            .camera_fingerprint
            .filter(|value| !value.trim().is_empty()),
        width: query.width,
        height: query.height,
    };
    let thumbnail = state.camera_preview.preview_thumbnail(request).await?;
    if thumbnail.png.len() > 2 * 1024 * 1024 || !thumbnail.png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "invalid_adapter_response",
            "Demo preview thumbnail adapter did not return a bounded PNG",
        ));
    }
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == thumbnail.etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, thumbnail.etag)
            .header(header::CACHE_CONTROL, "private, max-age=3600")
            .body(Body::empty())
            .map_err(|error| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "response_error",
                    error.to_string(),
                )
            });
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CONTENT_LENGTH, thumbnail.png.len())
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::ETAG, thumbnail.etag)
        .header("x-content-type-options", "nosniff")
        .body(Body::from(thumbnail.png))
        .map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "response_error",
                error.to_string(),
            )
        })
}
