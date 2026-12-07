use std::sync::Arc;

use chrono::Utc;
use tokio::sync::Mutex;
use vibe_cs_domain::{DomainError, RecordingJob};
use vibe_cs_storage::Storage;

use crate::recording_progress::RecordingStage;

use super::{RecordingCancellation, storage_error};

pub(super) struct StagePersistence {
    pub(super) storage: Storage,
    pub(super) persistence: Arc<Mutex<()>>,
    pub(super) cancellation: RecordingCancellation,
    pub(super) job: RecordingJob,
    pub(super) progress_index: u32,
    pub(super) total: u32,
    pub(super) receiver: tokio::sync::mpsc::Receiver<RecordingStage>,
    pub(super) finished: tokio::sync::oneshot::Receiver<()>,
}

pub(super) async fn persist_recording_stages(
    context: StagePersistence,
) -> Result<RecordingJob, DomainError> {
    let StagePersistence {
        storage,
        persistence,
        cancellation,
        mut job,
        progress_index,
        total,
        mut receiver,
        mut finished,
    } = context;
    loop {
        tokio::select! {
            biased;
            stage = receiver.recv() => {
                let Some(stage) = stage else { break };
                if !persist_recording_stage(
                    &storage,
                    &persistence,
                    &cancellation,
                    &mut job,
                    progress_index,
                    total,
                    stage,
                ).await? {
                    break;
                }
            }
            _ = &mut finished => {
                while let Ok(stage) = receiver.try_recv() {
                    if !persist_recording_stage(
                        &storage,
                        &persistence,
                        &cancellation,
                        &mut job,
                        progress_index,
                        total,
                        stage,
                    ).await? {
                        break;
                    }
                }
                break;
            }
        }
    }
    Ok(job)
}

#[allow(clippy::too_many_arguments)]
async fn persist_recording_stage(
    storage: &Storage,
    persistence: &Arc<Mutex<()>>,
    cancellation: &RecordingCancellation,
    job: &mut RecordingJob,
    progress_index: u32,
    total: u32,
    stage: RecordingStage,
) -> Result<bool, DomainError> {
    let _persistence_guard = persistence.lock().await;
    if cancellation.is_cancelled() {
        return Ok(false);
    }
    let item_fraction = f64::from(stage.milestone()) / f64::from(RecordingStage::COUNT);
    let progress = ((f64::from(progress_index) + item_fraction) / f64::from(total)).min(0.99);
    job.progress = job.progress.max(progress.clamp(0.0, 1.0));
    stage.code().clone_into(&mut job.message);
    job.updated_at = Utc::now();
    storage
        .put_recording_job(job.clone())
        .await
        .map_err(|error| storage_error(&error))?;
    Ok(true)
}
