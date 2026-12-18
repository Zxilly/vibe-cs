//! Resolves one Project Head into delivery evidence and immutable render inputs.
//!
//! Readiness and execution use the same source selection. The render Adapter never
//! reopens the Project Head after human confirmation.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    JobStatus, MediaAsset, MediaMetadataStatus, Project, RecordingRequest, TimelineClipMaterial,
    TimelineClipMaterializationState,
};
use vibe_cs_storage::Storage;

use crate::{ApiError, ApiResult};

#[derive(Debug, Clone)]
pub struct ProjectRenderSource {
    pub path: PathBuf,
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRenderOptions {
    pub encoder: String,
    pub quality: u8,
    #[serde(default)]
    pub range_start_seconds: Option<f64>,
    #[serde(default)]
    pub range_end_seconds: Option<f64>,
}

/// A checked snapshot, including the exact media chosen for nested sequences.
#[derive(Debug)]
pub struct PreparedProjectRender {
    project: Project,
    sources: HashMap<Uuid, ProjectRenderSource>,
}

impl PreparedProjectRender {
    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn into_parts(self) -> (Project, HashMap<Uuid, ProjectRenderSource>) {
        (self.project, self.sources)
    }
}

#[derive(Debug)]
pub struct ProjectDelivery {
    project: Project,
    sources: HashMap<Uuid, ProjectRenderSource>,
    pub(crate) blockers: Vec<(Uuid, TimelineClipMaterializationState)>,
}

impl ProjectDelivery {
    /// Resolves current media evidence for this exact, already-read Project Head.
    ///
    /// Uses the current global [`vibe_cs_domain::RecordingDefaults`] to validate
    /// Take fingerprints, and reuses any matching, verified on-disk `RecordedClip`
    /// in storage for unrecorded or stale capture clips without requiring a fresh
    /// CS2/HLAE capture.
    ///
    /// # Errors
    /// Returns storage errors or invalid capture-fingerprint errors.
    pub async fn resolve(storage: &Storage, mut project: Project) -> ApiResult<Self> {
        let recording_defaults = storage.get_config().await?.unwrap_or_default().recording;
        let mut blockers = project.delivery_blockers(&recording_defaults)?;
        let mut sources: HashMap<Uuid, ProjectRenderSource> = HashMap::new();
        let mut resolved_from_cache: HashSet<Uuid> = HashSet::new();

        for clip in project
            .document
            .tracks
            .iter_mut()
            .flat_map(|track| &mut track.clips)
            .filter(|clip| clip.placement.enabled)
        {
            if let Some((_, blocker_state)) = blockers.iter().find(|(id, _)| *id == clip.id) {
                if matches!(
                    blocker_state,
                    TimelineClipMaterializationState::Unrecorded
                        | TimelineClipMaterializationState::Stale
                ) && let Some(intent) = &clip.capture_intent
                    && let Some((cached_clip, fingerprint)) =
                        resolve_cached_take(storage, clip, intent, &recording_defaults).await?
                {
                    let asset_id = cached_clip.id;
                    sources.insert(
                        asset_id,
                        ProjectRenderSource {
                            path: cached_clip.path.into(),
                            kind: "video".to_owned(),
                        },
                    );
                    clip.material = TimelineClipMaterial::Take {
                        take_id: asset_id,
                        asset_id,
                        capture_fingerprint: fingerprint,
                        media_duration_seconds: cached_clip.duration_seconds,
                    };
                    resolved_from_cache.insert(clip.id);
                }
                continue;
            }
            let dependency = if let Some(text) = &clip.text {
                text.font_asset_id
            } else {
                match clip.material {
                    TimelineClipMaterial::Take { asset_id, .. }
                    | TimelineClipMaterial::Asset { asset_id, .. } => Some(asset_id),
                    TimelineClipMaterial::Sequence { project_id, .. } => Some(project_id),
                    TimelineClipMaterial::Planned => None,
                }
            };
            let Some(source_id) = dependency else {
                continue;
            };
            let source = match clip.material {
                TimelineClipMaterial::Sequence {
                    project_id,
                    project_revision,
                    media_duration_seconds,
                } if clip.text.is_none() => {
                    resolve_sequence_media(
                        storage,
                        clip.id,
                        project_id,
                        project_revision,
                        media_duration_seconds,
                    )
                    .await?
                    .1
                }
                _ => match sources.get(&source_id) {
                    Some(source) => Some(source.clone()),
                    None => resolve_asset(storage, source_id).await?,
                },
            };
            if let Some(source) = source {
                sources.insert(source_id, source);
            } else if let Some(intent) = &clip.capture_intent
                && let Some((cached_clip, fingerprint)) =
                    resolve_cached_take(storage, clip, intent, &recording_defaults).await?
            {
                let asset_id = cached_clip.id;
                sources.insert(
                    asset_id,
                    ProjectRenderSource {
                        path: cached_clip.path.into(),
                        kind: "video".to_owned(),
                    },
                );
                clip.material = TimelineClipMaterial::Take {
                    take_id: asset_id,
                    asset_id,
                    capture_fingerprint: fingerprint,
                    media_duration_seconds: cached_clip.duration_seconds,
                };
            } else {
                blockers.push((clip.id, TimelineClipMaterializationState::Stale));
            }
        }
        if !resolved_from_cache.is_empty() {
            blockers.retain(|(id, _)| !resolved_from_cache.contains(id));
        }
        Ok(Self {
            project,
            sources,
            blockers,
        })
    }

    /// Selects exactly the Capture Intents whose footage this delivery cannot
    /// reuse: unrecorded clips, Takes whose capture fingerprint no longer
    /// matches (camera, presentation or source edits), and Takes whose media
    /// file is gone. Post-only edits keep a matching Take and select nothing.
    /// The delivery gate and the Project recording plan share this selection,
    /// so every blocker the gate reports is a request the recorder receives.
    ///
    /// # Errors
    /// Returns an invalid-input error when an explicitly selected blocker has
    /// no Capture Intent and therefore cannot be recorded.
    pub fn recording_requests(&self, selected: &HashSet<Uuid>) -> ApiResult<Vec<RecordingRequest>> {
        let mut requests = Vec::new();
        for clip in self
            .project
            .document
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
        {
            if !selected.is_empty() && !selected.contains(&clip.id) {
                continue;
            }
            let recordable_blocker = self.blockers.iter().any(|(id, state)| {
                *id == clip.id
                    && matches!(
                        state,
                        TimelineClipMaterializationState::Unrecorded
                            | TimelineClipMaterializationState::Stale
                    )
            });
            if !recordable_blocker {
                continue;
            }
            let Some(intent) = clip.capture_intent.clone() else {
                if selected.contains(&clip.id) {
                    return Err(ApiError::invalid(format!(
                        "clip {} has no Capture Intent",
                        clip.id
                    )));
                }
                continue;
            };
            requests.push(intent.into_recording_request(clip.id, &clip.name));
        }
        Ok(requests)
    }

    pub fn is_ready(&self) -> bool {
        // The Editing Document derives duration from enabled clips, including text.
        self.project.document.duration_seconds > 0.0 && self.blockers.is_empty()
    }

    /// Match the renderer's half-open clip intersections for In/Out exports.
    pub(crate) fn for_range(mut self, start: Option<f64>, end: Option<f64>) -> Self {
        if let (Some(start), Some(end)) = (start, end) {
            let visible: HashSet<_> = self
                .project
                .document
                .tracks
                .iter()
                .flat_map(|track| &track.clips)
                .filter(|clip| {
                    clip.placement.start < end
                        && clip.placement.start + clip.placement.duration > start
                })
                .map(|clip| clip.id)
                .collect();
            self.blockers.retain(|(id, _)| visible.contains(id));
        }
        self
    }

    /// Consumes complete delivery evidence as an immutable render input.
    ///
    /// # Errors
    /// Returns a precondition failure for empty content or unavailable clip media.
    pub fn into_render(self, code: &'static str) -> ApiResult<PreparedProjectRender> {
        if !self.is_ready() {
            return Err(ApiError::new(
                axum::http::StatusCode::PRECONDITION_FAILED,
                code,
                if self.blockers.is_empty() {
                    "The Project has no enabled content to deliver".to_owned()
                } else {
                    format!(
                        "{} enabled clips do not have compatible media",
                        self.blockers.len()
                    )
                },
            ));
        }
        Ok(PreparedProjectRender {
            project: self.project,
            sources: self.sources,
        })
    }
}

async fn resolve_asset(
    storage: &Storage,
    asset_id: Uuid,
) -> ApiResult<Option<ProjectRenderSource>> {
    if let Some(asset) = storage.get_asset(asset_id).await? {
        let asset = project_media_availability(asset).await;
        return Ok((!matches!(
            asset.metadata_status,
            MediaMetadataStatus::Unavailable { .. }
        ))
        .then(|| ProjectRenderSource {
            path: asset.path.into(),
            kind: asset.kind,
        }));
    }
    // Recorded media retains its identity; no video copy is needed.
    let Some(clip) = storage.get_recorded_clip(asset_id).await? else {
        return Ok(None);
    };
    Ok(source_file_exists(&clip.path)
        .await
        .then(|| ProjectRenderSource {
            path: clip.path.into(),
            kind: "video".to_owned(),
        }))
}

#[derive(Debug, Clone, Copy, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(crate) enum NestedSequenceMediaStatus {
    Ready,
    Rendering,
    Stale,
    Failed,
    Missing,
}

#[derive(Debug, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub(crate) struct NestedSequenceMedia {
    pub(crate) clip_id: Uuid,
    pub(crate) project_id: Uuid,
    pub(crate) expected_revision: u64,
    pub(crate) current_revision: u64,
    pub(crate) status: NestedSequenceMediaStatus,
    pub(crate) preview_job_id: Option<Uuid>,
}

pub(crate) async fn resolve_sequence_media(
    storage: &Storage,
    clip_id: Uuid,
    project_id: Uuid,
    expected_revision: u64,
    media_duration_seconds: f64,
) -> ApiResult<(NestedSequenceMedia, Option<ProjectRenderSource>)> {
    let nested = storage.get_project(project_id).await?;
    let current_revision = nested.as_ref().map_or(0, |project| project.revision);
    let previews = storage
        .list_export_jobs(Some(project_id))
        .await?
        .into_iter()
        .filter(|record| {
            record.kind == "project_preview"
                && record.job.project_revision == expected_revision
                && record.job.range_start_seconds <= 0.001
                && record.job.range_end_seconds + 0.001 >= media_duration_seconds
        })
        .collect::<Vec<_>>();
    let mut chosen = previews.first();
    let mut source = None;
    let status = if nested.is_none() {
        NestedSequenceMediaStatus::Missing
    } else if current_revision != expected_revision {
        NestedSequenceMediaStatus::Stale
    } else {
        // An existing successful preview remains usable while a newer attempt
        // renders or fails. Every caller receives this exact same choice.
        for preview in &previews {
            if preview.job.status == JobStatus::Completed
                && source_file_exists(&preview.job.output_path).await
            {
                chosen = Some(preview);
                source = Some(ProjectRenderSource {
                    path: preview.job.output_path.clone().into(),
                    kind: "video".to_owned(),
                });
                break;
            }
        }
        if source.is_some() {
            NestedSequenceMediaStatus::Ready
        } else {
            match chosen.map(|preview| preview.job.status) {
                Some(
                    JobStatus::Queued
                    | JobStatus::Preparing
                    | JobStatus::Running
                    | JobStatus::Cancelling,
                ) => NestedSequenceMediaStatus::Rendering,
                Some(JobStatus::Failed | JobStatus::Cancelled) => NestedSequenceMediaStatus::Failed,
                Some(JobStatus::Completed) | None => NestedSequenceMediaStatus::Missing,
            }
        }
    };
    Ok((
        NestedSequenceMedia {
            clip_id,
            project_id,
            expected_revision,
            current_revision,
            status,
            preview_job_id: chosen.map(|preview| preview.job.id),
        },
        source,
    ))
}

async fn resolve_cached_take(
    storage: &Storage,
    clip: &vibe_cs_domain::TimelineClip,
    intent: &vibe_cs_domain::CaptureIntent,
    recording_defaults: &vibe_cs_domain::RecordingDefaults,
) -> ApiResult<Option<(vibe_cs_domain::RecordedClip, String)>> {
    let fingerprint = intent.fingerprint(recording_defaults)?;
    let candidates = storage
        .find_recorded_clips_by_spec_fingerprint(fingerprint.clone())
        .await?;
    for candidate in candidates {
        if candidate.demo_id != Some(intent.demo_id) {
            continue;
        }
        if !candidate.duration_seconds.is_finite()
            || candidate.duration_seconds <= 0.0
            || !clip.placement_fits_media(candidate.duration_seconds)
        {
            continue;
        }
        if source_file_exists_non_empty(&candidate.path).await {
            return Ok(Some((candidate, fingerprint)));
        }
    }
    Ok(None)
}

async fn source_file_exists(path: &str) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_file())
}

async fn source_file_exists_non_empty(path: &str) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
}

/// Overlays current source-file availability without changing the stored asset.
pub(crate) async fn project_media_availability(mut asset: MediaAsset) -> MediaAsset {
    let unavailable = match tokio::fs::metadata(&asset.path).await {
        Ok(metadata) if metadata.is_file() => None,
        Ok(_) => Some("source media path is not a regular file".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Some("source media file is missing; relink it to continue editing".to_owned())
        }
        Err(_) => {
            Some("source media file is unavailable; relink it to continue editing".to_owned())
        }
    };
    if let Some(message) = unavailable {
        asset.metadata_status = MediaMetadataStatus::Unavailable { message };
    }
    asset
}

#[cfg(test)]
mod tests;
