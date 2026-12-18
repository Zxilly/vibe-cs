use std::{collections::HashMap, path::Path, sync::Arc};

use chrono::Utc;
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError, JobFailureCode, JobStatus, RecordingJob};
use vibe_cs_storage::Storage;

use crate::recording_progress::recording_progress_channel;

use super::{
    PreparedRecording, PreparedRecordingJob, RecordingBackend, RecordingCancellation, RecordingRun,
    RuntimeRecordingPort,
    clip_validation::{cleanup_unpublished_clip, validate_clip},
    demo_guard::{acquire_recording_demo_guard, register_recording_demo_guard},
    replay::{camera_replay_source, capture_replay_frames},
    segment_plan::{authoritative_tick_rate, build_segment_plan},
    stage_progress::{StagePersistence, persist_recording_stages},
    storage_error, truncate_message,
};

impl RuntimeRecordingPort {
    pub(super) async fn prepare(
        &self,
        job: &RecordingJob,
    ) -> Result<PreparedRecordingJob, DomainError> {
        if job.items.is_empty() {
            return Err(DomainError::InvalidInput(
                "recording job must contain at least one item".to_owned(),
            ));
        }
        if matches!(
            job.status,
            JobStatus::Running
                | JobStatus::Cancelling
                | JobStatus::Completed
                | JobStatus::Cancelled
        ) {
            return Err(DomainError::Conflict(format!(
                "recording job cannot start from {:?}",
                job.status
            )));
        }
        let mut prepared = Vec::with_capacity(job.items.len());
        let mut demo_guards = Vec::with_capacity(job.items.len());
        let mut replays = HashMap::<Uuid, Arc<vibe_cs_application::ReplayPayload>>::new();
        for (item_index, request) in job.items.iter().enumerate() {
            request.validate()?;
            let demo = self
                .storage
                .get_demo(request.demo_id)
                .await
                .map_err(|error| storage_error(&error))?
                .ok_or_else(|| DomainError::NotFound("recording demo".to_owned()))?;
            let analysis = self
                .storage
                .get_analysis(demo.id)
                .await
                .map_err(|error| storage_error(&error))?;
            let tick_rate = authoritative_tick_rate(analysis.as_ref())?;
            let demo_path = std::path::absolute(Path::new(&demo.path)).map_err(|error| {
                DomainError::InvalidInput(format!(
                    "recording demo path could not be made absolute: {error}"
                ))
            })?;
            let demo_guard = acquire_recording_demo_guard(&demo, &demo_path).await?;
            register_recording_demo_guard(&demo_guard);
            let segment = build_segment_plan(
                request,
                &demo,
                analysis.as_ref(),
                demo_path,
                tick_rate,
                Uuid::new_v4(),
            )?;
            let replay_frames = if matches!(
                request.camera_style,
                vibe_cs_domain::HlaeCameraStyle::Pov | vibe_cs_domain::HlaeCameraStyle::Free
            ) {
                Vec::new()
            } else {
                let (_, replay) = camera_replay_source(
                    &self.storage,
                    self.analysis.as_deref().ok_or_else(|| {
                        DomainError::DependencyUnavailable(
                            "camera movement requires producer-bound replay evidence".to_owned(),
                        )
                    })?,
                    &demo,
                    &mut replays,
                )
                .await?;
                capture_replay_frames(&replay.frames, segment.start_tick, segment.end_tick)
            };
            prepared.push(PreparedRecording {
                job_id: job.id,
                item_index,
                request: request.clone(),
                demo,
                segment,
                replay_frames,
            });
            demo_guards.push(demo_guard);
        }
        Ok(PreparedRecordingJob {
            items: prepared,
            _demo_guards: demo_guards,
        })
    }

    pub(super) async fn run_job(run: RecordingRun) {
        let RecordingRun {
            storage,
            backend,
            active,
            config,
            mut job,
            prepared,
            cancellation,
            persistence,
        } = run;
        let result = Self::record_all(
            &storage,
            backend.as_ref(),
            &config,
            &mut job,
            &prepared.items,
            &cancellation,
            &persistence,
        )
        .await;
        let cleanup = backend.finish_job(job.id).await;
        let result = match (result, cleanup) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(primary), Ok(())) => Err(primary),
            (Ok(()), Err(cleanup)) => Err(cleanup),
            (Err(primary), Err(cleanup)) => Err(DomainError::Internal(format!(
                "{primary}; additionally failed to restore recording job resources: {cleanup}"
            ))),
        };
        {
            let _persistence_guard = persistence.lock().await;
            match result {
                Ok(()) if cancellation.is_cancelled() => {
                    job.status = JobStatus::Cancelled;
                    "Cancelled".clone_into(&mut job.message);
                }
                Ok(()) => {
                    job.status = JobStatus::Completed;
                    job.progress = 1.0;
                    job.current_index = job.items.len();
                    "Completed".clone_into(&mut job.message);
                }
                Err(error)
                    if cancellation.is_cancelled()
                        && !matches!(error, DomainError::CleanupFailed(_)) =>
                {
                    tracing::info!(job_id = %job.id, %error, "recording job cancelled");
                    job.status = JobStatus::Cancelled;
                    "Cancelled".clone_into(&mut job.message);
                }
                Err(error) => {
                    tracing::error!(job_id = %job.id, %error, "recording job failed");
                    job.status = JobStatus::Failed;
                    job.error_code = Some(JobFailureCode::from(&error));
                    job.message = truncate_message(&error.to_string());
                }
            }
            job.updated_at = Utc::now();
            if let Err(error) = storage.put_recording_job(job.clone()).await {
                tracing::error!(job_id = %job.id, %error, "unable to persist terminal recording state");
            }
        }
        active.lock().await.remove(&job.id);
    }

    async fn record_all(
        storage: &Storage,
        backend: &dyn RecordingBackend,
        config: &AppConfig,
        job: &mut RecordingJob,
        prepared: &[PreparedRecording],
        cancellation: &RecordingCancellation,
        persistence: &Arc<Mutex<()>>,
    ) -> Result<(), DomainError> {
        let total = u32::try_from(prepared.len()).map_err(|_| {
            DomainError::InvalidInput("recording queue contains too many items".to_owned())
        })?;
        for (index, item) in prepared.iter().enumerate() {
            if cancellation.is_cancelled() {
                return Ok(());
            }
            let progress_index = u32::try_from(index).map_err(|_| {
                DomainError::Internal("recording progress index overflowed".to_owned())
            })?;
            job.current_index = index;
            job.progress = f64::from(progress_index) / f64::from(total);
            job.message = format!("Recording {} of {total}", progress_index + 1);
            job.updated_at = Utc::now();
            storage
                .put_recording_job(job.clone())
                .await
                .map_err(|error| storage_error(&error))?;

            let (progress, receiver) = recording_progress_channel();
            let (progress_finished, finished) = tokio::sync::oneshot::channel();
            let progress_task = tokio::spawn(persist_recording_stages(StagePersistence {
                storage: storage.clone(),
                persistence: Arc::clone(persistence),
                cancellation: cancellation.clone(),
                job: job.clone(),
                progress_index,
                total,
                receiver,
                finished,
            }));
            let recording = backend.record(config, item, cancellation, &progress).await;
            let _ = progress_finished.send(());
            drop(progress);
            let persisted = progress_task.await.map_err(|error| {
                DomainError::Internal(format!(
                    "recording progress persistence task failed: {error}"
                ))
            })?;
            let persisted = match (recording, persisted) {
                (Ok(clip), Ok(persisted)) => {
                    job.progress = persisted.progress;
                    job.message = persisted.message;
                    job.updated_at = persisted.updated_at;
                    clip
                }
                (Ok(clip), Err(error)) => {
                    return Err(cleanup_unpublished_clip(&clip, error).await);
                }
                (Err(error), Ok(persisted)) => {
                    job.progress = persisted.progress;
                    job.message = persisted.message;
                    job.updated_at = persisted.updated_at;
                    return Err(error);
                }
                (Err(primary), Err(progress)) => {
                    return Err(DomainError::Internal(format!(
                        "{primary}; additionally failed to persist recording progress: {progress}"
                    )));
                }
            };
            if let Err(error) = validate_clip(&persisted, item).await {
                return Err(cleanup_unpublished_clip(&persisted, error).await);
            }
            if let Err(error) = storage.put_recorded_clip(persisted.clone()).await {
                return Err(cleanup_unpublished_clip(&persisted, storage_error(&error)).await);
            }
            job.outputs.push(persisted.clone());
            job.progress = f64::from(progress_index + 1) / f64::from(total);
            job.updated_at = Utc::now();
            storage
                .put_recording_job(job.clone())
                .await
                .map_err(|error| storage_error(&error))?;
            backend
                .commit_recorded_clip(job.id, index, &persisted)
                .await?;
            job.current_index = index.checked_add(1).ok_or_else(|| {
                DomainError::Internal("recording item cursor overflowed".to_owned())
            })?;
            job.updated_at = Utc::now();
            storage
                .put_recording_job(job.clone())
                .await
                .map_err(|error| storage_error(&error))?;
        }
        Ok(())
    }
}
