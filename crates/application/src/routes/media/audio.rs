use std::path::PathBuf;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    AudioAnalysis, AudioAnalysisOptions, BeatAlignmentDraft, BeatAlignmentRequest, MediaAsset,
};

use crate::{ApiError, ApiJson, ApiQuery, ApiResult, AppState};

use super::{WAVEFORM_CACHE_BUCKETS, assets::asset_from_path, parse_id};

#[derive(Debug, Deserialize)]
pub(super) struct WaveformQuery {
    #[serde(default = "default_waveform_buckets")]
    pub(super) buckets: usize,
}

const fn default_waveform_buckets() -> usize {
    1_000
}

pub(super) fn validate_waveform_buckets(buckets: usize) -> ApiResult<()> {
    if !(1..=WAVEFORM_CACHE_BUCKETS).contains(&buckets) {
        return Err(ApiError::invalid(format!(
            "waveform buckets must be between 1 and {WAVEFORM_CACHE_BUCKETS}"
        )));
    }
    Ok(())
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct WaveformResponse {
    pub(super) waveform: Vec<f32>,
    pub(super) cached: bool,
}

pub(super) async fn asset_waveform(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<WaveformQuery>,
) -> ApiResult<Json<WaveformResponse>> {
    validate_waveform_buckets(query.buckets)?;
    let id = parse_id(&id)?;
    let mut asset = state
        .storage
        .get_asset(id)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    if let Some(cached) = asset.waveform.as_deref().filter(|points| {
        !points.is_empty()
            && points.len() <= WAVEFORM_CACHE_BUCKETS
            && points
                .iter()
                .all(|point| point.is_finite() && (0.0..=1.0).contains(point))
    }) {
        return Ok(Json(WaveformResponse {
            waveform: rebucket_peaks(cached, query.buckets),
            cached: true,
        }));
    }
    let waveform = generate_waveform(&state, &asset.path).await?;
    asset.waveform = Some(waveform.clone());
    state.storage.put_asset(asset).await?;
    state.events.publish("media_asset", "updated", Some(id));
    Ok(Json(WaveformResponse {
        waveform: rebucket_peaks(&waveform, query.buckets),
        cached: false,
    }))
}

pub(super) async fn asset_audio_analysis(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiQuery(options): ApiQuery<AudioAnalysisOptions>,
) -> ApiResult<Json<AudioAnalysis>> {
    let asset = state
        .storage
        .get_asset(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    if !asset.has_audio && !asset.kind.starts_with("audio") {
        return Err(ApiError::invalid(
            "audio analysis requires a media asset with an audio stream",
        ));
    }
    state
        .media
        .analyze_audio(PathBuf::from(asset.path), options)
        .await
        .map(Json)
        .map_err(Into::into)
}

pub(super) async fn align_clips_to_beats(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<BeatAlignmentRequest>,
) -> ApiResult<Json<BeatAlignmentDraft>> {
    state
        .media
        .align_clips_to_beats(request)
        .await
        .map(Json)
        .map_err(Into::into)
}

pub(super) async fn extract_asset_audio(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<(StatusCode, Json<MediaAsset>)> {
    let source = state
        .storage
        .get_asset(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    if !source.kind.starts_with("video") || !source.has_audio {
        return Err(ApiError::invalid(
            "audio extraction requires a video asset with an audio stream",
        ));
    }
    let duration = source
        .duration_seconds
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or_else(|| ApiError::invalid("source duration is unavailable"))?;
    let upload_dir = state.data_dir().join("uploads").join("assets");
    tokio::fs::create_dir_all(&upload_dir).await?;
    let output = upload_dir.join(format!("{}-audio.m4a", Uuid::new_v4()));
    if let Err(error) = state
        .media
        .extract_audio(PathBuf::from(&source.path), output.clone(), duration)
        .await
    {
        let _ = tokio::fs::remove_file(&output).await;
        return Err(error.into());
    }
    let asset = match asset_from_path(
        &state,
        output.clone(),
        source.project_id,
        Some(format!("{} · 独立音轨", source.name)),
        Some("audio/mp4".to_owned()),
    )
    .await
    {
        Ok(asset) => asset,
        Err(error) => {
            let _ = tokio::fs::remove_file(&output).await;
            return Err(error);
        }
    };
    let asset = match state.storage.put_asset(asset).await {
        Ok(asset) => asset,
        Err(error) => {
            let _ = tokio::fs::remove_file(&output).await;
            return Err(error.into());
        }
    };
    state
        .events
        .publish("media_asset", "audio_extracted", Some(asset.id));
    Ok((StatusCode::CREATED, Json(asset)))
}

pub(super) async fn generate_waveform(state: &AppState, path: &str) -> ApiResult<Vec<f32>> {
    let waveform = state
        .media
        .waveform(std::path::PathBuf::from(path), WAVEFORM_CACHE_BUCKETS)
        .await?;
    if waveform.is_empty()
        || waveform.len() > WAVEFORM_CACHE_BUCKETS
        || waveform
            .iter()
            .any(|point| !point.is_finite() || !(0.0..=1.0).contains(point))
    {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "invalid_adapter_response",
            "Waveform adapter returned invalid peak data",
        ));
    }
    Ok(waveform)
}

pub(super) fn cached_recorded_waveform(metadata: &Value) -> Option<Vec<f32>> {
    let value = metadata.get("waveform")?;
    let values = value.as_array()?;
    if values.is_empty() || values.len() > WAVEFORM_CACHE_BUCKETS {
        return None;
    }
    serde_json::from_value::<Vec<f32>>(value.clone())
        .ok()
        .filter(|points| {
            points
                .iter()
                .all(|point| point.is_finite() && (0.0..=1.0).contains(point))
        })
}

pub(super) fn rebucket_peaks(points: &[f32], buckets: usize) -> Vec<f32> {
    let count = buckets.min(points.len());
    (0..count)
        .map(|bucket| {
            let start = bucket * points.len() / count;
            let end = ((bucket + 1) * points.len() / count).max(start + 1);
            points[start..end].iter().copied().fold(0.0_f32, f32::max)
        })
        .collect()
}
