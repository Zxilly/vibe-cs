use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, Response, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{Page, RecordedClip};

use crate::{ApiError, ApiJson, ApiQuery, ApiResult, AppState};

use super::{
    audio::{
        WaveformQuery, WaveformResponse, cached_recorded_waveform, generate_waveform,
        rebucket_peaks, validate_waveform_buckets,
    },
    parse_id,
    streaming::stream_media_file,
};

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct RecordedClipDto {
    id: Uuid,
    title: String,
    path: String,
    player_name: Option<String>,
    map_name: String,
    duration_seconds: f64,
    created_at: DateTime<Utc>,
    stream_url: String,
    demo_id: Option<Uuid>,
    category: String,
    tags: Vec<String>,
    metadata: Value,
}

impl From<RecordedClip> for RecordedClipDto {
    fn from(clip: RecordedClip) -> Self {
        let map_name = clip
            .metadata
            .get("map_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Self {
            id: clip.id,
            title: clip.title,
            path: clip.path,
            player_name: clip.player_name,
            map_name,
            duration_seconds: clip.duration_seconds,
            created_at: clip.created_at,
            stream_url: format!("/api/recorded-clips/{}/stream", clip.id),
            demo_id: clip.demo_id,
            category: clip.category,
            tags: clip.tags,
            metadata: clip.metadata,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ClipListQuery {
    page: Option<u32>,
    page_size: Option<u32>,
}

pub(super) async fn list_clips(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<ClipListQuery>,
) -> ApiResult<Json<Page<RecordedClipDto>>> {
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(50).clamp(1, 200);
    let clips = state.storage.list_recorded_clips().await?;
    let total = u64::try_from(clips.len()).unwrap_or(u64::MAX);
    let skip = usize::try_from(u64::from(page - 1) * u64::from(page_size)).unwrap_or(usize::MAX);
    let items = clips
        .into_iter()
        .skip(skip)
        .take(page_size as usize)
        .map(Into::into)
        .collect();
    Ok(Json(Page {
        items,
        total,
        page,
        page_size,
    }))
}

pub(super) async fn get_clip(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<RecordedClipDto>> {
    state
        .storage
        .get_recorded_clip(parse_id(&id)?)
        .await?
        .map(|clip| Json(clip.into()))
        .ok_or_else(|| ApiError::not_found("recorded clip"))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ClipPatch {
    title: Option<String>,
    player_name: Option<String>,
    category: Option<String>,
    tags: Option<Vec<String>>,
    metadata: Option<Value>,
}

pub(super) async fn patch_clip(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(patch): ApiJson<ClipPatch>,
) -> ApiResult<Json<RecordedClipDto>> {
    let id = parse_id(&id)?;
    let mut clip = state
        .storage
        .get_recorded_clip(id)
        .await?
        .ok_or_else(|| ApiError::not_found("recorded clip"))?;
    if let Some(title) = patch.title {
        clip.title = title;
    }
    if let Some(player_name) = patch.player_name {
        clip.player_name = Some(player_name);
    }
    if let Some(category) = patch.category {
        clip.category = category;
    }
    if let Some(tags) = patch.tags {
        clip.tags = tags;
    }
    if let Some(metadata) = patch.metadata {
        clip.metadata = metadata;
    }
    let clip = state.storage.put_recorded_clip(clip).await?;
    state.events.publish("recorded_clip", "updated", Some(id));
    Ok(Json(clip.into()))
}

pub(super) async fn delete_clip(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = parse_id(&id)?;
    if !state.storage.delete_recorded_clip(id).await? {
        return Err(ApiError::not_found("recorded clip"));
    }
    state.events.publish("recorded_clip", "deleted", Some(id));
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn stream_clip(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    let clip = state
        .storage
        .get_recorded_clip(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("recorded clip"))?;
    stream_media_file(&clip.path, headers, false, "recorded clip file").await
}

pub(super) async fn head_clip(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response<Body>> {
    let clip = state
        .storage
        .get_recorded_clip(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("recorded clip"))?;
    stream_media_file(&clip.path, headers, true, "recorded clip file").await
}

pub(super) async fn recorded_clip_waveform(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<WaveformQuery>,
) -> ApiResult<Json<WaveformResponse>> {
    validate_waveform_buckets(query.buckets)?;
    let id = parse_id(&id)?;
    let mut clip = state
        .storage
        .get_recorded_clip(id)
        .await?
        .ok_or_else(|| ApiError::not_found("recorded clip"))?;
    if let Some(cached) = cached_recorded_waveform(&clip.metadata) {
        return Ok(Json(WaveformResponse {
            waveform: rebucket_peaks(&cached, query.buckets),
            cached: true,
        }));
    }
    let waveform = generate_waveform(&state, &clip.path).await?;
    let metadata = clip
        .metadata
        .as_object_mut()
        .map_or_else(serde_json::Map::new, |metadata| metadata.clone());
    let mut metadata = metadata;
    metadata.insert(
        "waveform".to_owned(),
        serde_json::to_value(&waveform).map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "waveform_serialization_failed",
                error.to_string(),
            )
        })?,
    );
    clip.metadata = Value::Object(metadata);
    state.storage.put_recorded_clip(clip).await?;
    state.events.publish("recorded_clip", "updated", Some(id));
    Ok(Json(WaveformResponse {
        waveform: rebucket_peaks(&waveform, query.buckets),
        cached: false,
    }))
}
