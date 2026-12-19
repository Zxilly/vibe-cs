use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use vibe_cs_domain::{JobStatus, RecordingJob};

use crate::{ApiError, ApiResult, AppState, recording_materialization::observe_recording};

use super::parse_id;

pub(super) async fn cancel_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<RecordingJob>> {
    let id = parse_id(&id)?;
    let job = state
        .storage
        .get_recording_job(id)
        .await?
        .ok_or_else(|| ApiError::not_found("recording job"))?;
    if matches!(
        job.status,
        JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled
    ) {
        state.release_recording_session(id).await;
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "job_not_cancellable",
            "Recording job is already terminal",
        ));
    }
    let acquired = state.reserve_recording_session(id, true).await?;
    let job = match state.recording.cancel(job).await {
        Ok(job) => job,
        Err(error) => {
            if acquired {
                state.release_recording_session(id).await;
            }
            return Err(error.into());
        }
    };
    if job.status.is_terminal() {
        state.release_recording_session(id).await;
    }
    state.storage.put_recording_job(job.clone()).await?;
    observe_recording(state.clone(), id).await;
    Ok(Json(job))
}
