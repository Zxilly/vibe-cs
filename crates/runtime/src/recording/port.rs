use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_application::RecordingPort;
use vibe_cs_domain::{DomainError, JobFailureCode, JobStatus, RecordingJob, RecordingRequest};
use vibe_cs_storage::Storage;

use super::{
    ActiveRecording, ActiveRecordings, PreparedRecordingItem, RecordingBackend,
    RecordingCancellation, RecordingRun, RuntimeRecordingPort, storage_error, truncate_message,
};

struct RecordingStartupGuard {
    active: ActiveRecordings,
    backend: Arc<dyn RecordingBackend>,
    storage: Storage,
    persistence: Arc<Mutex<()>>,
    cancellation: RecordingCancellation,
    job_id: Uuid,
    armed: bool,
}

impl RecordingStartupGuard {
    fn new(
        active: ActiveRecordings,
        backend: Arc<dyn RecordingBackend>,
        storage: Storage,
        persistence: Arc<Mutex<()>>,
        cancellation: RecordingCancellation,
        job_id: Uuid,
    ) -> Self {
        Self {
            active,
            backend,
            storage,
            persistence,
            cancellation,
            job_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RecordingStartupGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let active = Arc::clone(&self.active);
        let backend = Arc::clone(&self.backend);
        let storage = self.storage.clone();
        let persistence = Arc::clone(&self.persistence);
        let cancellation = self.cancellation.clone();
        let job_id = self.job_id;
        tokio::spawn(async move {
            let cleanup = backend.finish_job(job_id).await;
            if let Err(error) = &cleanup {
                tracing::error!(%job_id, %error, "unable to clean an aborted recording startup context");
            }
            let _persistence_guard = persistence.lock().await;
            match storage.get_recording_job(job_id).await {
                Ok(Some(mut job)) if !job.status.is_terminal() => {
                    match cleanup {
                        Ok(()) if cancellation.is_cancelled() => {
                            job.status = JobStatus::Cancelled;
                            "Cancelled".clone_into(&mut job.message);
                        }
                        Ok(()) => {
                            job.status = JobStatus::Failed;
                            job.error_code = Some(JobFailureCode::Interrupted);
                            "recording startup was interrupted".clone_into(&mut job.message);
                        }
                        Err(cleanup) => {
                            // The interruption is still the reason the job ended;
                            // the failed cleanup is an additional fact in the
                            // message, not a different recovery.
                            job.status = JobStatus::Failed;
                            job.error_code = Some(JobFailureCode::Interrupted);
                            job.message = truncate_message(&format!(
                                "recording startup was interrupted; additionally failed to restore recording job resources: {cleanup}"
                            ));
                        }
                    }
                    job.updated_at = Utc::now();
                    if let Err(error) = storage.put_recording_job(job).await {
                        tracing::error!(%job_id, %error, "unable to persist an aborted recording startup terminal state");
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::error!(%job_id, %error, "unable to read an aborted recording startup");
                }
            }
            active.lock().await.remove(&job_id);
        });
    }
}

#[async_trait]
impl RecordingPort for RuntimeRecordingPort {
    async fn preflight(&self, items: &[RecordingRequest]) -> Result<(), DomainError> {
        let now = Utc::now();
        let transient_job = RecordingJob {
            id: Uuid::new_v4(),
            retry_of: None,
            status: JobStatus::Queued,
            items: items.to_vec(),
            current_index: 0,
            progress: 0.0,
            message: "Preflight".to_owned(),
            outputs: Vec::new(),
            error_code: None,
            created_at: now,
            updated_at: now,
        };
        let config = self
            .storage
            .get_config()
            .await
            .map_err(|error| storage_error(&error))?
            .unwrap_or_default();
        let prepared = self.prepare(&transient_job, &config).await?;
        let backend_items = prepared.backend_items();
        if backend_items.is_empty() {
            return Ok(());
        }
        self.backend.preflight(&config, &backend_items).await
    }

    async fn execute(&self, mut job: RecordingJob) -> Result<RecordingJob, DomainError> {
        if !self.active.lock().await.is_empty() {
            return Err(DomainError::Conflict(
                "another recording job is already active".to_owned(),
            ));
        }
        let config = self
            .storage
            .get_config()
            .await
            .map_err(|error| storage_error(&error))?
            .unwrap_or_default();
        let mut prepared = self.prepare(&job, &config).await?;
        for item in &mut prepared.items {
            let PreparedRecordingItem::Record(item) = item else {
                continue;
            };
            let voice_participants = item
                .segment
                .metadata
                .get("voice_participants")
                .cloned()
                .unwrap_or_else(|| json!([]));
            item.segment.metadata["capture"] = json!({
                "backend": "managed_hlae_windows_mf",
                "show_radar": config.recording.show_radar,
                "camera_fov": config.recording.camera_fov,
                "viewmodel_fov": config.recording.viewmodel_fov,
                "flash_alpha": config.recording.flash_alpha,
                "show_hud": config.recording.show_hud,
                "voice": config.recording.voice.as_str(),
                "voice_participants": voice_participants,
            });
        }
        let backend_items = prepared.backend_items();
        let has_backend_work = !backend_items.is_empty();
        let cancellation = RecordingCancellation::default();
        let persistence = Arc::new(Mutex::new(()));
        {
            let mut active = self.active.lock().await;
            if !active.is_empty() {
                return Err(DomainError::Conflict(
                    "another recording job is already active".to_owned(),
                ));
            }
            active.insert(
                job.id,
                ActiveRecording {
                    cancellation: cancellation.clone(),
                    persistence: Arc::clone(&persistence),
                },
            );
        }
        let mut startup = RecordingStartupGuard::new(
            Arc::clone(&self.active),
            Arc::clone(&self.backend),
            self.storage.clone(),
            Arc::clone(&persistence),
            cancellation.clone(),
            job.id,
        );
        if job.retry_of.is_some()
            && let Err(error) = self.storage.put_recording_job(job.clone()).await
        {
            self.active.lock().await.remove(&job.id);
            startup.disarm();
            return Err(storage_error(&error));
        }
        if has_backend_work
            && let Err(error) = self.backend.begin_job(&config, &backend_items).await
        {
            let cleanup = self.backend.finish_job(job.id).await;
            if job.retry_of.is_some() {
                job.status = JobStatus::Failed;
                job.error_code = Some(JobFailureCode::from(&error));
                job.message = truncate_message(&match &cleanup {
                    Ok(()) => error.to_string(),
                    Err(cleanup) => format!(
                        "{error}; additionally failed to restore recording job resources: {cleanup}"
                    ),
                });
                job.updated_at = Utc::now();
                self.storage
                    .put_recording_job(job.clone())
                    .await
                    .map_err(|error| storage_error(&error))?;
                self.active.lock().await.remove(&job.id);
                startup.disarm();
                return Ok(job);
            }
            self.active.lock().await.remove(&job.id);
            startup.disarm();
            return match cleanup {
                Ok(()) => Err(error),
                Err(cleanup) => Err(DomainError::CleanupFailed(format!(
                    "{error}; additionally failed to restore recording job resources: {cleanup}"
                ))),
            };
        }
        if cancellation.is_cancelled() {
            let cleanup = if has_backend_work {
                self.backend.finish_job(job.id).await
            } else {
                Ok(())
            };
            if job.retry_of.is_some() {
                let terminal = {
                    let _persistence_guard = persistence.lock().await;
                    let mut terminal = self
                        .storage
                        .get_recording_job(job.id)
                        .await
                        .map_err(|error| storage_error(&error))?
                        .ok_or_else(|| {
                            DomainError::Internal(
                                "accepted recording retry disappeared during startup".to_owned(),
                            )
                        })?;
                    match cleanup {
                        Ok(()) => {
                            terminal.status = JobStatus::Cancelled;
                            "Cancelled".clone_into(&mut terminal.message);
                        }
                        Err(cleanup) => {
                            // Cancelled, but not cleanly: something of this job
                            // is still on disk. `Cancelled` would be retryable
                            // and would say the job simply stopped, so this is
                            // the one place a failed cleanup decides the code.
                            terminal.status = JobStatus::Failed;
                            terminal.error_code = Some(JobFailureCode::Unknown);
                            terminal.message = truncate_message(&format!(
                                "recording was cancelled while preparing; additionally failed to restore recording job resources: {cleanup}"
                            ));
                        }
                    }
                    terminal.updated_at = Utc::now();
                    self.storage
                        .put_recording_job(terminal.clone())
                        .await
                        .map_err(|error| storage_error(&error))?;
                    Ok(terminal)
                };
                self.active.lock().await.remove(&job.id);
                startup.disarm();
                return terminal;
            }
            self.active.lock().await.remove(&job.id);
            startup.disarm();
            return match cleanup {
                Ok(()) => Err(DomainError::Conflict(
                    "recording was cancelled while preparing".to_owned(),
                )),
                Err(cleanup) => Err(DomainError::CleanupFailed(format!(
                    "recording was cancelled while preparing; additionally failed to restore recording job resources: {cleanup}"
                ))),
            };
        }
        job.status = JobStatus::Running;
        "Running".clone_into(&mut job.message);
        job.updated_at = Utc::now();
        if let Err(error) = self.storage.put_recording_job(job.clone()).await {
            let cleanup = if has_backend_work {
                self.backend.finish_job(job.id).await
            } else {
                Ok(())
            };
            let primary = storage_error(&error);
            if job.retry_of.is_some() {
                job.status = JobStatus::Failed;
                job.error_code = Some(JobFailureCode::from(&primary));
                job.message = truncate_message(&match &cleanup {
                    Ok(()) => primary.to_string(),
                    Err(cleanup) => format!(
                        "{primary}; additionally failed to restore recording job resources: {cleanup}"
                    ),
                });
                job.updated_at = Utc::now();
                self.storage
                    .put_recording_job(job.clone())
                    .await
                    .map_err(|error| storage_error(&error))?;
                self.active.lock().await.remove(&job.id);
                startup.disarm();
                return Ok(job);
            }
            self.active.lock().await.remove(&job.id);
            startup.disarm();
            return match cleanup {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(DomainError::CleanupFailed(format!(
                    "{primary}; additionally failed to restore recording job resources: {cleanup}"
                ))),
            };
        }

        let storage = self.storage.clone();
        let backend = Arc::clone(&self.backend);
        let active = Arc::clone(&self.active);
        let background_job = job.clone();
        tokio::spawn(async move {
            Self::run_job(RecordingRun {
                storage,
                backend,
                active,
                config,
                job: background_job,
                prepared,
                cancellation,
                persistence,
            })
            .await;
        });
        startup.disarm();
        Ok(job)
    }

    async fn cancel(&self, mut job: RecordingJob) -> Result<RecordingJob, DomainError> {
        if job.status.is_terminal() {
            return Err(DomainError::Conflict(
                "recording job is already terminal".to_owned(),
            ));
        }
        let Some(active) = self.active.lock().await.get(&job.id).cloned() else {
            return Err(DomainError::Conflict(
                "recording job is not active in this runtime".to_owned(),
            ));
        };
        active.cancellation.cancel();
        let _persistence_guard = active.persistence.lock().await;
        let Some(current) = self
            .storage
            .get_recording_job(job.id)
            .await
            .map_err(|error| storage_error(&error))?
        else {
            return Err(DomainError::NotFound("recording job".to_owned()));
        };
        if current.status.is_terminal() {
            return Ok(current);
        }
        job = current;
        job.status = JobStatus::Cancelling;
        "Cancelling".clone_into(&mut job.message);
        job.updated_at = Utc::now();
        self.storage
            .put_recording_job(job.clone())
            .await
            .map_err(|error| storage_error(&error))?;
        Ok(job)
    }
}
