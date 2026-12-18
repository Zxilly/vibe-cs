use std::collections::HashSet;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::DomainError;

use super::{
    EditingDocument, Project, ProjectChangeAuthor, ProjectChangeGroup, ProjectChangeGroupStatus,
    ProjectEditOperation, ProjectPatch, ProjectPatchScope, TimelineClipMaterial,
    TimelineClipMaterializationState, TimelineTrack,
    validate::{derived_document_duration, invalid},
};

const MAX_PROJECT_PATCH_OPERATIONS: usize = 1_024;

impl Project {
    /// Checks the complete current project document.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidInput`] when the project or timeline is inconsistent.
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.name.trim().is_empty() {
            return Err(invalid("project name cannot be empty"));
        }
        if self.revision == 0 {
            return Err(invalid("project revision must be positive"));
        }
        self.document.validate()
    }

    /// Returns whether any canonical Timeline Clip resolves through the asset.
    #[must_use]
    pub fn references_media_asset(&self, asset_id: Uuid) -> bool {
        self.document.tracks.iter().any(|track| {
            track.clips.iter().any(|clip| match &clip.material {
                TimelineClipMaterial::Take {
                    asset_id: current, ..
                }
                | TimelineClipMaterial::Asset {
                    asset_id: current, ..
                } => *current == asset_id,
                TimelineClipMaterial::Planned | TimelineClipMaterial::Sequence { .. } => false,
            })
        })
    }

    /// Applies one revision-bound patch and returns its undoable Change Group.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::Conflict`] for a stale revision and
    /// [`DomainError::InvalidInput`] for an invalid operation or resulting document.
    pub fn apply_patch(
        &mut self,
        patch: ProjectPatch,
        change_group_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<ProjectChangeGroup, DomainError> {
        if patch.project_id != self.id {
            return Err(invalid("project patch targets another project"));
        }
        if patch.base_revision != self.revision {
            return Err(DomainError::Conflict(format!(
                "project is at revision {}, patch was based on {}",
                self.revision, patch.base_revision
            )));
        }
        let summary = patch.summary.trim();
        if summary.is_empty() || summary.chars().count() > 400 {
            return Err(invalid(
                "project patch summary must contain 1 to 400 characters",
            ));
        }
        if patch.operations.is_empty() || patch.operations.len() > MAX_PROJECT_PATCH_OPERATIONS {
            return Err(invalid("project patch must contain 1 to 1024 operations"));
        }
        validate_patch_scope(&patch.scope)?;

        let from_revision = self.revision;
        let mut staged = self.clone();
        let mut inverse_operations = Vec::with_capacity(patch.operations.len());
        for operation in &patch.operations {
            inverse_operations.push(staged.apply_operation(operation.clone())?);
        }
        staged.normalize_track_order();
        staged.normalize_document_duration();
        staged.revision = staged
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("project revision overflow"))?;
        staged.updated_at = now;
        staged.validate()?;
        inverse_operations.reverse();

        let to_revision = staged.revision;
        *self = staged;
        Ok(ProjectChangeGroup {
            id: change_group_id,
            project_id: self.id,
            from_revision,
            to_revision,
            author: patch.author,
            status: ProjectChangeGroupStatus::Completed,
            summary: summary.to_owned(),
            reverts_change_group_id: patch.reverts_change_group_id,
            operations: patch.operations,
            inverse_operations,
            created_at: now,
            completed_at: now,
        })
    }

    /// Reverts a Change Group only when its inverse preserves later edits.
    ///
    /// The inverse and forward operations must round-trip the current editing
    /// state. This allows unrelated later edits while refusing an old full-track
    /// inverse that would overwrite newer clip changes. Both trials stay local;
    /// only the inverse becomes one new Change Group.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::Conflict`] when later edits make the inverse unsafe,
    /// or [`DomainError::InvalidInput`] for a group from a different Project.
    pub fn revert_change_group(
        &mut self,
        target: &ProjectChangeGroup,
        author: ProjectChangeAuthor,
        inverse_group_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<ProjectChangeGroup, DomainError> {
        if target.project_id != self.id {
            return Err(invalid("change group belongs to another project"));
        }
        let conflict = || {
            DomainError::Conflict(format!(
                "Cannot revert '{}': later edits affect the same content. No changes were made; review or undo those later edits first.",
                target.summary,
            ))
        };
        let mut reverted = self.clone();
        let inverse = reverted
            .apply_patch(
                ProjectPatch {
                    project_id: self.id,
                    base_revision: self.revision,
                    scope: ProjectPatchScope::Project,
                    author,
                    reverts_change_group_id: Some(target.id),
                    summary: format!("Revert: {}", target.summary)
                        .chars()
                        .take(400)
                        .collect(),
                    operations: target.inverse_operations.clone(),
                },
                inverse_group_id,
                now,
            )
            .map_err(|_| conflict())?;
        let mut replayed = reverted.clone();
        replayed
            .apply_patch(
                ProjectPatch {
                    project_id: self.id,
                    base_revision: replayed.revision,
                    scope: ProjectPatchScope::Project,
                    author: target.author.clone(),
                    reverts_change_group_id: None,
                    summary: target.summary.clone(),
                    operations: target.operations.clone(),
                },
                target.id,
                now,
            )
            .map_err(|_| conflict())?;
        if replayed.name != self.name || replayed.document != self.document {
            return Err(conflict());
        }
        *self = reverted;
        Ok(inverse)
    }

    /// Returns enabled clips that block final delivery.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::Internal`] only when a capture fingerprint cannot be produced.
    pub fn unresolved_delivery_clips(
        &self,
        defaults: &crate::RecordingDefaults,
    ) -> Result<Vec<Uuid>, DomainError> {
        Ok(self
            .delivery_blockers(defaults)?
            .into_iter()
            .map(|(clip_id, _state)| clip_id)
            .collect())
    }

    /// Returns enabled media clips and their materialization state when they block delivery.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::Internal`] when a clip's capture fingerprint cannot be produced.
    pub fn delivery_blockers(
        &self,
        defaults: &crate::RecordingDefaults,
    ) -> Result<Vec<(Uuid, TimelineClipMaterializationState)>, DomainError> {
        let mut blockers = Vec::new();
        for clip in self.document.tracks.iter().flat_map(|track| &track.clips) {
            if !clip.placement.enabled || clip.text.is_some() {
                continue;
            }
            let state = clip.materialization_state(defaults)?;
            if state != TimelineClipMaterializationState::Recorded {
                blockers.push((clip.id, state));
            }
        }
        Ok(blockers)
    }

    fn apply_operation(
        &mut self,
        operation: ProjectEditOperation,
    ) -> Result<ProjectEditOperation, DomainError> {
        match operation {
            ProjectEditOperation::RenameProject { name } => {
                let previous = std::mem::replace(&mut self.name, name);
                Ok(ProjectEditOperation::RenameProject { name: previous })
            }
            ProjectEditOperation::ReplaceSettings { settings } => {
                let previous = std::mem::replace(&mut self.document.settings, settings);
                Ok(ProjectEditOperation::ReplaceSettings { settings: previous })
            }
            ProjectEditOperation::ReplaceMarkers { markers } => {
                let previous = std::mem::replace(&mut self.document.markers, markers);
                Ok(ProjectEditOperation::ReplaceMarkers { markers: previous })
            }
            ProjectEditOperation::InsertTrack { index, track } => {
                if index > self.document.tracks.len() {
                    return Err(invalid("track insertion index is out of range"));
                }
                let track_id = track.id;
                self.document.tracks.insert(index, *track);
                Ok(ProjectEditOperation::RemoveTrack { track_id })
            }
            ProjectEditOperation::RemoveTrack { track_id } => {
                let index = self
                    .document
                    .tracks
                    .iter()
                    .position(|track| track.id == track_id)
                    .ok_or_else(|| invalid("track does not exist"))?;
                let track = self.document.tracks.remove(index);
                Ok(ProjectEditOperation::InsertTrack {
                    index,
                    track: Box::new(track),
                })
            }
            ProjectEditOperation::ReplaceTrack { track_id, track } => {
                if track.id != track_id {
                    return Err(invalid("replacement track identity changed"));
                }
                let current = self
                    .document
                    .tracks
                    .iter_mut()
                    .find(|candidate| candidate.id == track_id)
                    .ok_or_else(|| invalid("track does not exist"))?;
                let previous = std::mem::replace(current, *track);
                Ok(ProjectEditOperation::ReplaceTrack {
                    track_id,
                    track: Box::new(previous),
                })
            }
            ProjectEditOperation::ReorderTracks { track_ids } => {
                let previous = self.document.tracks.iter().map(|track| track.id).collect();
                reorder_tracks(&mut self.document.tracks, &track_ids)?;
                Ok(ProjectEditOperation::ReorderTracks {
                    track_ids: previous,
                })
            }
            ProjectEditOperation::InsertClip {
                track_id,
                index,
                clip,
            } => {
                let track = find_track_mut(&mut self.document, track_id)?;
                if index > track.clips.len() {
                    return Err(invalid("clip insertion index is out of range"));
                }
                let clip_id = clip.id;
                track.clips.insert(index, *clip);
                Ok(ProjectEditOperation::RemoveClip { clip_id })
            }
            ProjectEditOperation::RemoveClip { clip_id } => {
                let (track_id, index) = find_clip_location(&self.document, clip_id)?;
                let track = find_track_mut(&mut self.document, track_id)?;
                let clip = track.clips.remove(index);
                Ok(ProjectEditOperation::InsertClip {
                    track_id,
                    index,
                    clip: Box::new(clip),
                })
            }
            ProjectEditOperation::ReplaceClip { clip_id, clip } => {
                if clip.id != clip_id {
                    return Err(invalid("replacement clip identity changed"));
                }
                let (track_id, index) = find_clip_location(&self.document, clip_id)?;
                let track = find_track_mut(&mut self.document, track_id)?;
                let previous = std::mem::replace(&mut track.clips[index], *clip);
                Ok(ProjectEditOperation::ReplaceClip {
                    clip_id,
                    clip: Box::new(previous),
                })
            }
            ProjectEditOperation::MoveClip {
                clip_id,
                to_track_id,
                index,
            } => {
                let (from_track_id, from_index) = find_clip_location(&self.document, clip_id)?;
                let clip = find_track_mut(&mut self.document, from_track_id)?
                    .clips
                    .remove(from_index);
                let target = find_track_mut(&mut self.document, to_track_id)?;
                if index > target.clips.len() {
                    return Err(invalid("clip move index is out of range"));
                }
                target.clips.insert(index, clip);
                Ok(ProjectEditOperation::MoveClip {
                    clip_id,
                    to_track_id: from_track_id,
                    index: from_index,
                })
            }
            ProjectEditOperation::ReplaceTrackClips { track_id, clips } => {
                let track = find_track_mut(&mut self.document, track_id)?;
                let previous = std::mem::replace(&mut track.clips, clips);
                Ok(ProjectEditOperation::ReplaceTrackClips {
                    track_id,
                    clips: previous,
                })
            }
        }
    }

    fn normalize_track_order(&mut self) {
        for (index, track) in self.document.tracks.iter_mut().enumerate() {
            track.order = u32::try_from(index).unwrap_or(u32::MAX);
        }
    }

    fn normalize_document_duration(&mut self) {
        self.document.duration_seconds = derived_document_duration(&self.document);
    }
}

fn validate_patch_scope(scope: &ProjectPatchScope) -> Result<(), DomainError> {
    if let ProjectPatchScope::TimeRange { start, end } = scope
        && (!start.is_finite() || !end.is_finite() || *start < 0.0 || *end <= *start)
    {
        return Err(invalid("project patch time range is invalid"));
    }
    Ok(())
}

fn find_track_mut(
    document: &mut EditingDocument,
    track_id: Uuid,
) -> Result<&mut TimelineTrack, DomainError> {
    document
        .tracks
        .iter_mut()
        .find(|track| track.id == track_id)
        .ok_or_else(|| invalid("track does not exist"))
}

fn find_clip_location(
    document: &EditingDocument,
    clip_id: Uuid,
) -> Result<(Uuid, usize), DomainError> {
    document
        .tracks
        .iter()
        .find_map(|track| {
            track
                .clips
                .iter()
                .position(|clip| clip.id == clip_id)
                .map(|index| (track.id, index))
        })
        .ok_or_else(|| invalid("clip does not exist"))
}

fn reorder_tracks(tracks: &mut Vec<TimelineTrack>, track_ids: &[Uuid]) -> Result<(), DomainError> {
    if track_ids.len() != tracks.len()
        || track_ids.iter().copied().collect::<HashSet<_>>().len() != tracks.len()
    {
        return Err(invalid("track reorder must name every track exactly once"));
    }
    let mut reordered = Vec::with_capacity(tracks.len());
    for id in track_ids {
        let index = tracks
            .iter()
            .position(|track| track.id == *id)
            .ok_or_else(|| invalid("track reorder names an unknown track"))?;
        reordered.push(tracks.remove(index));
    }
    *tracks = reordered;
    Ok(())
}
