//! Owns published Take attachment through completion, contention and restart.
//! Recording and Activity reads do not repair the Project Head.

use crate::{
    AppState,
    project_delivery::{ProjectDelivery, ProjectRenderOptions},
};
use chrono::Utc;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use tokio::time::Duration;
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, JobStatus, MediaAsset, MediaMetadataStatus, MediaProxyStatus,
    PendingExportChainStatus, ProjectChangeAuthor, ProjectEditOperation, ProjectPatch,
    ProjectPatchScope, RecordingJob, TimelineClipMaterial,
};
use vibe_cs_storage::StorageError;

const POLL_INTERVAL: Duration = Duration::from_millis(400);
const MAXIMUM_RETRY_DELAY: Duration = Duration::from_secs(5);
const MISSING_POLL_LIMIT: u32 = 15;

/// Restores ownership after runtime job recovery, including already-published
/// terminal output that had not reached the Project Head and any persisted
/// record → export chains waiting to trigger when the host stopped.
pub(crate) async fn recover(state: &AppState) -> vibe_cs_storage::Result<()> {
    let mut job_ids = HashSet::new();
    for job in state.storage.list_recording_jobs().await? {
        if !job.outputs.is_empty() || !job.status.is_terminal() {
            job_ids.insert(job.id);
        }
    }
    for chain in state.storage.list_active_pending_export_chains().await? {
        job_ids.insert(chain.recording_job_id);
    }
    for job_id in job_ids {
        observe_recording(state.clone(), job_id).await;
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
                if !job.status.is_terminal() {
                    return false;
                }
                match settle_pending_export_chain(state, &job).await {
                    Ok(()) => true,
                    Err(error) => self.failed(&error),
                }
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
    let recording_defaults = state
        .storage
        .get_config()
        .await?
        .unwrap_or_default()
        .recording;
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
        // The recorder executed the job's immutable request under the global
        // recording spec active at capture time. An intervening capture or
        // global-spec edit cannot bless stale footage.
        let produced_fingerprint = match output
            .metadata
            .get("spec_fingerprint")
            .and_then(Value::as_str)
        {
            Some(fingerprint) => fingerprint.to_owned(),
            None => request.spec_fingerprint(&recording_defaults)?,
        };
        if produced_fingerprint != intent.fingerprint(&recording_defaults)? {
            continue;
        }
        let metadata = tokio::fs::metadata(&output.path).await.map_err(|error| {
            DomainError::InvalidInput(format!(
                "recorded media {} is unavailable: {error}",
                output.path
            ))
        })?;
        let asset_id = resolve_or_create_project_take_asset(
            &state.storage,
            project.id,
            output,
            metadata.len(),
        )
        .await?;
        let recorded = clip.with_recorded_take(
            output.id,
            asset_id,
            output.duration_seconds,
            &recording_defaults,
        )?;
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

/// Ensures `project_id` has its own `MediaAsset` row pointing to `output` without
/// overwriting another project's asset row (which would break cross-project
/// cached take reuse or cascade-delete the asset when the other project is
/// removed) and without wiping existing proxy/waveform/marker metadata on
/// same-project reuse.
async fn resolve_or_create_project_take_asset(
    storage: &vibe_cs_storage::Storage,
    project_id: Uuid,
    output: &vibe_cs_domain::RecordedClip,
    file_size: u64,
) -> vibe_cs_storage::Result<Uuid> {
    let preferred = storage.get_asset(output.id).await?;
    let asset_id = match preferred {
        Some(existing) if existing.project_id == Some(project_id) => {
            if existing.path != output.path || existing.file_size != file_size {
                let mut updated = existing;
                updated.path.clone_from(&output.path);
                updated.duration_seconds = Some(output.duration_seconds);
                updated.file_size = file_size;
                updated.metadata_status = MediaMetadataStatus::Ready;
                storage.put_asset(updated).await?;
            }
            return Ok(output.id);
        }
        None => output.id,
        Some(_) => {
            if let Some(local) = storage
                .list_assets(Some(project_id))
                .await?
                .into_iter()
                .find(|asset| asset.path == output.path)
            {
                return Ok(local.id);
            }
            Uuid::new_v4()
        }
    };
    storage
        .put_asset(MediaAsset {
            id: asset_id,
            project_id: Some(project_id),
            path: output.path.clone(),
            name: output.title.clone(),
            kind: "video".to_owned(),
            duration_seconds: Some(output.duration_seconds),
            width: None,
            height: None,
            file_size,
            has_audio: true,
            proxy_path: None,
            proxy_status: MediaProxyStatus::NotRequested,
            waveform: None,
            metadata_status: MediaMetadataStatus::Ready,
            markers: Vec::new(),
            created_at: output.created_at,
        })
        .await?;
    Ok(asset_id)
}

async fn settle_pending_export_chain(
    state: &AppState,
    job: &RecordingJob,
) -> vibe_cs_storage::Result<()> {
    let Some(mut chain) = state.storage.get_pending_export_chain(job.id).await? else {
        return Ok(());
    };
    if chain.status.is_terminal() {
        return Ok(());
    }
    match job.status {
        JobStatus::Cancelled => {
            chain.status = PendingExportChainStatus::Cancelled;
            chain.error =
                Some("Recording was cancelled before chained export could start".to_owned());
            chain.updated_at = Utc::now();
            state.storage.put_pending_export_chain(chain).await?;
            state
                .events
                .publish("export_chain", "cancelled", Some(job.id));
            return Ok(());
        }
        JobStatus::Failed => {
            chain.status = PendingExportChainStatus::Failed;
            chain.error = Some(format!(
                "Recording failed before chained export could start: {}",
                job.message
            ));
            chain.updated_at = Utc::now();
            state.storage.put_pending_export_chain(chain).await?;
            state.events.publish("export_chain", "failed", Some(job.id));
            return Ok(());
        }
        JobStatus::Completed => {}
        JobStatus::Queued | JobStatus::Preparing | JobStatus::Running | JobStatus::Cancelling => {
            return Ok(());
        }
    }

    let Some(project) = state.storage.get_project(chain.project_id).await? else {
        chain.status = PendingExportChainStatus::Failed;
        chain.error = Some("Target Project no longer exists".to_owned());
        chain.updated_at = Utc::now();
        state.storage.put_pending_export_chain(chain).await?;
        state.events.publish("export_chain", "failed", Some(job.id));
        return Ok(());
    };

    if state
        .storage
        .get_project_edit_lease(chain.project_id)
        .await?
        .is_some()
    {
        return Err(StorageError::Domain(DomainError::Conflict(
            "Project has an active Agent edit lease while settling chained export".to_owned(),
        )));
    }

    let allowed_recording_ids = recording_lineage_ids(state, job).await?;
    let groups = state
        .storage
        .list_project_change_groups(chain.project_id, 200)
        .await?;
    if !only_recording_lineage_attached_since(
        chain.base_revision,
        project.revision,
        &groups,
        &allowed_recording_ids,
    ) {
        chain.status = PendingExportChainStatus::Failed;
        chain.error = Some(
            "Project was modified by another edit during recording; automatic export was aborted"
                .to_owned(),
        );
        chain.updated_at = Utc::now();
        state.storage.put_pending_export_chain(chain).await?;
        state.events.publish("export_chain", "failed", Some(job.id));
        return Ok(());
    }

    let delivery = match ProjectDelivery::resolve(&state.storage, project).await {
        Ok(delivery) => delivery.for_range(chain.range_start_seconds, chain.range_end_seconds),
        Err(error) => {
            chain.status = PendingExportChainStatus::Failed;
            chain.error = Some(error.to_string());
            chain.updated_at = Utc::now();
            state.storage.put_pending_export_chain(chain).await?;
            state.events.publish("export_chain", "failed", Some(job.id));
            return Ok(());
        }
    };
    let input = match delivery.into_render("project_delivery_gate_failed") {
        Ok(input) => input,
        Err(error) => {
            chain.status = PendingExportChainStatus::Failed;
            chain.error = Some(error.to_string());
            chain.updated_at = Utc::now();
            state.storage.put_pending_export_chain(chain).await?;
            state.events.publish("export_chain", "failed", Some(job.id));
            return Ok(());
        }
    };

    match state
        .exports
        .start(
            "project",
            input,
            ProjectRenderOptions {
                encoder: chain.encoder.clone(),
                quality: chain.quality,
                range_start_seconds: chain.range_start_seconds,
                range_end_seconds: chain.range_end_seconds,
            },
        )
        .await
    {
        Ok(export_job) => {
            chain.status = PendingExportChainStatus::ExportStarted;
            chain.export_job_id = Some(export_job.id);
            chain.error = None;
            chain.updated_at = Utc::now();
            state.storage.put_pending_export_chain(chain).await?;
            state
                .events
                .publish("export_job", "created", Some(export_job.id));
            state
                .events
                .publish("export_chain", "started", Some(job.id));
        }
        Err(error) => {
            chain.status = PendingExportChainStatus::Failed;
            chain.error = Some(error.to_string());
            chain.updated_at = Utc::now();
            state.storage.put_pending_export_chain(chain).await?;
            state.events.publish("export_chain", "failed", Some(job.id));
        }
    }
    Ok(())
}

async fn recording_lineage_ids(
    state: &AppState,
    job: &RecordingJob,
) -> vibe_cs_storage::Result<HashSet<Uuid>> {
    let mut ids = HashSet::new();
    ids.insert(job.id);
    let mut current = job.retry_of;
    while let Some(parent_id) = current {
        if !ids.insert(parent_id) {
            break;
        }
        current = state
            .storage
            .get_recording_job(parent_id)
            .await?
            .and_then(|parent| parent.retry_of);
    }
    Ok(ids)
}

fn only_recording_lineage_attached_since(
    base_revision: u64,
    head_revision: u64,
    groups: &[vibe_cs_domain::ProjectChangeGroup],
    allowed_recording_ids: &HashSet<Uuid>,
) -> bool {
    if head_revision < base_revision {
        return false;
    }
    let mut since = groups
        .iter()
        .filter(|group| group.to_revision > base_revision && group.to_revision <= head_revision)
        .collect::<Vec<_>>();
    since.sort_by_key(|group| group.to_revision);
    let mut revision = base_revision;
    for group in since {
        if group.from_revision != revision {
            return false;
        }
        let ProjectChangeAuthor::System { operation_id } = group.author else {
            return false;
        };
        if !allowed_recording_ids.contains(&operation_id) {
            return false;
        }
        revision = group.to_revision;
    }
    revision == head_revision
}

#[cfg(test)]
mod recorded_take_operation_tests;
