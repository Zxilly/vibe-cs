use chrono::Utc;
use vibe_cs_domain::{DomainError, JobStatus, RecordedClip, RecordingJob};

use super::{
    OrphanedRecordingRecovery, RuntimeRecordingPort, clip_validation::validate_recovered_clip,
    storage_error, truncate_message,
};

impl RuntimeRecordingPort {
    /// Reconciles active records that cannot survive a process restart.
    pub async fn recover_orphaned_jobs(&self) {
        let jobs = match self.storage.list_recording_jobs().await {
            Ok(jobs) => jobs,
            Err(error) => {
                tracing::error!(%error, "unable to inspect orphaned recording jobs");
                return;
            }
        };
        for mut job in jobs {
            let orphaned_status = job.status;
            if matches!(orphaned_status, JobStatus::Completed | JobStatus::Cancelled) {
                continue;
            }
            let recovery = self.backend.recover_orphaned_job(&job).await;
            let (status, message) = match recovery {
                Err(error) => (
                    JobStatus::Failed,
                    truncate_message(&format!(
                        "Recording artifact recovery failed after service restart: {error}"
                    )),
                ),
                Ok(OrphanedRecordingRecovery::NoPublishedClip)
                    if orphaned_status == JobStatus::Failed =>
                {
                    continue;
                }
                Ok(OrphanedRecordingRecovery::NoPublishedClip)
                    if job.outputs.len() == job.items.len() && !job.items.is_empty() =>
                {
                    job.current_index = job.items.len();
                    job.progress = 1.0;
                    (
                        JobStatus::Completed,
                        "Completed durable recording publication recovery after service restart"
                            .to_owned(),
                    )
                }
                Ok(OrphanedRecordingRecovery::NoPublishedClip) => match orphaned_status {
                    JobStatus::Queued | JobStatus::Preparing | JobStatus::Running => (
                        JobStatus::Failed,
                        "Recording was interrupted by service restart".to_owned(),
                    ),
                    JobStatus::Cancelling => (
                        JobStatus::Cancelled,
                        "Recording cancellation completed after service restart".to_owned(),
                    ),
                    JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled => {
                        unreachable!("completed, failed, and cancelled jobs were handled above")
                    }
                },
                Ok(OrphanedRecordingRecovery::PublishedClip { item_index, clip }) => {
                    match self
                        .restore_published_clip(&mut job, item_index, *clip)
                        .await
                    {
                        Ok(()) if orphaned_status == JobStatus::Cancelling => (
                            JobStatus::Cancelled,
                            "Recovered a verified clip while completing cancellation after service restart"
                                .to_owned(),
                        ),
                        Ok(()) if orphaned_status == JobStatus::Failed => (
                            JobStatus::Failed,
                            "Recovered a verified published clip from the failed recording"
                                .to_owned(),
                        ),
                        Ok(()) if job.outputs.len() == job.items.len() => (
                            JobStatus::Completed,
                            "Recovered the verified published clip after service restart".to_owned(),
                        ),
                        Ok(()) => (
                            JobStatus::Failed,
                            "Recovered a verified published clip; remaining recordings were interrupted by service restart"
                                .to_owned(),
                        ),
                        Err(error) => (
                            JobStatus::Failed,
                            truncate_message(&format!(
                                "Published clip recovery failed after service restart: {error}"
                            )),
                        ),
                    }
                }
            };
            job.status = status;
            job.message = message;
            job.updated_at = Utc::now();
            if let Err(error) = self.storage.put_recording_job(job.clone()).await {
                tracing::error!(job_id = %job.id, %error, "unable to persist orphaned recording terminal state");
            }
        }
    }

    async fn restore_published_clip(
        &self,
        job: &mut RecordingJob,
        item_index: usize,
        clip: RecordedClip,
    ) -> Result<(), DomainError> {
        if job.current_index != item_index {
            return Err(DomainError::Conflict(
                "published clip lease does not match the persisted recording cursor".to_owned(),
            ));
        }
        let request = job.items.get(item_index).ok_or_else(|| {
            DomainError::Conflict(
                "published clip lease references an unavailable recording item".to_owned(),
            )
        })?;
        validate_recovered_clip(&clip, request).await?;
        if job.outputs.len() < item_index || job.outputs.len() > item_index.saturating_add(1) {
            return Err(DomainError::Conflict(
                "published clip cannot be inserted into a non-contiguous recording output list"
                    .to_owned(),
            ));
        }
        if job.outputs[..item_index]
            .iter()
            .any(|existing| existing.id == clip.id || existing.path == clip.path)
        {
            return Err(DomainError::Conflict(
                "published clip duplicates an earlier recording output".to_owned(),
            ));
        }
        if let Some(existing) = job.outputs.get(item_index)
            && existing != &clip
        {
            return Err(DomainError::Conflict(
                "persisted recording output conflicts with the exact published clip lease"
                    .to_owned(),
            ));
        }
        match self
            .storage
            .get_recorded_clip(clip.id)
            .await
            .map_err(|error| storage_error(&error))?
        {
            Some(existing) if existing != clip => {
                return Err(DomainError::Conflict(
                    "recorded clip ID already belongs to different persisted content".to_owned(),
                ));
            }
            Some(_) => {}
            None => {
                self.storage
                    .put_recorded_clip(clip.clone())
                    .await
                    .map_err(|error| storage_error(&error))?;
            }
        }
        if job.outputs.len() == item_index {
            job.outputs.push(clip.clone());
        }
        let completed = u32::try_from(job.outputs.len()).map_err(|_| {
            DomainError::Internal("recovered recording output count overflowed".to_owned())
        })?;
        let total = u32::try_from(job.items.len()).map_err(|_| {
            DomainError::Internal("recording item count overflowed during recovery".to_owned())
        })?;
        job.progress = (f64::from(completed) / f64::from(total)).min(1.0);
        job.updated_at = Utc::now();
        self.storage
            .put_recording_job(job.clone())
            .await
            .map_err(|error| storage_error(&error))?;
        self.backend
            .commit_recorded_clip(job.id, item_index, &clip)
            .await?;
        job.current_index = item_index.saturating_add(1);
        Ok(())
    }
}
