mod clip_validation;
mod demo_guard;
mod port;
mod recovery;
mod replay;
mod runner;
mod segment_plan;
mod stage_progress;

#[cfg(test)]
mod tests;

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_application::AnalysisPort;
use vibe_cs_domain::{
    AppConfig, DemoRecord, DomainError, RecordedClip, RecordingJob, RecordingRequest, ReplayFrame,
};
use vibe_cs_recording::SegmentPlan;
use vibe_cs_storage::Storage;

use crate::recording_progress::RecordingProgressSink;

pub(crate) use demo_guard::verify_recording_demo_content;
pub(crate) use replay::{camera_run_id, capture_replay_frames};
pub(crate) use segment_plan::{authoritative_tick_rate, build_segment_plan};

use demo_guard::VerifiedRecordingDemo;

pub type RecordingCancellation = vibe_cs_media::ProcessCancellation;

#[derive(Debug, Clone, PartialEq)]
pub enum OrphanedRecordingRecovery {
    NoPublishedClip,
    PublishedClip {
        item_index: usize,
        clip: Box<RecordedClip>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedRecording {
    pub job_id: Uuid,
    pub item_index: usize,
    pub request: RecordingRequest,
    pub demo: DemoRecord,
    pub segment: SegmentPlan,
    pub replay_frames: Vec<ReplayFrame>,
}

enum PreparedRecordingItem {
    Cached {
        request: Box<RecordingRequest>,
        clip: Box<RecordedClip>,
        spec_fingerprint: String,
    },
    Record(Box<PreparedRecording>),
}

struct PreparedRecordingJob {
    items: Vec<PreparedRecordingItem>,
    _demo_guards: Vec<Arc<VerifiedRecordingDemo>>,
}

impl PreparedRecordingJob {
    fn backend_items(&self) -> Vec<PreparedRecording> {
        self.items
            .iter()
            .filter_map(|item| match item {
                PreparedRecordingItem::Cached { .. } => None,
                PreparedRecordingItem::Record(prepared) => Some((**prepared).clone()),
            })
            .collect()
    }

    fn has_backend_work(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item, PreparedRecordingItem::Record(_)))
    }
}

#[derive(Debug, Clone)]
struct ActiveRecording {
    cancellation: RecordingCancellation,
    persistence: Arc<Mutex<()>>,
}

type ActiveRecordings = Arc<Mutex<HashMap<Uuid, ActiveRecording>>>;

struct RecordingRun {
    storage: Storage,
    backend: Arc<dyn RecordingBackend>,
    active: ActiveRecordings,
    config: AppConfig,
    job: RecordingJob,
    prepared: PreparedRecordingJob,
    cancellation: RecordingCancellation,
    persistence: Arc<Mutex<()>>,
}

#[async_trait]
pub trait RecordingBackend: Send + Sync + std::fmt::Debug {
    async fn preflight(
        &self,
        config: &AppConfig,
        items: &[PreparedRecording],
    ) -> Result<(), DomainError>;

    async fn record(
        &self,
        config: &AppConfig,
        item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError>;

    /// Removes only artifacts durably leased to one persisted non-terminal job.
    ///
    /// # Errors
    ///
    /// Returns an error when a present lease cannot be authenticated or its
    /// exact artifacts cannot be removed safely. The default backend owns no
    /// recoverable artifacts.
    async fn recover_orphaned_job(
        &self,
        _job: &RecordingJob,
    ) -> Result<OrphanedRecordingRecovery, DomainError> {
        Ok(OrphanedRecordingRecovery::NoPublishedClip)
    }

    /// Retires backend-owned publication evidence only after the clip and its
    /// owning job output are durable in storage.
    async fn commit_recorded_clip(
        &self,
        _job_id: Uuid,
        _item_index: usize,
        _clip: &RecordedClip,
    ) -> Result<(), DomainError> {
        Ok(())
    }

    async fn begin_job(
        &self,
        config: &AppConfig,
        items: &[PreparedRecording],
    ) -> Result<(), DomainError> {
        self.preflight(config, items).await
    }

    async fn finish_job(&self, _job_id: Uuid) -> Result<(), DomainError> {
        Ok(())
    }
}

#[derive(Clone)]
pub struct RuntimeRecordingPort {
    storage: Storage,
    backend: Arc<dyn RecordingBackend>,
    active: ActiveRecordings,
    analysis: Option<Arc<dyn AnalysisPort>>,
}

impl std::fmt::Debug for RuntimeRecordingPort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeRecordingPort")
            .field("storage", &self.storage)
            .field("backend", &self.backend)
            .finish_non_exhaustive()
    }
}

impl RuntimeRecordingPort {
    #[must_use]
    pub fn new(storage: Storage, backend: Arc<dyn RecordingBackend>) -> Self {
        Self {
            storage,
            backend,
            active: Arc::new(Mutex::new(HashMap::new())),
            analysis: None,
        }
    }

    #[must_use]
    pub fn with_analysis(mut self, analysis: Arc<dyn AnalysisPort>) -> Self {
        self.analysis = Some(analysis);
        self
    }
}

fn truncate_message(message: &str) -> String {
    message.chars().take(1_000).collect()
}

fn storage_error(error: &vibe_cs_storage::StorageError) -> DomainError {
    match error {
        vibe_cs_storage::StorageError::RecordingRetryAlreadyClaimed(parent_id) => {
            DomainError::Conflict(format!(
                "recording retry for {parent_id} was already claimed by another durable job"
            ))
        }
        _ => DomainError::Internal(format!("storage operation failed: {error}")),
    }
}
