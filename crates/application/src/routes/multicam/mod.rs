mod alignment;
mod tracks;

#[cfg(test)]
mod tests;

use std::collections::HashSet;

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::post,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    Project, ProjectChangeAuthor, ProjectChangeGroup, ProjectEditOperation, ProjectPatch,
    ProjectPatchScope, TrackKind,
};

use crate::{ApiError, ApiJson, ApiResult, AppState};

use self::{
    alignment::align_assets,
    tracks::{multicam_metadata, multicam_tracks, switch_clip_at},
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/multicam", post(create_multicam))
        .route(
            "/api/projects/{id}/multicam/switch",
            post(switch_multicam_angle),
        )
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
enum MulticamSyncMethod {
    Timecode,
    Audio,
    Marker,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
struct CreateMulticamRequest {
    base_revision: u64,
    asset_ids: Vec<Uuid>,
    sync_method: MulticamSyncMethod,
    marker_label: Option<String>,
    switch_audio: bool,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
struct SwitchMulticamAngleRequest {
    base_revision: u64,
    group_id: Uuid,
    angle: u32,
    timeline_time: f64,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
struct MulticamEditResponse {
    project: Project,
    change_group: ProjectChangeGroup,
    group_id: Uuid,
}

async fn create_multicam(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<CreateMulticamRequest>,
) -> ApiResult<Json<MulticamEditResponse>> {
    let project = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    if project.revision != request.base_revision {
        return Err(vibe_cs_domain::DomainError::Conflict(format!(
            "project is at revision {}, multicam creation expects {}",
            project.revision, request.base_revision
        ))
        .into());
    }
    let unique = request.asset_ids.iter().copied().collect::<HashSet<_>>();
    if unique.len() != request.asset_ids.len() || !(2..=9).contains(&unique.len()) {
        return Err(ApiError::invalid(
            "multicam requires 2 to 9 unique video assets",
        ));
    }
    let mut assets = Vec::with_capacity(request.asset_ids.len());
    for asset_id in request.asset_ids {
        let asset = state
            .storage
            .get_asset(asset_id)
            .await?
            .ok_or_else(|| ApiError::not_found("media asset"))?;
        if asset.project_id != Some(id)
            || (!asset.kind.eq_ignore_ascii_case("video")
                && !asset.kind.to_ascii_lowercase().starts_with("video/"))
            || asset
                .duration_seconds
                .is_none_or(|duration| !duration.is_finite() || duration <= 0.0)
        {
            return Err(ApiError::invalid(
                "multicam assets must be project video media with known duration",
            ));
        }
        assets.push(asset);
    }
    let alignments = align_assets(
        &state,
        assets,
        request.sync_method,
        request.marker_label.as_deref(),
    )
    .await?;
    let group_id = Uuid::new_v4();
    let (tracks, story_track) = multicam_tracks(
        &project,
        &alignments,
        group_id,
        request.sync_method,
        request.switch_audio,
    )?;
    let mut operations = vec![ProjectEditOperation::ReplaceTrack {
        track_id: project.document.story_track_id,
        track: Box::new(story_track),
    }];
    operations.extend(
        project
            .document
            .tracks
            .iter()
            .filter(|track| track.id != project.document.story_track_id)
            .map(|track| ProjectEditOperation::RemoveTrack { track_id: track.id }),
    );
    operations.extend(tracks.into_iter().enumerate().map(|(index, track)| {
        ProjectEditOperation::InsertTrack {
            index: index + 1,
            track: Box::new(track),
        }
    }));
    operations.push(ProjectEditOperation::ReplaceMarkers {
        markers: Vec::new(),
    });
    let patch = ProjectPatch {
        project_id: id,
        base_revision: project.revision,
        scope: ProjectPatchScope::Project,
        author: ProjectChangeAuthor::Human,
        reverts_change_group_id: None,
        summary: format!("Create {}-angle multicam", alignments.len()),
        operations,
    };
    let (project, change_group) = state
        .storage
        .apply_project_patch(patch, Uuid::new_v4(), chrono::Utc::now())
        .await?;
    state.events.publish("project", "edited", Some(id));
    Ok(Json(MulticamEditResponse {
        project,
        change_group,
        group_id,
    }))
}

async fn switch_multicam_angle(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<SwitchMulticamAngleRequest>,
) -> ApiResult<Json<MulticamEditResponse>> {
    let project = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    if project.revision != request.base_revision {
        return Err(vibe_cs_domain::DomainError::Conflict(format!(
            "project is at revision {}, multicam switch expects {}",
            project.revision, request.base_revision
        ))
        .into());
    }
    if !request.timeline_time.is_finite()
        || request.timeline_time < 0.0
        || request.timeline_time > project.document.duration_seconds
    {
        return Err(ApiError::invalid(
            "multicam switch time is outside the Project",
        ));
    }
    let mut selected_angle_available = false;
    let mut operations = Vec::new();
    for track in &project.document.tracks {
        if !matches!(track.kind, TrackKind::Video | TrackKind::Overlay) {
            continue;
        }
        let angle = track.clips.iter().find_map(|clip| {
            multicam_metadata(clip)
                .filter(|metadata| metadata.0 == request.group_id)
                .map(|metadata| metadata.1)
        });
        let Some(angle) = angle else {
            continue;
        };
        let mut changed = false;
        let mut clips = Vec::new();
        for clip in &track.clips {
            let belongs = multicam_metadata(clip)
                .is_some_and(|metadata| metadata.0 == request.group_id && metadata.1 == angle);
            if !belongs
                || request.timeline_time < clip.placement.start
                || request.timeline_time >= clip.placement.start + clip.placement.duration
            {
                clips.push(clip.clone());
                continue;
            }
            if angle == request.angle {
                selected_angle_available = true;
            }
            clips.extend(switch_clip_at(
                clip,
                request.timeline_time,
                angle == request.angle,
                project.document.fps,
            ));
            changed = true;
        }
        if changed {
            operations.push(ProjectEditOperation::ReplaceTrackClips {
                track_id: track.id,
                clips,
            });
        }
    }
    if !selected_angle_available {
        return Err(ApiError::invalid(
            "selected multicam angle has no media at the switch time",
        ));
    }
    if operations.is_empty() {
        return Err(ApiError::invalid("multicam group does not exist"));
    }
    let patch = ProjectPatch {
        project_id: id,
        base_revision: project.revision,
        scope: ProjectPatchScope::Project,
        author: ProjectChangeAuthor::Human,
        reverts_change_group_id: None,
        summary: format!("Switch multicam to angle {}", request.angle),
        operations,
    };
    let (project, change_group) = state
        .storage
        .apply_project_patch(patch, Uuid::new_v4(), chrono::Utc::now())
        .await?;
    state.events.publish("project", "edited", Some(id));
    Ok(Json(MulticamEditResponse {
        project,
        change_group,
        group_id: request.group_id,
    }))
}
