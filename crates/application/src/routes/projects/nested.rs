use axum::{
    Json,
    extract::{Path, State},
};
use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{
    EditingDocument, Project, ProjectChangeAuthor, ProjectEditOperation, ProjectPatch,
    ProjectPatchScope, TimelineClip, TimelineClipMaterial, TimelineClipTransitions,
    TimelinePlacement, TimelineTrack, TrackKind, Transform,
};

use crate::project_delivery::{
    NestedSequenceMedia, ProjectDelivery, ProjectRenderOptions, resolve_sequence_media,
};
use crate::{ApiError, ApiJson, ApiResult, AppState};

use super::PROJECT_RESOURCE;
use super::types::{
    CreateNestedSequenceRequest, CreateNestedSequenceResponse, RefreshNestedSequenceRequest,
    RefreshNestedSequenceResponse,
};

pub(super) async fn list_nested_sequence_media(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<NestedSequenceMedia>>> {
    let parent = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    let mut items = Vec::new();
    for clip in parent.document.tracks.iter().flat_map(|track| &track.clips) {
        let TimelineClipMaterial::Sequence {
            project_id,
            project_revision,
            media_duration_seconds,
        } = clip.material
        else {
            continue;
        };
        let (media, _) = resolve_sequence_media(
            &state.storage,
            clip.id,
            project_id,
            project_revision,
            media_duration_seconds,
        )
        .await?;
        items.push(media);
    }
    Ok(Json(items))
}

async fn start_nested_preview(state: &AppState, nested: &Project) -> Option<Uuid> {
    let input = match ProjectDelivery::resolve(&state.storage, nested.clone())
        .await
        .and_then(|delivery| delivery.into_render("project_preview_delivery_gate_failed"))
    {
        Ok(input) => input,
        Err(error) => {
            tracing::warn!(%error, project_id = %nested.id, "nested sequence is not ready to preview");
            return None;
        }
    };
    match state
        .exports
        .start(
            "project_preview",
            input,
            ProjectRenderOptions {
                encoder: "auto".to_owned(),
                quality: 70,
                range_start_seconds: Some(0.0),
                range_end_seconds: Some(nested.document.duration_seconds),
            },
        )
        .await
    {
        Ok(job) => {
            state.events.publish("export_job", "created", Some(job.id));
            Some(job.id)
        }
        Err(error) => {
            tracing::warn!(%error, project_id = %nested.id, "nested sequence preview was not started");
            None
        }
    }
}

pub(super) async fn refresh_nested_sequence(
    State(state): State<AppState>,
    Path((id, clip_id)): Path<(Uuid, Uuid)>,
    ApiJson(request): ApiJson<RefreshNestedSequenceRequest>,
) -> ApiResult<Json<RefreshNestedSequenceResponse>> {
    let parent = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    if parent.revision != request.base_revision {
        return Err(vibe_cs_domain::DomainError::Conflict(format!(
            "project is at revision {}, nested refresh expects {}",
            parent.revision, request.base_revision
        ))
        .into());
    }
    let story = parent
        .document
        .tracks
        .iter()
        .find(|track| track.id == parent.document.story_track_id)
        .ok_or_else(|| ApiError::invalid("Story track does not exist"))?;
    let index = story
        .clips
        .iter()
        .position(|clip| clip.id == clip_id)
        .ok_or_else(|| ApiError::not_found("nested sequence clip"))?;
    let TimelineClipMaterial::Sequence { project_id, .. } = story.clips[index].material else {
        return Err(ApiError::invalid("selected clip is not a nested sequence"));
    };
    let nested = state
        .storage
        .get_project(project_id)
        .await?
        .ok_or_else(|| ApiError::not_found("nested sequence"))?;
    let old_duration = story.clips[index].placement.duration;
    let new_duration = nested.document.duration_seconds;
    let delta = new_duration - old_duration;
    let mut clips = story.clips.clone();
    let nested_name = {
        let replacement = &mut clips[index];
        replacement.material = TimelineClipMaterial::Sequence {
            project_id,
            project_revision: nested.revision,
            media_duration_seconds: new_duration,
        };
        replacement.placement.duration = new_duration;
        replacement.placement.source_in = 0.0;
        replacement.placement.source_out = new_duration;
        replacement.speed_segments.clear();
        replacement.name.clone()
    };
    for clip in clips.iter_mut().skip(index + 1) {
        clip.placement.start += delta;
    }
    let patch = ProjectPatch {
        project_id: id,
        base_revision: parent.revision,
        scope: ProjectPatchScope::Project,
        author: ProjectChangeAuthor::Human,
        reverts_change_group_id: None,
        summary: format!("Refresh nested sequence: {nested_name}"),
        operations: vec![ProjectEditOperation::ReplaceTrackClips {
            track_id: story.id,
            clips,
        }],
    };
    let (parent_project, change_group) = state
        .storage
        .apply_project_patch(patch, Uuid::new_v4(), Utc::now())
        .await?;
    state.events.publish(PROJECT_RESOURCE, "edited", Some(id));
    let preview_job_id = start_nested_preview(&state, &nested).await;
    Ok(Json(RefreshNestedSequenceResponse {
        parent_project,
        change_group,
        preview_job_id,
    }))
}

pub(super) async fn create_nested_sequence(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<CreateNestedSequenceRequest>,
) -> ApiResult<Json<CreateNestedSequenceResponse>> {
    let parent = state
        .storage
        .get_project(id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    if parent.revision != request.base_revision {
        return Err(vibe_cs_domain::DomainError::Conflict(format!(
            "project is at revision {}, nesting expects {}",
            parent.revision, request.base_revision
        ))
        .into());
    }
    let name = request.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::invalid(
            "nested sequence name must contain 1 to 200 characters",
        ));
    }
    let selected_ids = request
        .clip_ids
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    if selected_ids.is_empty() || selected_ids.len() > 500 {
        return Err(ApiError::invalid(
            "nested sequence requires between 1 and 500 selected clips",
        ));
    }
    let story = parent
        .document
        .tracks
        .iter()
        .find(|track| track.id == parent.document.story_track_id)
        .ok_or_else(|| ApiError::invalid("Story track does not exist"))?;
    if story.locked {
        return Err(
            vibe_cs_domain::DomainError::Conflict("Story track is locked".to_owned()).into(),
        );
    }
    let selected_indices = story
        .clips
        .iter()
        .enumerate()
        .filter_map(|(index, clip)| selected_ids.contains(&clip.id).then_some(index))
        .collect::<Vec<_>>();
    if selected_indices.len() != selected_ids.len() {
        return Err(ApiError::invalid(
            "nested sequence currently accepts clips from the Story track only",
        ));
    }
    let first_index = *selected_indices.first().expect("non-empty selection");
    let last_index = *selected_indices.last().expect("non-empty selection");
    if last_index - first_index + 1 != selected_indices.len() {
        return Err(ApiError::invalid(
            "nested sequence selection must be consecutive on the Story track",
        ));
    }
    let selected = &story.clips[first_index..=last_index];
    if selected.iter().any(|clip| !clip.placement.enabled) {
        return Err(ApiError::invalid("disabled Story clips cannot be nested"));
    }
    let range_start = selected
        .iter()
        .map(|clip| clip.placement.start)
        .fold(f64::INFINITY, f64::min);
    let range_end = selected
        .iter()
        .map(|clip| clip.placement.start + clip.placement.duration)
        .fold(0.0_f64, f64::max);
    let duration = range_end - range_start;
    if !duration.is_finite() || duration <= 0.0 {
        return Err(ApiError::invalid("nested sequence duration is invalid"));
    }
    let nested_id = Uuid::new_v4();
    let nested_story_id = Uuid::new_v4();
    let now = Utc::now();
    let nested_clips = selected
        .iter()
        .map(|clip| {
            let mut clip = clip.clone();
            clip.id = Uuid::new_v4();
            clip.placement.start -= range_start;
            clip.group_id = None;
            clip.link_group_id = None;
            clip
        })
        .collect::<Vec<_>>();
    let nested_project = Project {
        id: nested_id,
        name: name.to_owned(),
        revision: 1,
        document: EditingDocument {
            width: parent.document.width,
            height: parent.document.height,
            fps: parent.document.fps,
            duration_seconds: duration,
            story_track_id: nested_story_id,
            tracks: vec![TimelineTrack {
                id: nested_story_id,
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
                clips: nested_clips,
            }],
            markers: parent
                .document
                .markers
                .iter()
                .filter(|marker| marker.time >= range_start && marker.time < range_end)
                .cloned()
                .map(|mut marker| {
                    marker.id = Uuid::new_v4();
                    marker.time -= range_start;
                    marker
                })
                .collect(),
            settings: parent.document.settings.clone(),
        },
        created_at: now,
        updated_at: now,
    };
    let nested_clip = TimelineClip {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        capture_intent: None,
        material: TimelineClipMaterial::Sequence {
            project_id: nested_id,
            project_revision: 1,
            media_duration_seconds: duration,
        },
        placement: TimelinePlacement {
            start: range_start,
            duration,
            source_in: 0.0,
            source_out: duration,
            speed: 1.0,
            reverse: false,
            frame_hold_source_time: None,
            volume: 1.0,
            pan: 0.0,
            enabled: true,
        },
        transform: Transform::default(),
        effects: Vec::new(),
        transitions: TimelineClipTransitions::default(),
        text: None,
        metadata: serde_json::json!({"nested_sequence":true}),
        group_id: None,
        link_group_id: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    };
    let mut parent_clips = story.clips[..first_index].to_vec();
    parent_clips.push(nested_clip);
    parent_clips.extend_from_slice(&story.clips[last_index + 1..]);
    let patch = ProjectPatch {
        project_id: id,
        base_revision: parent.revision,
        scope: ProjectPatchScope::Project,
        author: ProjectChangeAuthor::Human,
        reverts_change_group_id: None,
        summary: format!("Create nested sequence: {name}"),
        operations: vec![ProjectEditOperation::ReplaceTrackClips {
            track_id: story.id,
            clips: parent_clips,
        }],
    };
    let (parent_project, nested_project, change_group) = state
        .storage
        .create_nested_project(nested_project, patch, Uuid::new_v4(), now)
        .await?;
    state
        .events
        .publish(PROJECT_RESOURCE, "created", Some(nested_project.id));
    state.events.publish(PROJECT_RESOURCE, "edited", Some(id));
    let preview_job_id = start_nested_preview(&state, &nested_project).await;
    Ok(Json(CreateNestedSequenceResponse {
        parent_project,
        nested_project,
        change_group,
        preview_job_id,
    }))
}
