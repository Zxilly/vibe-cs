use std::{
    path::PathBuf,
    sync::{
        Mutex as TestMutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DomainError, RecordedClip};

use crate::recording_progress::RecordingProgressSink;

use super::super::{PreparedRecording, RecordingBackend, RecordingCancellation};

#[derive(Debug)]
pub(super) struct FailingLifecycleBackend {
    pub(super) begins: AtomicUsize,
    pub(super) finishes: AtomicUsize,
}

#[derive(Debug)]
pub(super) struct BeginFailingBackend {
    pub(super) begins: AtomicUsize,
    pub(super) finishes: AtomicUsize,
}

#[derive(Debug)]
pub(super) struct BlockingStartupBackend {
    pub(super) begins: AtomicUsize,
    pub(super) finishes: AtomicUsize,
    pub(super) entered: tokio::sync::Notify,
    pub(super) release: tokio::sync::Notify,
}

#[derive(Debug)]
pub(super) struct BlockingBeginFailureBackend {
    pub(super) begins: AtomicUsize,
    pub(super) finishes: AtomicUsize,
    pub(super) finish_entered: tokio::sync::Notify,
    pub(super) finish_release: tokio::sync::Notify,
}

#[derive(Debug)]
pub(super) struct FailRunningPersistenceBackend {
    pub(super) database_path: PathBuf,
    pub(super) begins: AtomicUsize,
    pub(super) finishes: AtomicUsize,
}

#[derive(Debug)]
pub(super) struct BlockingRunningPersistenceBackend {
    pub(super) database_path: PathBuf,
    pub(super) begins: AtomicUsize,
    pub(super) finishes: AtomicUsize,
    pub(super) lock_entered: tokio::sync::Notify,
    pub(super) database_lock: TestMutex<Option<rusqlite::Connection>>,
}

#[async_trait]
impl RecordingBackend for BlockingStartupBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        if self.begins.fetch_add(1, Ordering::SeqCst) == 0 {
            self.entered.notify_one();
            self.release.notified().await;
        }
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "injected recording failure".to_owned(),
        ))
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), DomainError> {
        self.finishes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait]
impl RecordingBackend for BlockingBeginFailureBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        self.begins.fetch_add(1, Ordering::SeqCst);
        Err(DomainError::DependencyUnavailable(
            "injected begin failure".to_owned(),
        ))
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        unreachable!("recording cannot start after begin_job fails")
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), DomainError> {
        if self.finishes.fetch_add(1, Ordering::SeqCst) == 0 {
            self.finish_entered.notify_one();
            self.finish_release.notified().await;
        }
        Ok(())
    }
}

#[async_trait]
impl RecordingBackend for FailRunningPersistenceBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        self.begins.fetch_add(1, Ordering::SeqCst);
        let connection = rusqlite::Connection::open(&self.database_path)
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        connection
            .execute_batch(
                "CREATE TRIGGER fail_running_recording_update
                 BEFORE UPDATE OF status ON recording_jobs
                 WHEN NEW.status = 'running'
                 BEGIN
                     SELECT RAISE(FAIL, 'injected running status failure');
                 END;",
            )
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        unreachable!("recording cannot run after its running state failed to persist")
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), DomainError> {
        self.finishes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait]
impl RecordingBackend for BlockingRunningPersistenceBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        self.begins.fetch_add(1, Ordering::SeqCst);
        let connection = rusqlite::Connection::open(&self.database_path)
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        connection
            .execute_batch("BEGIN EXCLUSIVE")
            .map_err(|error| DomainError::Internal(error.to_string()))?;
        *self.database_lock.lock().expect("database lock") = Some(connection);
        self.lock_entered.notify_one();
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        unreachable!("recording cannot run before its running state becomes durable")
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), DomainError> {
        self.finishes.fetch_add(1, Ordering::SeqCst);
        if let Some(connection) = self.database_lock.lock().expect("database lock").take() {
            connection
                .execute_batch("ROLLBACK")
                .map_err(|error| DomainError::Internal(error.to_string()))?;
        }
        Ok(())
    }
}

#[async_trait]
impl RecordingBackend for FailingLifecycleBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        self.begins.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "injected recording failure".to_owned(),
        ))
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), DomainError> {
        self.finishes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait]
impl RecordingBackend for BeginFailingBackend {
    async fn preflight(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        _config: &AppConfig,
        _items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        self.begins.fetch_add(1, Ordering::SeqCst);
        Err(DomainError::DependencyUnavailable(
            "injected begin failure".to_owned(),
        ))
    }

    async fn record(
        &self,
        _config: &AppConfig,
        _item: &PreparedRecording,
        _cancellation: &RecordingCancellation,
        _progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        unreachable!("recording cannot start after begin_job fails")
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), DomainError> {
        self.finishes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
