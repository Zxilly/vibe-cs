use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use uuid::Uuid;
use vibe_cs_domain::{JobStatus, RecordingJob};

use crate::{ApiError, ApiResult, AppState, recording_materialization::observe_recording};

use super::parse_id;

pub(super) async fn get_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<RecordingJob>> {
    let job = state
        .storage
        .get_recording_job(parse_id(&id)?)
        .await?
        .ok_or_else(|| ApiError::not_found("recording job"))?;
    Ok(Json(job))
}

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
        clear_active_job(&state, id).await;
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "job_not_cancellable",
            "Recording job is already terminal",
        ));
    }
    let mut reservation = claim_active_job(&state, id).await?;
    let job = match state.recording.cancel(job).await {
        Ok(job) => job,
        Err(error) => {
            if let Some(reservation) = &mut reservation {
                clear_active_job(&state, id).await;
                reservation.disarm();
            }
            return Err(error.into());
        }
    };
    if job.status.is_terminal() {
        clear_active_job(&state, id).await;
    }
    if let Some(reservation) = &mut reservation {
        reservation.disarm();
    }
    state.storage.put_recording_job(job.clone()).await?;
    observe_recording(state.clone(), id).await;
    state.events.publish("recording_job", "changed", Some(id));
    Ok(Json(job))
}

pub(super) async fn abort_active(State(state): State<AppState>) -> ApiResult<StatusCode> {
    let id = (*state.active_recording.lock().await).ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "no_active_job",
            "No recording job is active",
        )
    })?;
    let Some(job) = state.storage.get_recording_job(id).await? else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "recording_job_starting",
            "The active recording job has not started yet",
        ));
    };
    if job.status.is_terminal() {
        clear_active_job(&state, id).await;
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "job_not_cancellable",
            "Recording job is already terminal",
        ));
    }
    let job = state.recording.cancel(job).await?;
    if job.status.is_terminal() {
        clear_active_job(&state, id).await;
    }
    state.storage.put_recording_job(job.clone()).await?;
    observe_recording(state.clone(), id).await;
    state.events.publish("recording_job", "cancelled", Some(id));
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn reserve_active_job(
    state: &AppState,
    id: Uuid,
) -> ApiResult<ActiveJobReservation> {
    state.reserve_recording_session(id, false).await?;
    Ok(ActiveJobReservation::new(state.clone(), id))
}

async fn claim_active_job(state: &AppState, id: Uuid) -> ApiResult<Option<ActiveJobReservation>> {
    let acquired = state.reserve_recording_session(id, true).await?;
    Ok(acquired.then(|| ActiveJobReservation::new(state.clone(), id)))
}

pub(super) struct ActiveJobReservation {
    state: AppState,
    id: Uuid,
    armed: bool,
}

impl ActiveJobReservation {
    fn new(state: AppState, id: Uuid) -> Self {
        Self {
            state,
            id,
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ActiveJobReservation {
    fn drop(&mut self) {
        if self.armed {
            let state = self.state.clone();
            let id = self.id;
            tokio::spawn(async move {
                observe_recording(state, id).await;
            });
        }
    }
}

pub(super) async fn clear_active_job(state: &AppState, id: Uuid) {
    state.release_recording_session(id).await;
}
