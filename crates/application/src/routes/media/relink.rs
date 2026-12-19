use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use vibe_cs_domain::MediaAsset;
use vibe_cs_storage::MediaAssetUpdate;

use crate::{ApiError, ApiJson, ApiResult, AppState};

use super::{assets::asset_from_path, parse_id, proxies::remove_managed_proxy};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RelinkAssetRequest {
    path: String,
}

pub(super) async fn relink_asset_path(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(request): ApiJson<RelinkAssetRequest>,
) -> ApiResult<Json<MediaAsset>> {
    let id = parse_id(&id)?;
    let existing = state
        .storage
        .get_asset(id)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    let path = tokio::fs::canonicalize(&request.path)
        .await
        .map(|path| dunce::simplified(&path).to_path_buf())
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ApiError::not_found("replacement media file")
            } else {
                error.into()
            }
        })?;
    let replacement = asset_from_path(
        &state,
        path,
        existing.project_id,
        Some(existing.name.clone()),
        None,
    )
    .await?;
    reject_shorter_relink(&existing, &replacement)?;
    commit_asset_relink(&state, existing, replacement)
        .await
        .map(Json)
}

/// Refuses a relink whose replacement is shorter than the file it replaces.
///
/// Relinking keeps the asset id, and clips reference the asset by id, so every
/// clip follows the new file automatically — including the ones whose
/// `source_out` now runs past the end of it. Nothing downstream catches that:
/// `EditorProject::validate` cannot see the asset, and the export's own
/// `validate_editor_clip` only checks `source_out > source_in`. The render then
/// asks `FFmpeg` to read past the end of the file, and what comes out is a short
/// clip or black frames rather than an error anyone can point at.
///
/// 「重新定位」 means *the same file moved*. A genuinely different take is
/// `replace_asset_upload`, which is not held to this and does not pretend the
/// clips are unaffected.
///
/// Only refuses when both lengths are known: an asset whose probe has not
/// landed yet has no duration, and blocking on 「不知道」 would make the repair
/// unavailable exactly when the file is hardest to reason about.
fn reject_shorter_relink(existing: &MediaAsset, replacement: &MediaAsset) -> ApiResult<()> {
    let (Some(current), Some(next)) = (existing.duration_seconds, replacement.duration_seconds)
    else {
        return Ok(());
    };
    // A frame of tolerance at 60 fps: two encodes of one source disagree in the
    // last decimal, and refusing over 4 milliseconds would be refusing noise.
    if next + 0.017 >= current {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::CONFLICT,
        "replacement_is_shorter",
        format!(
            "the replacement is {:.1}s shorter than the file it replaces ({:.1}s vs {:.1}s);              clips cut from the original would run past its end",
            current - next,
            next,
            current
        ),
    ))
}

async fn commit_asset_relink(
    state: &AppState,
    existing: MediaAsset,
    replacement: MediaAsset,
) -> ApiResult<MediaAsset> {
    let old_proxy = existing.proxy_path.clone();
    let expected_path = existing.path.clone();
    match state
        .storage
        .relink_media_asset(existing.id, expected_path, replacement)
        .await?
    {
        MediaAssetUpdate::Updated(asset) => {
            remove_managed_proxy(state, old_proxy.as_deref()).await;
            Ok(*asset)
        }
        MediaAssetUpdate::NotFound => Err(ApiError::not_found("media asset")),
        MediaAssetUpdate::Busy => Err(ApiError::new(
            StatusCode::CONFLICT,
            "proxy_generation_in_progress",
            "Media cannot be relinked while its proxy is being generated",
        )),
        MediaAssetUpdate::Conflict => Err(ApiError::new(
            StatusCode::CONFLICT,
            "asset_changed",
            "Media was relinked by another request",
        )),
    }
}
