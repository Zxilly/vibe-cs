use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use uuid::Uuid;
use vibe_cs_domain::{MediaAsset, MediaMetadataStatus, MediaProxyStatus};

use crate::{
    ApiError, ApiJson, ApiQuery, ApiResult, AppState, project_delivery::project_media_availability,
};

use super::{ItemList, deserialize_required_nullable, parse_id};

#[derive(Debug, Default, Deserialize)]
pub(super) struct AssetQuery {
    project_id: Option<Uuid>,
}

pub(super) async fn list_assets(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<AssetQuery>,
) -> ApiResult<Json<ItemList<MediaAsset>>> {
    let assets = state.storage.list_assets(query.project_id).await?;
    let items = stream::iter(assets)
        .map(project_media_availability)
        .buffered(16)
        .collect()
        .await;
    Ok(Json(ItemList { items }))
}

pub(super) async fn get_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<MediaAsset>> {
    let asset = state
        .storage
        .get_asset(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    Ok(Json(project_media_availability(asset).await))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImportAssetRequest {
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(super) project_id: Option<Uuid>,
    pub(super) path: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(super) name: Option<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub(super) kind: Option<String>,
}

pub(super) async fn import_asset(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<ImportAssetRequest>,
) -> ApiResult<(StatusCode, Json<MediaAsset>)> {
    let path = tokio::fs::canonicalize(&request.path)
        .await
        .map(|path| dunce::simplified(&path).to_path_buf())
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ApiError::not_found("media file")
            } else {
                error.into()
            }
        })?;
    let asset =
        asset_from_path(&state, path, request.project_id, request.name, request.kind).await?;
    let asset = state.storage.put_asset(asset).await?;
    Ok((StatusCode::CREATED, Json(asset)))
}

pub(super) async fn put_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(asset): ApiJson<MediaAsset>,
) -> ApiResult<Json<MediaAsset>> {
    let id = parse_id(&id)?;
    if asset.id != id {
        return Err(ApiError::invalid("path id and asset id must match"));
    }
    if state.storage.get_asset(id).await?.is_none() {
        return Err(ApiError::not_found("media asset"));
    }
    validate_media_path(&asset.path).await?;
    let asset = state.storage.put_asset(asset).await?;
    Ok(Json(asset))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplaceAssetMarkersRequest {
    markers: Vec<vibe_cs_domain::EditorMarker>,
}

pub(super) async fn replace_asset_markers(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(request): ApiJson<ReplaceAssetMarkersRequest>,
) -> ApiResult<Json<MediaAsset>> {
    let id = parse_id(&id)?;
    let mut asset = state
        .storage
        .get_asset(id)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    let duration = asset
        .duration_seconds
        .ok_or_else(|| ApiError::invalid("media asset duration is unavailable"))?;
    vibe_cs_domain::validate_editor_markers(&request.markers, duration)?;
    asset.markers = request.markers;
    let asset = state.storage.put_asset(asset).await?;
    Ok(Json(asset))
}

pub(super) async fn delete_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = parse_id(&id)?;
    if state
        .storage
        .list_projects()
        .await?
        .iter()
        .any(|project| project.references_media_asset(id))
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "media_asset_in_use",
            "Media referenced by a Project Timeline cannot be deleted",
        ));
    }
    if !state.storage.delete_asset(id).await? {
        return Err(ApiError::not_found("media asset"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn asset_from_path(
    state: &AppState,
    path: std::path::PathBuf,
    project_id: Option<Uuid>,
    name: Option<String>,
    kind: Option<String>,
) -> ApiResult<MediaAsset> {
    let metadata = tokio::fs::metadata(&path).await?;
    if !metadata.is_file() {
        return Err(ApiError::invalid("asset path must be a file"));
    }
    let fallback_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("asset")
        .to_owned();
    let inferred_kind = mime_guess::from_path(&path)
        .first()
        .map_or_else(|| "binary".to_owned(), |mime| mime.type_().to_string());
    let kind = kind.unwrap_or(inferred_kind);
    let (duration_seconds, width, height, has_audio, metadata_status) =
        match state.media.probe(path.clone()).await {
            Ok(probe) => (
                probe.duration_seconds,
                probe.width,
                probe.height,
                probe.has_audio,
                MediaMetadataStatus::Ready,
            ),
            Err(error) if kind == "font" || kind.starts_with("font/") => return Err(error.into()),
            Err(error) => {
                let message = error.to_string().chars().take(500).collect::<String>();
                tracing::warn!(%error, path = %path.display(), "media metadata probe unavailable");
                (
                    None,
                    None,
                    None,
                    false,
                    MediaMetadataStatus::Unavailable { message },
                )
            }
        };
    Ok(MediaAsset {
        id: Uuid::new_v4(),
        project_id,
        path: path.to_string_lossy().into_owned(),
        name: name.unwrap_or(fallback_name),
        kind,
        duration_seconds,
        width,
        height,
        file_size: metadata.len(),
        has_audio,
        proxy_path: None,
        proxy_status: MediaProxyStatus::NotRequested,
        waveform: None,
        metadata_status,
        markers: Vec::new(),
        created_at: Utc::now(),
    })
}

async fn validate_media_path(path: &str) -> ApiResult<()> {
    let metadata = tokio::fs::metadata(path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found("media file")
        } else {
            error.into()
        }
    })?;
    if !metadata.is_file() {
        return Err(ApiError::invalid("media path must be a file"));
    }
    Ok(())
}
