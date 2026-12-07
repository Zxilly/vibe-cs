//! Owns published Take attachment through completion, contention and restart.
//! Recording and Activity reads do not repair the Project Head.

use crate::AppState;
use chrono::Utc;
use serde_json::Value;
use std::collections::HashMap;
use tokio::time::Duration;
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, MediaAsset, MediaMetadataStatus, MediaProxyStatus, ProjectChangeAuthor,
    ProjectEditOperation, ProjectPatch, ProjectPatchScope, TimelineClipMaterial,
};
use vibe_cs_storage::StorageError;

const POLL_INTERVAL: Duration = Duration::from_millis(400);
const MAXIMUM_RETRY_DELAY: Duration = Duration::from_secs(5);
const MISSING_POLL_LIMIT: u32 = 15;

/// Restores ownership after runtime job recovery, including already-published
/// terminal output that had not reached the Project Head when the host stopped.
pub(crate) async fn recover(state: &AppState) -> vibe_cs_storage::Result<()> {
    for job in state.storage.list_recording_jobs().await? {
        if !job.outputs.is_empty() || !job.status.is_terminal() {
            observe_recording(state.clone(), job.id).await;
        }
    }
    Ok(())
}

/// Performs an initial attachment now, then retains one owner until all current
/// published outputs are reconciled and the recording is terminal.
pub(crate) async fn observe_recording(state: AppState, id: Uuid) {
    if !state.recording_materializations.lock().await.insert(id) {
        return;
    }
    let (initial_done, initial_result) = tokio::sync::oneshot::channel();
    // Spawn before awaiting attachment: cancelling an initiating IPC call must
    // not leave a registered job without its materialization owner.
    tokio::spawn(async move {
        let mut owner = MaterializationOwner {
            id,
            missing_polls: 0,
            terminal_announced: false,
            retry_delay: POLL_INTERVAL,
        };
        let complete = owner.poll(&state).await;
        let _ = initial_done.send(());
        if !complete {
            loop {
                tokio::time::sleep(owner.retry_delay).await;
                if owner.poll(&state).await {
                    break;
                }
            }
        }
        state.recording_materializations.lock().await.remove(&id);
    });
    let _ = initial_result.await;
}

struct MaterializationOwner {
    id: Uuid,
    missing_polls: u32,
    terminal_announced: bool,
    retry_delay: Duration,
}

impl MaterializationOwner {
    async fn poll(&mut self, state: &AppState) -> bool {
        let job = match state.storage.get_recording_job(self.id).await {
            Ok(Some(job)) => {
                self.missing_polls = 0;
                job
            }
            Ok(None) => {
                self.missing_polls += 1;
                if self.missing_polls < MISSING_POLL_LIMIT {
                    return false;
                }
                state.release_recording_session(self.id).await;
                return true;
            }
            Err(error) => return self.failed(&error),
        };
        if job.status.is_terminal() && !self.terminal_announced {
            // Capture ownership ends independently of a contended Project edit.
            state.release_recording_session(self.id).await;
            state
                .events
                .publish("recording_job", "finished", Some(self.id));
            self.terminal_announced = true;
        }
        match reconcile_project_recording(state, self.id).await {
            Ok(()) => {
                self.retry_delay = POLL_INTERVAL;
                job.status.is_terminal()
            }
            Err(error) => self.failed(&error) && job.status.is_terminal(),
        }
    }

    fn failed(&mut self, error: &StorageError) -> bool {
        let retry =
            error.is_transient() || matches!(error, StorageError::Domain(DomainError::Conflict(_)));
        if retry {
            self.retry_delay = (self.retry_delay * 2).min(MAXIMUM_RETRY_DELAY);
            tracing::warn!(%error, job_id = %self.id, "Take attachment remains owned and will retry");
        } else {
            tracing::error!(%error, job_id = %self.id, "unable to materialize published Take");
        }
        !retry
    }
}

async fn reconcile_project_recording(
    state: &AppState,
    job_id: Uuid,
) -> vibe_cs_storage::Result<()> {
    let Some(project_id) = state.storage.get_project_recording_run(job_id).await? else {
        return Ok(());
    };
    let job = state
        .storage
        .get_recording_job(job_id)
        .await?
        .ok_or_else(|| DomainError::NotFound("recording job".to_owned()))?;
    let project = state
        .storage
        .get_project(project_id)
        .await?
        .ok_or_else(|| DomainError::NotFound("project".to_owned()))?;
    // Read receipts after the Head: any concurrent attachment after this read
    // is rejected by the revision check and retried by the owning task.
    let reconciled_clips = state
        .storage
        .reconciled_recording_clip_ids(project_id, job_id)
        .await?;
    let mut replacements = HashMap::new();
    for output in &job.outputs {
        let Some(clip_id) = output
            .metadata
            .get("request_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
        else {
            continue;
        };
        if reconciled_clips.contains(&clip_id) {
            continue;
        }
        let Some(clip) = project
            .document
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .find(|clip| clip.id == clip_id)
        else {
            continue;
        };
        if matches!(clip.material, TimelineClipMaterial::Take { take_id, .. } if take_id == output.id)
        {
            continue;
        }
        let Some(request) = job.items.iter().find(|item| item.id == Some(clip_id)) else {
            continue;
        };
        let Some(intent) = &clip.capture_intent else {
            continue;
        };
        // The recorder executed the job's immutable request, not the current
        // Capture Intent. An intervening capture edit cannot bless old footage.
        if request.spec_fingerprint()? != intent.fingerprint()? {
            continue;
        }
        let metadata = tokio::fs::metadata(&output.path).await.map_err(|error| {
            DomainError::InvalidInput(format!(
                "recorded media {} is unavailable: {error}",
                output.path
            ))
        })?;
        let asset_id = output.id;
        state
            .storage
            .put_asset(MediaAsset {
                id: asset_id,
                project_id: Some(project.id),
                path: output.path.clone(),
                name: output.title.clone(),
                kind: "video".to_owned(),
                duration_seconds: Some(output.duration_seconds),
                width: None,
                height: None,
                file_size: metadata.len(),
                has_audio: true,
                proxy_path: None,
                proxy_status: MediaProxyStatus::NotRequested,
                waveform: None,
                metadata_status: MediaMetadataStatus::Ready,
                markers: Vec::new(),
                created_at: output.created_at,
            })
            .await?;
        let recorded = clip.with_recorded_take(output.id, asset_id, output.duration_seconds)?;
        replacements.insert(clip_id, recorded);
    }
    if replacements.is_empty() {
        return Ok(());
    }
    let replacement_count = replacements.len();
    let operations = project
        .document
        .tracks
        .iter()
        .flat_map(|track| &track.clips)
        .filter_map(|clip| {
            replacements.get(&clip.id).cloned().map(|replacement| {
                ProjectEditOperation::ReplaceClip {
                    clip_id: clip.id,
                    clip: Box::new(replacement),
                }
            })
        })
        .collect();
    state
        .storage
        .apply_project_patch(
            ProjectPatch {
                project_id,
                base_revision: project.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::System {
                    operation_id: job_id,
                },
                reverts_change_group_id: None,
                summary: format!("Attach {replacement_count} recorded Take(s)"),
                operations,
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await?;
    state.events.publish("project", "edited", Some(project_id));
    Ok(())
}

#[cfg(test)]
mod recorded_take_operation_tests;
