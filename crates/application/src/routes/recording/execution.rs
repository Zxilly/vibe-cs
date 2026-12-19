use std::collections::HashSet;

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
    JobStatus, PendingExportChain, PendingExportChainStatus, Project, RecordingJob,
};

use crate::{
    ApiError, ApiJson, ApiResult, AppState,
    project_delivery::ProjectDelivery,
    recording_materialization::observe_recording,
    routes::projects::{
        ProjectExportRequest, require_project_revision, validate_project_export_request,
    },
};

use super::execution_status;

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(crate) struct ProjectAutoExportRequest {
    #[serde(default)]
    #[ts(optional)]
    pub(crate) expected_revision: Option<u64>,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) confirm: Option<bool>,
    pub(crate) encoder: String,
    pub(crate) quality: u8,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) range_start_seconds: Option<f64>,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) range_end_seconds: Option<f64>,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(crate) struct StartProjectRecordingRequest {
    pub(crate) expected_revision: u64,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) clip_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) offline_insecure_acknowledged: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) auto_export: Option<ProjectAutoExportRequest>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct RecordingExecutionResponse {
    job_id: Uuid,
    status: &'static str,
}

pub(super) async fn start_project_recording(
    State(state): State<AppState>,
    Path(project_id): Path<Uuid>,
    ApiJson(request): ApiJson<StartProjectRecordingRequest>,
) -> ApiResult<Json<RecordingExecutionResponse>> {
    if request.offline_insecure_acknowledged == Some(false) {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "hlae_offline_insecure_acknowledgement_required",
            "Managed HLAE starts a new CS2 process with -insecure for offline Demo playback only; acknowledge this boundary before recording",
        ));
    }
    let project = state
        .storage
        .get_project(project_id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    require_project_revision(
        &project,
        request.expected_revision,
        "recording confirmation",
    )?;
    let selected = request
        .clip_ids
        .unwrap_or_default()
        .into_iter()
        .collect::<HashSet<_>>();
    let items = ProjectDelivery::resolve(&state.storage, project.clone())
        .await?
        .recording_requests(&selected)?;
    if items.is_empty() {
        return Err(ApiError::invalid(
            "recording queue must contain at least one executable item",
        ));
    }

    let now = Utc::now();
    let job_id = Uuid::new_v4();
    let pending_chain = build_pending_export_chain(&project, job_id, request.auto_export, now)?;

    state.recording.preflight(&items).await?;
    state.reserve_recording_session(job_id, false).await?;

    let job = RecordingJob {
        id: job_id,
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

    if let Err(error) = state
        .storage
        .bind_project_recording_run(job_id, project_id)
        .await
    {
        state.release_recording_session(job_id).await;
        return Err(error.into());
    }
    if let Some(chain) = &pending_chain
        && let Err(error) = state.storage.put_pending_export_chain(chain.clone()).await
    {
        state.release_recording_session(job_id).await;
        return Err(error.into());
    }

    let job = match state.recording.execute(job).await {
        Ok(job) => job,
        Err(error) => {
            if pending_chain.is_some() {
                let _ = state.storage.delete_pending_export_chain(job_id).await;
            }
            state.release_recording_session(job_id).await;
            return Err(error.into());
        }
    };
    let status = execution_status(job.status);
    observe_recording(state.clone(), job.id).await;
    Ok(Json(RecordingExecutionResponse {
        job_id: job.id,
        status,
    }))
}

fn build_pending_export_chain(
    project: &Project,
    job_id: Uuid,
    auto_export: Option<ProjectAutoExportRequest>,
    now: chrono::DateTime<Utc>,
) -> ApiResult<Option<PendingExportChain>> {
    let Some(export_request) = auto_export else {
        return Ok(None);
    };
    if export_request.confirm == Some(false) {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "project_export_confirmation_required",
            "Chained final export requires explicit human confirmation",
        ));
    }
    let expected_revision = export_request.expected_revision.unwrap_or(project.revision);
    require_project_revision(project, expected_revision, "chained export confirmation")?;
    let validated = ProjectExportRequest {
        expected_revision,
        confirm: true,
        encoder: export_request.encoder,
        quality: export_request.quality,
        range_start_seconds: export_request.range_start_seconds,
        range_end_seconds: export_request.range_end_seconds,
    };
    validate_project_export_request(&validated, project.document.duration_seconds)?;
    Ok(Some(PendingExportChain {
        recording_job_id: job_id,
        project_id: project.id,
        base_revision: project.revision,
        encoder: validated.encoder,
        quality: validated.quality,
        range_start_seconds: validated.range_start_seconds,
        range_end_seconds: validated.range_end_seconds,
        status: PendingExportChainStatus::WaitingForRecording,
        export_job_id: None,
        error: None,
        created_at: now,
        updated_at: now,
    }))
}
