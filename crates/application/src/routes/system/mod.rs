mod config;
mod diagnostics;
mod hlae;

#[cfg(test)]
mod tests_config;
#[cfg(test)]
mod tests_diagnostics;

use std::{convert::Infallible, io, path::Path};

use axum::{
    Json, Router,
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, post},
};
use chrono::Utc;
use futures_util::stream;
use serde::Serialize;
use ts_rs::TS;
use walkdir::WalkDir;

use crate::{ApiResult, AppState};

pub(super) use self::hlae::current_hlae_status;

const MAXIMUM_STORAGE_SCAN_ENTRIES: usize = 500_000;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/app/runtime-state", get(runtime_state))
        .route(
            "/api/config",
            get(config::get_config).put(config::put_config),
        )
        .route("/api/config/detect-paths", post(diagnostics::detect_paths))
        .route("/api/config/quick-check", get(diagnostics::quick_check))
        .route("/api/hlae/status", get(hlae::hlae_status))
        .route("/api/storage/status", get(storage_status))
        .route("/api/status/setup", get(diagnostics::setup_status))
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct StorageStatusResponse {
    data_dir: String,
    directory_bytes: u64,
    filesystem_total_bytes: u64,
    filesystem_available_bytes: u64,
    file_count: u64,
    directory_count: u64,
    scan_complete: bool,
    checked_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct DirectoryUsage {
    bytes: u64,
    files: u64,
    directories: u64,
    complete: bool,
}

async fn storage_status(State(state): State<AppState>) -> ApiResult<Json<StorageStatusResponse>> {
    let data_dir = state.data_dir().clone();
    let snapshot = tokio::task::spawn_blocking(move || storage_snapshot(&data_dir))
        .await
        .map_err(|error| {
            crate::ApiError::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "storage_status_failed",
                format!("storage status task failed: {error}"),
            )
        })??;
    Ok(Json(snapshot))
}

fn storage_snapshot(data_dir: &Path) -> io::Result<StorageStatusResponse> {
    std::fs::create_dir_all(data_dir)?;
    let usage = directory_usage(data_dir, MAXIMUM_STORAGE_SCAN_ENTRIES);
    Ok(StorageStatusResponse {
        data_dir: dunce::simplified(data_dir).to_string_lossy().into_owned(),
        directory_bytes: usage.bytes,
        filesystem_total_bytes: fs4::total_space(data_dir)?,
        filesystem_available_bytes: fs4::available_space(data_dir)?,
        file_count: usage.files,
        directory_count: usage.directories,
        scan_complete: usage.complete,
        checked_at: Utc::now(),
    })
}

fn directory_usage(root: &Path, maximum_entries: usize) -> DirectoryUsage {
    let mut usage = DirectoryUsage {
        complete: true,
        ..DirectoryUsage::default()
    };
    for (index, entry) in WalkDir::new(root)
        .follow_links(false)
        .max_depth(32)
        .into_iter()
        .enumerate()
    {
        if index >= maximum_entries {
            usage.complete = false;
            break;
        }
        let Ok(entry) = entry else {
            usage.complete = false;
            continue;
        };
        let Ok(metadata) = entry.metadata() else {
            usage.complete = false;
            continue;
        };
        if metadata.is_file() {
            usage.files = usage.files.saturating_add(1);
            usage.bytes = usage.bytes.saturating_add(metadata.len());
        } else if metadata.is_dir() {
            usage.directories = usage.directories.saturating_add(1);
        }
    }
    usage
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct RuntimeStateResponse {
    version: &'static str,
    data_dir: String,
    active_recording_job: Option<uuid::Uuid>,
    runtime_session: &'static str,
}

async fn runtime_state(State(state): State<AppState>) -> Json<RuntimeStateResponse> {
    let (runtime_session, active_recording_job) = state.runtime_session_snapshot().await;
    Json(RuntimeStateResponse {
        version: env!("CARGO_PKG_VERSION"),
        data_dir: dunce::simplified(state.data_dir())
            .to_string_lossy()
            .into_owned(),
        active_recording_job,
        runtime_session,
    })
}

pub(crate) async fn events(
    State(state): State<AppState>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.events.subscribe();
    let stream = stream::unfold(receiver, |mut receiver| async move {
        loop {
            match receiver.recv().await {
                Ok(change) => {
                    let event = Event::default()
                        .event("changed")
                        .json_data(change)
                        .unwrap_or_else(|_| Event::default().event("changed"));
                    return Some((Ok(event), receiver));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}
