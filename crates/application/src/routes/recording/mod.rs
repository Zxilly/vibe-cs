mod execution;
mod jobs;

use axum::{Router, routing::post};
use uuid::Uuid;
use vibe_cs_domain::JobStatus;

use crate::{ApiError, ApiResult, AppState};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/projects/{project_id}/record",
            post(execution::start_project_recording),
        )
        .route("/api/recording/jobs/{id}/cancel", post(jobs::cancel_job))
}

fn parse_id(id: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| ApiError::invalid("id must be a UUID"))
}

const fn execution_status(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Queued | JobStatus::Preparing => "queued",
        JobStatus::Running | JobStatus::Cancelling => "running",
        JobStatus::Completed => "completed",
        JobStatus::Failed => "failed",
        JobStatus::Cancelled => "cancelled",
    }
}
