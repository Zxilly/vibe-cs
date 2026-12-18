use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    JobStatus, PendingExportChain, PendingExportChainStatus, RecordingJob, RecordingRequest,
};

use crate::{
    ApiError, ApiJson, ApiResult, AppState,
    recording_materialization::observe_recording,
    routes::projects::{
        ProjectExportRequest, require_project_revision, validate_project_export_request,
    },
    state::RecordingPlanLeaseState,
};

use super::{
    execution_status,
    jobs::{clear_active_job, reserve_active_job},
    parse_id,
    plan::{ProjectRecordingSource, recording_plan_binding},
};

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct RecordingExecutionResponse {
    job_id: Uuid,
    status: &'static str,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExecuteRecordingPlanRequest {
    offline_insecure_acknowledged: bool,
    #[serde(default)]
    auto_export: Option<ProjectExportRequest>,
}

pub(super) async fn execute_plan(
    State(state): State<AppState>,
    Path((project_id, id)): Path<(Uuid, String)>,
    ApiJson(request): ApiJson<ExecuteRecordingPlanRequest>,
) -> ApiResult<Json<RecordingExecutionResponse>> {
    if !request.offline_insecure_acknowledged {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "hlae_offline_insecure_acknowledgement_required",
            "Managed HLAE starts a new CS2 process with -insecure for offline Demo playback only; acknowledge this boundary before recording",
        ));
    }
    let plan_id = parse_id(&id)?;
    loop {
        let (job_id, lease, waiter) = {
            let mut leases = state.recording_plans.lock().await;
            let Some(lease) = leases.get(&plan_id) else {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "recording_plan_unavailable",
                    "Recording plan is missing or no longer available",
                ));
            };
            if lease.project_source.map(|source| source.project_id) != Some(project_id) {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "recording_plan_project_mismatch",
                    "Recording plan does not belong to this Project",
                ));
            }
            let lease_state = lease.state;
            let expired =
                lease.expires_at <= Utc::now() || lease.deadline <= tokio::time::Instant::now();
            if expired && !matches!(lease_state, RecordingPlanLeaseState::Starting { .. }) {
                leases.remove(&plan_id);
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "recording_plan_expired",
                    "Recording plan expired; create a new plan before recording",
                ));
            }
            let lease = leases
                .get_mut(&plan_id)
                .expect("recording plan existence was checked while holding its lock");
            match lease_state {
                RecordingPlanLeaseState::Ready => {
                    let job_id = Uuid::new_v4();
                    let state = RecordingPlanLeaseState::Starting { job_id };
                    lease.state = state;
                    lease.transitions.send_replace(state);
                    (job_id, Some(lease.clone()), None)
                }
                RecordingPlanLeaseState::Starting { job_id } => {
                    (job_id, None, Some(lease.transitions.subscribe()))
                }
                RecordingPlanLeaseState::Started { job_id } => (job_id, None, None),
            }
        };
        if let Some(mut waiter) = waiter {
            let _ = waiter.changed().await;
            continue;
        }
        let Some(lease) = lease else {
            return existing_recording_execution(&state, job_id).await;
        };
        let mut plan_start = RecordingPlanStartReservation::new(state.clone(), plan_id, job_id);
        let current_binding = match recording_plan_binding(
            &state,
            &lease.items,
            lease.retry_of,
            lease.project_source,
        )
        .await
        {
            Ok(binding) => binding,
            Err(error) => {
                restore_recording_plan(&state, plan_id, job_id).await;
                plan_start.disarm();
                return Err(error);
            }
        };
        if current_binding != lease.binding_sha256 {
            remove_recording_plan(&state, plan_id, job_id).await;
            plan_start.disarm();
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "recording_plan_stale",
                "Recording plan inputs changed; create a new plan before recording",
            ));
        }
        if lease.deadline <= tokio::time::Instant::now() {
            remove_recording_plan(&state, plan_id, job_id).await;
            plan_start.disarm();
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "recording_plan_expired",
                "Recording plan expired; create a new plan before recording",
            ));
        }
        let execution = start_recording_job(
            &state,
            job_id,
            lease.items,
            lease.retry_of,
            lease.project_source,
            request.auto_export.clone(),
        )
        .await;
        let response = match execution {
            Ok(response) => {
                mark_recording_plan_started(&state, plan_id, job_id).await;
                Ok(response)
            }
            Err(error) => {
                restore_recording_plan(&state, plan_id, job_id).await;
                Err(error)
            }
        };
        plan_start.disarm();
        return response;
    }
}

async fn start_recording_job(
    state: &AppState,
    job_id: Uuid,
    items: Vec<RecordingRequest>,
    retry_of: Option<Uuid>,
    project_source: Option<ProjectRecordingSource>,
    auto_export: Option<ProjectExportRequest>,
) -> ApiResult<Json<RecordingExecutionResponse>> {
    let now = Utc::now();
    let pending_chain =
        build_pending_export_chain(state, job_id, retry_of, project_source, auto_export, now)
            .await?;
    let job = RecordingJob {
        id: job_id,
        retry_of,
        status: JobStatus::Queued,
        items,
        current_index: 0,
        progress: 0.0,
        message: "Queued".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };
    let mut reservation = reserve_active_job(state, job.id).await?;

    if let Some(source) = project_source {
        state
            .storage
            .bind_project_recording_run(job.id, source.project_id)
            .await?;
    }
    if let Some(chain) = &pending_chain {
        state
            .storage
            .put_pending_export_chain(chain.clone())
            .await?;
    }

    let job_id = job.id;
    let job = match state.recording.execute(job).await {
        Ok(job) => job,
        Err(error) => {
            if pending_chain.is_some() {
                let _ = state.storage.delete_pending_export_chain(job_id).await;
            }
            clear_active_job(state, job_id).await;
            reservation.disarm();
            return Err(error.into());
        }
    };
    let status = execution_status(job.status);
    observe_recording(state.clone(), job.id).await;
    reservation.disarm();
    state
        .events
        .publish("recording_job", "changed", Some(job.id));
    if pending_chain.is_some() {
        state
            .events
            .publish("export_chain", "created", Some(job.id));
    }
    Ok(Json(RecordingExecutionResponse {
        job_id: job.id,
        status,
    }))
}

async fn build_pending_export_chain(
    state: &AppState,
    job_id: Uuid,
    retry_of: Option<Uuid>,
    project_source: Option<ProjectRecordingSource>,
    auto_export: Option<ProjectExportRequest>,
    now: chrono::DateTime<Utc>,
) -> ApiResult<Option<PendingExportChain>> {
    let Some(source) = project_source else {
        if auto_export.is_some() {
            return Err(ApiError::invalid(
                "chained export requires a project-bound recording plan",
            ));
        }
        return Ok(None);
    };
    if let Some(export_request) = auto_export {
        if !export_request.confirm {
            return Err(ApiError::new(
                StatusCode::PRECONDITION_REQUIRED,
                "project_export_confirmation_required",
                "Chained final export requires explicit human confirmation",
            ));
        }
        let project = state
            .storage
            .get_project(source.project_id)
            .await?
            .ok_or_else(|| ApiError::not_found("project"))?;
        require_project_revision(
            &project,
            export_request.expected_revision,
            "chained export confirmation",
        )?;
        validate_project_export_request(&export_request, project.document.duration_seconds)?;
        return Ok(Some(PendingExportChain {
            recording_job_id: job_id,
            project_id: source.project_id,
            base_revision: project.revision,
            encoder: export_request.encoder,
            quality: export_request.quality,
            range_start_seconds: export_request.range_start_seconds,
            range_end_seconds: export_request.range_end_seconds,
            status: PendingExportChainStatus::WaitingForRecording,
            export_job_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        }));
    }
    // If retrying a recording job whose persisted export chain failed only
    // because the parent recording was interrupted, inherit the pending chain.
    if let Some(parent_id) = retry_of
        && let Some(parent_chain) = state.storage.get_pending_export_chain(parent_id).await?
        && parent_chain.project_id == source.project_id
        && parent_chain.export_job_id.is_none()
        && matches!(
            parent_chain.status,
            PendingExportChainStatus::WaitingForRecording | PendingExportChainStatus::Failed
        )
    {
        return Ok(Some(PendingExportChain {
            recording_job_id: job_id,
            project_id: parent_chain.project_id,
            base_revision: parent_chain.base_revision,
            encoder: parent_chain.encoder,
            quality: parent_chain.quality,
            range_start_seconds: parent_chain.range_start_seconds,
            range_end_seconds: parent_chain.range_end_seconds,
            status: PendingExportChainStatus::WaitingForRecording,
            export_job_id: None,
            error: None,
            created_at: now,
            updated_at: now,
        }));
    }
    Ok(None)
}

async fn existing_recording_execution(
    state: &AppState,
    job_id: Uuid,
) -> ApiResult<Json<RecordingExecutionResponse>> {
    let job = state
        .storage
        .get_recording_job(job_id)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "recording_job_not_registered",
                "Recording runtime did not durably register the started job",
            )
        })?;
    let status = execution_status(job.status);
    Ok(Json(RecordingExecutionResponse { job_id, status }))
}

struct RecordingPlanStartReservation {
    state: AppState,
    plan_id: Uuid,
    job_id: Uuid,
    armed: bool,
}

impl RecordingPlanStartReservation {
    fn new(state: AppState, plan_id: Uuid, job_id: Uuid) -> Self {
        Self {
            state,
            plan_id,
            job_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RecordingPlanStartReservation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let state = self.state.clone();
        let plan_id = self.plan_id;
        let job_id = self.job_id;
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!(%plan_id, %job_id, "unable to reconcile an abandoned recording plan start outside a Tokio runtime");
            return;
        };
        runtime.spawn(async move {
            reconcile_abandoned_recording_plan_start(&state, plan_id, job_id).await;
        });
    }
}

async fn reconcile_abandoned_recording_plan_start(state: &AppState, plan_id: Uuid, job_id: Uuid) {
    match state.storage.get_recording_job(job_id).await {
        Ok(Some(_)) => mark_recording_plan_started(state, plan_id, job_id).await,
        Ok(None) => {
            clear_active_job(state, job_id).await;
            restore_recording_plan(state, plan_id, job_id).await;
        }
        Err(error) => {
            tracing::error!(%error, %plan_id, %job_id, "unable to reconcile an abandoned recording plan start");
            remove_recording_plan(state, plan_id, job_id).await;
        }
    }
}

async fn mark_recording_plan_started(state: &AppState, plan_id: Uuid, job_id: Uuid) {
    let mut leases = state.recording_plans.lock().await;
    if let Some(lease) = leases.get_mut(&plan_id)
        && lease.state == (RecordingPlanLeaseState::Starting { job_id })
    {
        let state = RecordingPlanLeaseState::Started { job_id };
        lease.state = state;
        lease.transitions.send_replace(state);
    }
}

async fn restore_recording_plan(state: &AppState, plan_id: Uuid, job_id: Uuid) {
    let mut leases = state.recording_plans.lock().await;
    if let Some(lease) = leases.get_mut(&plan_id)
        && lease.state == (RecordingPlanLeaseState::Starting { job_id })
    {
        lease.state = RecordingPlanLeaseState::Ready;
        lease
            .transitions
            .send_replace(RecordingPlanLeaseState::Ready);
    }
}

async fn remove_recording_plan(state: &AppState, plan_id: Uuid, job_id: Uuid) {
    let mut leases = state.recording_plans.lock().await;
    if leases
        .get(&plan_id)
        .is_some_and(|lease| lease.state == (RecordingPlanLeaseState::Starting { job_id }))
    {
        leases.remove(&plan_id);
    }
}
