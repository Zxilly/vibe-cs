use chrono::Utc;
use vibe_cs_domain::JobStatus;

use super::{RuntimeRecordingPort, truncate_message};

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
            if matches!(
                orphaned_status,
                JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled
            ) {
                continue;
            }
            let (status, message) = match self.backend.recover_orphaned_job(&job).await {
                Err(error) => (
                    JobStatus::Failed,
                    truncate_message(&format!(
                        "Recording artifact recovery failed after service restart: {error}"
                    )),
                ),
                Ok(()) if job.outputs.len() == job.items.len() && !job.items.is_empty() => {
                    job.current_index = job.items.len();
                    job.progress = 1.0;
                    (
                        JobStatus::Completed,
                        "Completed durable recording publication recovery after service restart"
                            .to_owned(),
                    )
                }
                Ok(()) => match orphaned_status {
                    JobStatus::Queued | JobStatus::Preparing | JobStatus::Running => (
                        JobStatus::Failed,
                        "Recording was interrupted by service restart".to_owned(),
                    ),
                    JobStatus::Cancelling => (
                        JobStatus::Cancelled,
                        "Recording cancellation completed after service restart".to_owned(),
                    ),
                    JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled => {
                        unreachable!("terminal jobs were filtered above")
                    }
                },
            };
            job.status = status;
            job.message = message;
            job.updated_at = Utc::now();
            if let Err(error) = self.storage.put_recording_job(job.clone()).await {
                tracing::error!(job_id = %job.id, %error, "unable to persist orphaned recording terminal state");
            }
        }
    }
}
