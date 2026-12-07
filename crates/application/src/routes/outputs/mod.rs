mod cleanup;
mod filesystem;
mod listing;
mod mutations;
mod types;

#[cfg(test)]
mod tests_mutations;
#[cfg(test)]
mod tests_recovery;

use axum::{
    Router,
    http::StatusCode,
    routing::{get, patch, post},
};
use uuid::Uuid;

use crate::{ApiError, ApiResult, AppState};

pub(crate) use self::types::OutputMediaInfo;
use self::types::{OutputKind, StoredOutput};

const MAXIMUM_BATCH_SIZE: usize = 200;
const MAXIMUM_OUTPUT_SCAN_PER_KIND: u32 = 2_000;
const MAXIMUM_STAGED_CLEANUP: usize = 200;
const RECORDINGS_DIRECTORY: &str = "recordings";
const EXPORTS_DIRECTORY: &str = "exports";
const PREVIEWS_DIRECTORY: &str = "previews";
const TRASH_DIRECTORY: &str = ".output-trash";

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/outputs", get(listing::list_outputs))
        .route(
            "/api/outputs/{kind}/{id}",
            patch(mutations::rename_output).delete(mutations::delete_output),
        )
        .route(
            "/api/outputs/{kind}/{id}/stream",
            get(listing::stream_output).head(listing::head_output),
        )
        .route(
            "/api/outputs/batch-delete",
            post(mutations::batch_delete_outputs),
        )
        .route(
            "/api/outputs/cleanup-missing",
            post(cleanup::cleanup_missing_outputs),
        )
        .route(
            "/api/outputs/cleanup-staged",
            post(cleanup::cleanup_staged_outputs),
        )
        .route(
            "/api/outputs/recovery-scan",
            get(cleanup::scan_recovery_outputs),
        )
}

async fn load_output(state: &AppState, kind: OutputKind, id: Uuid) -> ApiResult<StoredOutput> {
    match kind {
        OutputKind::Recording => state
            .storage
            .get_recorded_clip(id)
            .await?
            .map(StoredOutput::Recording)
            .ok_or_else(|| ApiError::not_found("recorded output")),
        OutputKind::Export => state
            .storage
            .get_export_job(id)
            .await?
            .map(StoredOutput::Export)
            .ok_or_else(|| ApiError::not_found("export output")),
    }
}

async fn persist_output(state: &AppState, output: StoredOutput) -> ApiResult<()> {
    match output {
        StoredOutput::Recording(clip) => {
            state.storage.put_recorded_clip(clip).await?;
        }
        StoredOutput::Export(record) => {
            state.storage.put_export_job(record).await?;
        }
    }
    Ok(())
}

async fn delete_output_record(state: &AppState, output: &StoredOutput) -> ApiResult<bool> {
    let deleted = match output {
        StoredOutput::Recording(clip) => state.storage.delete_recorded_clip(clip.id).await?,
        StoredOutput::Export(record) => state.storage.delete_export_job(record.job.id).await?,
    };
    if deleted {
        Ok(true)
    } else {
        Err(ApiError::not_found("output record"))
    }
}

fn publish_output_change(state: &AppState, kind: OutputKind, id: Uuid, action: &str) {
    let topic = match kind {
        OutputKind::Recording => "recorded_clip",
        OutputKind::Export => "export_job",
    };
    state.events.publish(topic, action, Some(id));
}

fn parse_id(id: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| ApiError::invalid("invalid output id"))
}

fn conflict(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "output_conflict", message)
}
