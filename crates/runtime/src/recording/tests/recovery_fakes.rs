use std::{
    path::PathBuf,
    sync::{
        Mutex as TestMutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError, RecordedClip, RecordingJob};
use vibe_cs_storage::Storage;

use crate::recording_progress::{RecordingProgressSink, RecordingStage};

use super::super::{
    OrphanedRecordingRecovery, PreparedRecording, RecordingBackend, RecordingCancellation,
    storage_error,
};

#[derive(Debug, Default)]
pub(super) struct ReportingBackend {
    pub(super) retained_progress: TestMutex<Option<RecordingProgressSink>>,
    pub(super) encoding_reported: bool,
}

#[derive(Debug)]
pub(super) struct UncleanableCancelledClipBackend {
    pub(super) output_path: PathBuf,
}

#[derive(Debug)]
pub(super) struct ObservingRecoveryBackend {
    pub(super) recovered: TestMutex<Vec<Uuid>>,
    pub(super) fail_job: Uuid,
}

#[derive(Debug)]
pub(super) struct PublishedRecoveryBackend {
    pub(super) storage: Storage,
    pub(super) clip: RecordedClip,
    pub(super) commits: AtomicUsize,
}

#[async_trait]
impl RecordingBackend for PublishedRecoveryBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        unreachable!("restart recovery must not start a new recording")
    }

    async fn recover_orphaned_job(
        &self,
        job: &RecordingJob,
    ) -> Result<OrphanedRecordingRecovery, DomainError> {
        Ok(OrphanedRecordingRecovery::PublishedClip {
            item_index: job.current_index,
            clip: Box::new(self.clip.clone()),
        })
    }

    async fn commit_recorded_clip(
        &self,
        job_id: Uuid,
        item_index: usize,
        clip: &RecordedClip,
    ) -> Result<(), DomainError> {
        let stored_clip = self
            .storage
            .get_recorded_clip(clip.id)
            .await
            .map_err(|error| storage_error(&error))?;
        let stored_job = self
            .storage
            .get_recording_job(job_id)
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::Internal("recording job disappeared".to_owned()))?;
        if stored_clip.as_ref() != Some(clip)
            || stored_job.current_index != item_index
            || stored_job.outputs.get(item_index) != Some(clip)
        {
            return Err(DomainError::Internal(
                "recovery retired publication evidence before durable clip and job storage"
                    .to_owned(),
            ));
        }
        self.commits.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait]
impl RecordingBackend for ObservingRecoveryBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        unreachable!("orphan recovery must not start recording")
    }

    async fn recover_orphaned_job(
        &self,
        job: &RecordingJob,
    ) -> Result<OrphanedRecordingRecovery, DomainError> {
        self.recovered
            .lock()
            .expect("recovery observations")
            .push(job.id);
        if job.id == self.fail_job {
            return Err(DomainError::CleanupFailed(
                "injected artifact lease rejection".to_owned(),
            ));
        }
        Ok(OrphanedRecordingRecovery::NoPublishedClip)
    }
}

#[async_trait]
impl RecordingBackend for UncleanableCancelledClipBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        tokio::fs::write(&self.output_path, b"must-not-be-deleted")
            .await
            .expect("external clip fixture");
        cancellation.cancel();
        Ok(RecordedClip {
            id: Uuid::new_v4(),
            path: self.output_path.to_string_lossy().into_owned(),
            title: item.request.title.clone(),
            duration_seconds: 1.0,
            demo_id: Some(item.demo.id),
            player_name: Some(item.request.player_id.clone()),
            category: "highlight".to_owned(),
            tags: Vec::new(),
            metadata: json!({
                "request_id": item.request.id,
                "capture_backend": "managed_hlae_windows_mf"
            }),
            created_at: Utc::now(),
        })
    }
}

#[async_trait]
impl RecordingBackend for ReportingBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        progress.report(RecordingStage::Launching);
        if self.encoding_reported {
            progress.report(RecordingStage::Encoding);
        }
        *self
            .retained_progress
            .lock()
            .expect("retained progress sink") = Some(progress.clone());
        cancellation.cancelled().await;
        Err(DomainError::Conflict("cancelled".to_owned()))
    }
}
