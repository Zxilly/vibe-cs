mod assets;
mod audio;
mod proxies;
mod relink;
mod streaming;

#[cfg(test)]
mod tests;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vibe_cs_storage::ExportJobRecord;

use crate::{ApiError, ApiResult, AppState};

pub(super) use self::streaming::stream_media_file;

const WAVEFORM_CACHE_BUCKETS: usize = 2_000;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/media/assets", get(assets::list_assets))
        .route("/api/media/assets/import", post(assets::import_asset))
        .route(
            "/api/media/assets/{id}",
            get(assets::get_asset)
                .put(assets::put_asset)
                .delete(assets::delete_asset),
        )
        .route(
            "/api/media/assets/{id}/relink",
            post(relink::relink_asset_path),
        )
        .route(
            "/api/media/assets/{id}/markers",
            put(assets::replace_asset_markers),
        )
        .route(
            "/api/media/assets/{id}/proxy",
            post(proxies::generate_asset_proxy),
        )
        .route(
            "/api/media/assets/{id}/proxy/stream",
            get(streaming::stream_asset_proxy).head(streaming::head_asset_proxy),
        )
        .route(
            "/api/media/proxies/cleanup",
            post(proxies::cleanup_asset_proxies),
        )
        .route(
            "/api/media/assets/{id}/stream",
            get(streaming::stream_asset).head(streaming::head_asset),
        )
        .route(
            "/api/media/assets/{id}/thumbnail",
            get(streaming::asset_thumbnail),
        )
        .route(
            "/api/media/assets/{id}/waveform",
            get(audio::asset_waveform),
        )
        .route(
            "/api/media/assets/{id}/audio-analysis",
            get(audio::asset_audio_analysis),
        )
        .route(
            "/api/media/audio/align-clips",
            post(audio::align_clips_to_beats),
        )
        .route(
            "/api/media/assets/{id}/extract-audio",
            post(audio::extract_asset_audio),
        )
        .route("/api/exports/{id}", get(get_export_job))
        .route("/api/exports/{id}/cancel", post(cancel_export_job))
}

#[derive(Debug, Serialize)]
struct ItemList<T> {
    items: Vec<T>,
}

async fn get_export_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ExportJobRecord>> {
    state
        .storage
        .get_export_job(parse_id(&id)?)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("export job"))
}

async fn cancel_export_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ExportJobRecord>> {
    let id = parse_id(&id)?;
    state.exports.cancel(id).await?;
    let record = state
        .storage
        .get_export_job(id)
        .await?
        .ok_or_else(|| ApiError::not_found("export job"))?;
    Ok(Json(record))
}

fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

fn response_build_error(error: &axum::http::Error) -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "response_build_failed",
        error.to_string(),
    )
}

fn parse_id(id: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| ApiError::invalid("id must be a UUID"))
}
