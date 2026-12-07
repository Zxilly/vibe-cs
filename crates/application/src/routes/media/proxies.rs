use std::{
    collections::HashSet,
    path::{Path as FsPath, PathBuf},
};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{MediaAsset, MediaProxyStatus};
use vibe_cs_storage::MediaAssetUpdate;

use crate::{ApiError, ApiResult, AppState};

use super::parse_id;

pub(super) async fn generate_asset_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<MediaAsset>> {
    let id = parse_id(&id)?;
    recover_expired_proxy_leases(&state).await?;
    let existing = state
        .storage
        .get_asset(id)
        .await?
        .ok_or_else(|| ApiError::not_found("media asset"))?;
    if !existing.kind.starts_with("video") {
        return Err(ApiError::invalid(
            "editing proxies are supported for video assets only",
        ));
    }
    let duration_seconds = existing
        .duration_seconds
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or_else(|| {
            ApiError::invalid(
                "video duration is unavailable; relink or re-import the asset so the bundled metadata probe can inspect it",
            )
        })?;
    let started_at = Utc::now();
    let lease_id = Uuid::new_v4();
    let expires_at = started_at + chrono::Duration::hours(6);
    let mut asset = match state
        .storage
        .begin_media_proxy_generation(id, lease_id, started_at, expires_at)
        .await?
    {
        MediaAssetUpdate::Updated(asset) => *asset,
        MediaAssetUpdate::NotFound => return Err(ApiError::not_found("media asset")),
        MediaAssetUpdate::Busy => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "proxy_generation_in_progress",
                "A proxy is already being generated for this asset",
            ));
        }
        MediaAssetUpdate::Conflict => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "asset_changed",
                "Media changed before proxy generation could start",
            ));
        }
    };
    let previous_proxy = asset.proxy_path.clone();
    let proxy_dir = state.data_dir().join("proxies");
    if let Err(error) = tokio::fs::create_dir_all(&proxy_dir).await {
        persist_proxy_failure(
            &state,
            asset,
            lease_id,
            format!("cannot create proxy directory: {error}"),
        )
        .await;
        return Err(error.into());
    }
    let output = proxy_dir.join(format!("{id}-{lease_id}.mp4"));
    let request = crate::MediaProxyRequest {
        duration_seconds,
        width: 1280,
        height: 720,
        fps: 30,
        has_audio: asset.has_audio,
    };

    if let Err(error) = state
        .media
        .generate_proxy(PathBuf::from(&asset.path), output.clone(), request)
        .await
    {
        persist_proxy_failure(&state, asset, lease_id, error.to_string()).await;
        let _ = tokio::fs::remove_file(&output).await;
        return Err(error.into());
    }

    let proxy_metadata = tokio::fs::metadata(&output).await;
    if !matches!(proxy_metadata, Ok(ref metadata) if metadata.is_file() && metadata.len() > 0) {
        persist_proxy_failure(
            &state,
            asset,
            lease_id,
            "proxy adapter did not publish a non-empty file".to_owned(),
        )
        .await;
        let _ = tokio::fs::remove_file(&output).await;
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "invalid_adapter_response",
            "Proxy adapter did not publish a non-empty file",
        ));
    }

    asset.proxy_path = Some(output.to_string_lossy().into_owned());
    asset.proxy_status = MediaProxyStatus::Ready {
        generated_at: Utc::now(),
    };
    let asset = match state
        .storage
        .finish_media_proxy_generation(asset, lease_id)
        .await?
    {
        MediaAssetUpdate::Updated(asset) => *asset,
        MediaAssetUpdate::NotFound => {
            let _ = tokio::fs::remove_file(&output).await;
            return Err(ApiError::not_found("media asset"));
        }
        MediaAssetUpdate::Busy | MediaAssetUpdate::Conflict => {
            let _ = tokio::fs::remove_file(&output).await;
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "proxy_generation_superseded",
                "Proxy result was superseded by a newer media operation",
            ));
        }
    };
    state
        .events
        .publish("media_asset", "proxy_ready", Some(asset.id));
    remove_managed_proxy(&state, previous_proxy.as_deref()).await;
    Ok(Json(asset))
}

async fn persist_proxy_failure(
    state: &AppState,
    mut asset: MediaAsset,
    lease_id: Uuid,
    message: String,
) {
    asset.proxy_status = MediaProxyStatus::Failed {
        message: message.chars().take(500).collect(),
        failed_at: Utc::now(),
    };
    if matches!(
        state
            .storage
            .finish_media_proxy_generation(asset.clone(), lease_id)
            .await,
        Ok(MediaAssetUpdate::Updated(_))
    ) {
        state
            .events
            .publish("media_asset", "proxy_failed", Some(asset.id));
    }
}

async fn recover_expired_proxy_leases(state: &AppState) -> ApiResult<usize> {
    let recovered = state
        .storage
        .recover_expired_media_proxy_generations(Utc::now())
        .await?;
    for asset in &recovered {
        state
            .events
            .publish("media_asset", "proxy_expired", Some(asset.id));
    }
    Ok(recovered.len())
}

pub(super) async fn remove_managed_proxy(state: &AppState, path: Option<&str>) {
    let Some(path) = path else {
        return;
    };
    let proxy_root = state.data_dir().join("proxies");
    let candidate = PathBuf::from(path);
    if candidate.parent() == Some(proxy_root.as_path()) {
        match tokio::fs::remove_file(&candidate).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(%error, path = %candidate.display(), "unable to remove superseded proxy");
            }
            _ => {}
        }
    }
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct ProxyCleanupResponse {
    removed_files: usize,
    freed_bytes: u64,
    failed_files: Vec<String>,
    skipped_generating: usize,
}

pub(super) async fn cleanup_asset_proxies(
    State(state): State<AppState>,
) -> ApiResult<Json<ProxyCleanupResponse>> {
    let _ = recover_expired_proxy_leases(&state).await?;
    let plan = state.storage.prepare_media_proxy_cleanup().await?;
    let proxy_root = state.data_dir().join("proxies");
    let mut generating = plan
        .generating_asset_ids
        .iter()
        .map(Uuid::to_string)
        .collect::<Vec<_>>();
    let mut candidates = HashSet::new();
    for path in plan.detached_paths {
        let path = PathBuf::from(path);
        if path.parent() == Some(proxy_root.as_path()) {
            candidates.insert(path);
        }
    }
    match tokio::fs::read_dir(&proxy_root).await {
        Ok(mut entries) => {
            while let Some(entry) = entries.next_entry().await? {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                if file_name.starts_with('.')
                    || !FsPath::new(&file_name)
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
                    || generating
                        .iter()
                        .any(|asset_id| file_name.starts_with(&format!("{asset_id}-")))
                {
                    continue;
                }
                if entry.file_type().await?.is_file() {
                    candidates.insert(entry.path());
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    // Generation can start after prepare_media_proxy_cleanup commits. Take a
    // second ownership snapshot after directory enumeration: files created by
    // an overlapping generation are then either protected by its asset ID or
    // by the newly-persisted ready path. A generation that starts after this
    // snapshot cannot have appeared in the completed enumeration.
    let current_assets = state.storage.list_assets(None).await?;
    let protected_paths = current_assets
        .iter()
        .filter_map(|asset| asset.proxy_path.as_deref())
        .map(PathBuf::from)
        .collect::<HashSet<_>>();
    for asset in current_assets {
        if matches!(asset.proxy_status, MediaProxyStatus::Generating { .. }) {
            let id = asset.id.to_string();
            if !generating.contains(&id) {
                generating.push(id);
            }
        }
    }
    candidates.retain(|path| {
        if protected_paths.contains(path) {
            return false;
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        !generating
            .iter()
            .any(|asset_id| file_name.starts_with(&format!("{asset_id}-")))
    });

    let mut response = ProxyCleanupResponse {
        removed_files: 0,
        freed_bytes: 0,
        failed_files: Vec::new(),
        skipped_generating: generating.len(),
    };
    for path in candidates {
        let size = tokio::fs::symlink_metadata(&path)
            .await
            .map_or(0, |metadata| metadata.len());
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {
                response.removed_files += 1;
                response.freed_bytes = response.freed_bytes.saturating_add(size);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "proxy cleanup will retry this file later");
                response.failed_files.push(
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("unknown-proxy")
                        .to_owned(),
                );
            }
        }
    }
    state.events.publish("media_proxy", "cleaned", None);
    Ok(Json(response))
}
