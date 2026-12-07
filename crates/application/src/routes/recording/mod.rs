mod execution;
mod jobs;
mod plan;

use axum::{
    Router,
    routing::{get, post},
};
use uuid::Uuid;
use vibe_cs_domain::JobStatus;

use crate::{ApiError, ApiResult, AppState};

pub(super) use self::plan::create_recording_plan;
pub(crate) use self::plan::{ProjectRecordingSource, RecordingPlanResponse};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/projects/{project_id}/recording-plans/{id}/execute",
            post(execution::execute_plan),
        )
        .route("/api/recording/jobs/{id}", get(jobs::get_job))
        .route(
            "/api/recording/jobs/{id}/retry-plan",
            post(plan::retry_plan),
        )
        .route("/api/recording/jobs/{id}/cancel", post(jobs::cancel_job))
        .route("/api/recording/abort", post(jobs::abort_active))
}

// ---------------------------------------------------------------------------
// Pre-recording checks
// ---------------------------------------------------------------------------

/// The managed recordings directory. Mirrors runtime's
/// `RECORDED_CLIP_DIRECTORY`: every published clip is a direct child of
/// `<data dir>/recordings`, and the capture stages its frames on the same
/// volume.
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
