use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{PendingExportChain, PendingExportChainStatus};
use vibe_cs_storage::ExportJobRecord;

use crate::project_delivery::{ProjectDelivery, ProjectRenderOptions};
use crate::{ApiError, ApiJson, ApiResult, AppState};

use super::require_project_revision;
use super::types::{
    ProjectExportRequest, ProjectExportResponse, ProjectRecordingPlanRequest,
    ProjectRenderPreviewCleanup, ProjectRenderPreviewRequest,
};

pub(super) async fn create_project_recording_plan(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<ProjectRecordingPlanRequest>,
) -> ApiResult<Json<crate::routes::recording::RecordingPlanResponse>> {
    let project = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    require_project_revision(
        &project,
        request.expected_revision,
        "recording confirmation",
    )?;
    let selected = request
        .clip_ids
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    // The gate and the plan read one delivery resolution, so a Take that is
    // fingerprint-current but lost its media file is re-recorded, and every
    // reusable Take is left alone.
    let items = ProjectDelivery::resolve(&state.storage, project)
        .await?
        .recording_requests(&selected)?;
    crate::routes::recording::create_recording_plan(
        &state,
        items,
        None,
        Some(crate::routes::recording::ProjectRecordingSource { project_id: id }),
    )
    .await
}

pub(super) async fn export_project(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<ProjectExportRequest>,
) -> ApiResult<Json<ProjectExportResponse>> {
    if !request.confirm {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "project_export_confirmation_required",
            "Final export requires explicit human confirmation",
        ));
    }
    let project = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    require_project_revision(&project, request.expected_revision, "export confirmation")?;
    validate_project_export_request(&request, project.document.duration_seconds)?;
    let input = ProjectDelivery::resolve(&state.storage, project)
        .await?
        .for_range(request.range_start_seconds, request.range_end_seconds)
        .into_render("project_delivery_gate_failed")?;
    let job = state
        .exports
        .start(
            "project",
            input,
            ProjectRenderOptions {
                encoder: request.encoder,
                quality: request.quality,
                range_start_seconds: request.range_start_seconds,
                range_end_seconds: request.range_end_seconds,
            },
        )
        .await?;
    state.events.publish("export_job", "created", Some(job.id));
    Ok(Json(ProjectExportResponse {
        job_id: job.id,
        status: format!("{:?}", job.status).to_lowercase(),
    }))
}

pub(super) async fn list_render_previews(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<ExportJobRecord>>> {
    let previews = state
        .storage
        .list_export_jobs(Some(id))
        .await?
        .into_iter()
        .filter(|record| record.kind == "project_preview")
        .collect();
    Ok(Json(previews))
}

pub(super) async fn render_project_preview(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<ProjectRenderPreviewRequest>,
) -> ApiResult<Json<ProjectExportResponse>> {
    let project = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    let export_request = ProjectExportRequest {
        expected_revision: project.revision,
        confirm: true,
        encoder: request.encoder,
        quality: request.quality,
        range_start_seconds: Some(request.range_start_seconds),
        range_end_seconds: Some(request.range_end_seconds),
    };
    validate_project_export_request(&export_request, project.document.duration_seconds)?;
    let input = ProjectDelivery::resolve(&state.storage, project)
        .await?
        .into_render("project_preview_delivery_gate_failed")?;
    let job = state
        .exports
        .start(
            "project_preview",
            input,
            ProjectRenderOptions {
                encoder: export_request.encoder,
                quality: export_request.quality,
                range_start_seconds: export_request.range_start_seconds,
                range_end_seconds: export_request.range_end_seconds,
            },
        )
        .await?;
    state.events.publish("export_job", "created", Some(job.id));
    Ok(Json(ProjectExportResponse {
        job_id: job.id,
        status: format!("{:?}", job.status).to_lowercase(),
    }))
}

pub(super) async fn clear_render_previews(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ProjectRenderPreviewCleanup>> {
    let records = state
        .storage
        .list_export_jobs(Some(id))
        .await?
        .into_iter()
        .filter(|record| record.kind == "project_preview")
        .collect::<Vec<_>>();
    let preview_root = state.data_dir().join("previews");
    let mut removed = 0_u32;
    let mut cancellation_requested = 0_u32;
    for record in records {
        if !record.job.status.is_terminal() {
            state.exports.cancel(record.job.id).await?;
            cancellation_requested = cancellation_requested.saturating_add(1);
            continue;
        }
        remove_managed_preview_file(&preview_root, &record.job.output_path).await?;
        if state.storage.delete_export_job(record.job.id).await? {
            removed = removed.saturating_add(1);
        }
    }
    state.events.publish("export_job", "changed", None);
    Ok(Json(ProjectRenderPreviewCleanup {
        removed,
        cancellation_requested,
    }))
}

async fn remove_managed_preview_file(root: &std::path::Path, path: &str) -> ApiResult<()> {
    let requested = std::path::PathBuf::from(path);
    if !requested.exists() {
        return Ok(());
    }
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|_| ApiError::invalid("render preview root is unavailable"))?;
    let canonical_path = tokio::fs::canonicalize(&requested)
        .await
        .map_err(|_| ApiError::invalid("render preview path is unavailable"))?;
    if canonical_path.parent() != Some(canonical_root.as_path()) {
        return Err(ApiError::invalid(
            "render preview path is outside the managed preview directory",
        ));
    }
    tokio::fs::remove_file(canonical_path)
        .await
        .map_err(|error| {
            ApiError::invalid(format!("render preview could not be removed: {error}"))
        })?;
    Ok(())
}

pub(super) async fn list_export_chains(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<PendingExportChain>>> {
    let _ = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    Ok(Json(
        state.storage.list_pending_export_chains(Some(id)).await?,
    ))
}

pub(super) async fn cancel_export_chain(
    State(state): State<AppState>,
    Path((project_id, recording_job_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<PendingExportChain>> {
    let Some(mut chain) = state
        .storage
        .get_pending_export_chain(recording_job_id)
        .await?
    else {
        return Err(ApiError::not_found("pending export chain"));
    };
    if chain.project_id != project_id {
        return Err(ApiError::not_found("pending export chain"));
    }
    if chain.status.is_terminal() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "export_chain_not_cancellable",
            "Pending export chain is already terminal",
        ));
    }
    chain.status = PendingExportChainStatus::Cancelled;
    chain.error = Some("Chained export was cancelled by user".to_owned());
    chain.updated_at = Utc::now();
    let updated = state.storage.put_pending_export_chain(chain).await?;
    state
        .events
        .publish("export_chain", "cancelled", Some(recording_job_id));
    Ok(Json(updated))
}

pub(in crate::routes) fn validate_project_export_request(
    request: &ProjectExportRequest,
    duration_seconds: f64,
) -> ApiResult<()> {
    if !(1..=100).contains(&request.quality) {
        return Err(ApiError::invalid(
            "export quality must be between 1 and 100",
        ));
    }
    if !matches!(
        request.encoder.trim().to_ascii_lowercase().as_str(),
        "auto" | "libopenh264" | "h264_mf" | "h264_nvenc" | "hevc_nvenc" | "h264_amf" | "h264_qsv"
    ) {
        return Err(ApiError::invalid("export encoder is not supported"));
    }
    let start = request.range_start_seconds.unwrap_or(0.0);
    let end = request.range_end_seconds.unwrap_or(duration_seconds);
    if !start.is_finite()
        || !end.is_finite()
        || start < 0.0
        || end <= start
        || end > duration_seconds + 0.001
    {
        return Err(ApiError::invalid("export range is outside the project"));
    }
    Ok(())
}
