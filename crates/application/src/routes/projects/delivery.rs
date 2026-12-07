use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use uuid::Uuid;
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
    let mut items = Vec::new();
    for clip in project
        .document
        .tracks
        .iter()
        .flat_map(|track| &track.clips)
    {
        if !clip.placement.enabled || (!selected.is_empty() && !selected.contains(&clip.id)) {
            continue;
        }
        if !matches!(
            clip.materialization_state()?,
            vibe_cs_domain::TimelineClipMaterializationState::Unrecorded
                | vibe_cs_domain::TimelineClipMaterializationState::Stale
        ) {
            continue;
        }
        let intent = clip
            .capture_intent
            .clone()
            .ok_or_else(|| ApiError::invalid(format!("clip {} has no Capture Intent", clip.id)))?;
        items.push(intent.into_recording_request(clip.id, &clip.name));
    }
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

pub(super) fn validate_project_export_request(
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
