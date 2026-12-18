use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{
    EditingDocument, EditingDocumentSettings, Project, ProjectChangeAuthor, ProjectChangeGroup,
    ProjectEditLease, ProjectPatch, TimelineTrack, TrackKind,
};

use crate::project_delivery::ProjectDelivery;
use crate::{ApiError, ApiJson, ApiResult, AppState};

mod delivery;
mod nested;
mod types;

#[cfg(test)]
mod tests;

pub(in crate::routes) use self::delivery::validate_project_export_request;
use self::delivery::{
    cancel_export_chain, clear_render_previews, create_project_recording_plan, export_project,
    list_export_chains, list_render_previews, render_project_preview,
};
use self::nested::{create_nested_sequence, list_nested_sequence_media, refresh_nested_sequence};
pub(in crate::routes) use self::types::ProjectExportRequest;
use self::types::{
    CreateProjectRequest, ProjectDeliveryBlocker, ProjectDeliveryGate, ProjectPatchResult,
    RevertProjectChangeGroupRequest,
};

const PROJECT_RESOURCE: &str = "project";

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/projects", get(list_projects).post(create_project))
        .route(
            "/api/projects/{id}",
            get(get_project).patch(apply_patch).delete(delete_project),
        )
        .route("/api/projects/{id}/delivery-gate", get(get_delivery_gate))
        .route("/api/projects/{id}/change-groups", get(list_change_groups))
        .route(
            "/api/projects/{id}/recording-plan",
            axum::routing::post(create_project_recording_plan),
        )
        .route(
            "/api/projects/{id}/export",
            axum::routing::post(export_project),
        )
        .route("/api/projects/{id}/export-chains", get(list_export_chains))
        .route(
            "/api/projects/{id}/export-chains/{recording_job_id}",
            axum::routing::delete(cancel_export_chain),
        )
        .route(
            "/api/projects/{id}/render-previews",
            get(list_render_previews)
                .post(render_project_preview)
                .delete(clear_render_previews),
        )
        .route(
            "/api/projects/{id}/nested-sequences",
            get(list_nested_sequence_media).post(create_nested_sequence),
        )
        .route(
            "/api/projects/{id}/nested-sequences/{clip_id}/refresh",
            axum::routing::post(refresh_nested_sequence),
        )
        .route(
            "/api/projects/{id}/change-groups/{change_group_id}/revert",
            axum::routing::post(revert_change_group),
        )
        .route("/api/projects/{id}/edit-lease", get(get_edit_lease))
}

async fn list_projects(State(state): State<AppState>) -> ApiResult<Json<Vec<Project>>> {
    Ok(Json(state.storage.list_projects().await?))
}

async fn get_project(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Project>> {
    state
        .storage
        .get_project(id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("project"))
}

async fn get_delivery_gate(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ProjectDeliveryGate>> {
    let project = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    let delivery = ProjectDelivery::resolve(&state.storage, project.clone()).await?;
    let ready = delivery.is_ready();
    let blockers = delivery
        .blockers
        .into_iter()
        .map(|(clip_id, state)| ProjectDeliveryBlocker { clip_id, state })
        .collect::<Vec<_>>();
    Ok(Json(ProjectDeliveryGate {
        project_id: project.id,
        revision: project.revision,
        ready,
        blockers,
    }))
}

async fn create_project(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<CreateProjectRequest>,
) -> ApiResult<(StatusCode, Json<Project>)> {
    let now = Utc::now();
    let story_track_id = Uuid::new_v4();
    let project = Project {
        id: Uuid::new_v4(),
        name: request.name,
        revision: 1,
        document: EditingDocument {
            width: request.width,
            height: request.height,
            fps: request.fps,
            duration_seconds: 0.0,
            story_track_id,
            tracks: vec![TimelineTrack {
                id: story_track_id,
                name: "Story".to_owned(),
                kind: TrackKind::Video,
                order: 0,
                muted: false,
                solo: false,
                volume: 1.0,
                pan: 0.0,
                keyframes: Vec::new(),
                locked: false,
                hidden: false,
                clips: Vec::new(),
            }],
            markers: Vec::new(),
            settings: EditingDocumentSettings {
                source_demo_ids: request.source_demo_ids,
                ripple_sequence_markers: false,
                use_media_proxies: false,
            },
        },
        created_at: now,
        updated_at: now,
    };
    let project = state.storage.create_project(project).await?;
    state
        .events
        .publish(PROJECT_RESOURCE, "created", Some(project.id));
    Ok((StatusCode::CREATED, Json(project)))
}

async fn apply_patch(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(patch): ApiJson<ProjectPatch>,
) -> ApiResult<Json<ProjectPatchResult>> {
    if patch.project_id != id {
        return Err(ApiError::invalid(
            "project patch id does not match the route",
        ));
    }
    let (project, change_group) = state
        .storage
        .apply_project_patch(patch, Uuid::new_v4(), Utc::now())
        .await?;
    state.events.publish(PROJECT_RESOURCE, "edited", Some(id));
    Ok(Json(ProjectPatchResult {
        project,
        change_group,
    }))
}

async fn delete_project(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    if !state.storage.delete_project(id).await? {
        return Err(ApiError::not_found("project"));
    }
    state.events.publish(PROJECT_RESOURCE, "deleted", Some(id));
    Ok(StatusCode::NO_CONTENT)
}

async fn list_change_groups(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<ProjectChangeGroup>>> {
    Ok(Json(
        state.storage.list_project_change_groups(id, 200).await?,
    ))
}

async fn revert_change_group(
    State(state): State<AppState>,
    Path((id, change_group_id)): Path<(Uuid, Uuid)>,
    ApiJson(request): ApiJson<RevertProjectChangeGroupRequest>,
) -> ApiResult<Json<ProjectPatchResult>> {
    let (project, change_group) = state
        .storage
        .revert_project_change_group(
            id,
            change_group_id,
            request.expected_revision,
            ProjectChangeAuthor::Human,
            Uuid::new_v4(),
            Utc::now(),
        )
        .await?;
    state.events.publish(PROJECT_RESOURCE, "edited", Some(id));
    Ok(Json(ProjectPatchResult {
        project,
        change_group,
    }))
}

async fn get_edit_lease(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Option<ProjectEditLease>>> {
    Ok(Json(state.storage.get_project_edit_lease(id).await?))
}

pub(in crate::routes) fn require_project_revision(
    project: &Project,
    expected: u64,
    operation: &str,
) -> ApiResult<()> {
    if project.revision == expected {
        return Ok(());
    }
    Err(vibe_cs_domain::DomainError::Conflict(format!(
        "Project is at revision {}, {operation} expects {expected}",
        project.revision
    ))
    .into())
}
