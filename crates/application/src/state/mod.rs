mod sessions;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    AnalysisPort, ApiError, ApiResult, CosmeticsPort, DemoWatchPort, DisabledAnalysisPort,
    DisabledCosmeticsPort, DisabledDemoWatchPort, DisabledExportPort, DisabledIntegrationPort,
    DisabledMediaPort, DisabledPlayerPort, DisabledRecordingPort, DisabledReviewPort,
    DisabledSourceAssetPort, ExportPort, IntegrationPort, MediaPort, PlayerPort, RecordingPort,
    ReviewPort, SourceAssetPort, analysis_tasks::AnalysisTaskRegistry,
};

pub(crate) use sessions::OutputMediaCache;
use sessions::{ExclusiveSession, runtime_session_busy};

#[derive(Clone)]
pub struct AppState {
    pub(crate) camera_preview: Arc<dyn crate::CameraPreviewPort>,
    pub(crate) storage: vibe_cs_storage::Storage,
    pub(crate) analysis: Arc<dyn AnalysisPort>,
    pub(crate) analysis_tasks: AnalysisTaskRegistry,
    pub(crate) review: Arc<dyn ReviewPort>,
    pub(crate) cosmetics: Arc<dyn CosmeticsPort>,
    pub(crate) recording: Arc<dyn RecordingPort>,
    pub(crate) exports: Arc<dyn ExportPort>,
    pub(crate) media: Arc<dyn MediaPort>,
    pub(crate) players: Arc<dyn PlayerPort>,
    pub(crate) source_assets: Arc<dyn SourceAssetPort>,
    pub(crate) integrations: Arc<dyn IntegrationPort>,
    pub(crate) demo_watch: Arc<dyn DemoWatchPort>,
    pub(crate) started_at: DateTime<Utc>,
    runtime_session: Arc<Mutex<ExclusiveSession>>,
    pub(crate) recording_materializations: Arc<Mutex<HashSet<Uuid>>>,
    /// Probed media facts for the outputs list, keyed by path and size. See
    /// `routes::outputs::attach_media_info` for why it exists and what
    /// invalidates it.
    pub(crate) output_media_cache: OutputMediaCache,
    pub(crate) output_mutations: Arc<Mutex<()>>,
    data_dir: Arc<PathBuf>,
    hlae_root: Arc<PathBuf>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppState")
            .field("storage", &self.storage)
            .field("analysis", &self.analysis)
            .field("analysis_tasks", &self.analysis_tasks)
            .field("review", &self.review)
            .field("cosmetics", &self.cosmetics)
            .field("recording", &self.recording)
            .field("exports", &self.exports)
            .field("media", &self.media)
            .field("players", &self.players)
            .field("source_assets", &self.source_assets)
            .field("integrations", &self.integrations)
            .field("demo_watch", &self.demo_watch)
            .field("started_at", &self.started_at)
            .field("data_dir", &self.data_dir)
            .field("hlae_root", &self.hlae_root)
            .finish_non_exhaustive()
    }
}

impl AppState {
    pub fn new(storage: vibe_cs_storage::Storage, data_dir: PathBuf) -> Self {
        let hlae_root = data_dir.join("runtimes").join("hlae");
        Self {
            storage,
            camera_preview: Arc::new(crate::DisabledCameraPreviewPort),
            analysis: Arc::new(DisabledAnalysisPort),
            analysis_tasks: AnalysisTaskRegistry::default(),
            review: Arc::new(DisabledReviewPort),
            cosmetics: Arc::new(DisabledCosmeticsPort),
            recording: Arc::new(DisabledRecordingPort),
            exports: Arc::new(DisabledExportPort),
            media: Arc::new(DisabledMediaPort),
            players: Arc::new(DisabledPlayerPort),
            source_assets: Arc::new(DisabledSourceAssetPort),
            integrations: Arc::new(DisabledIntegrationPort),
            demo_watch: Arc::new(DisabledDemoWatchPort),
            started_at: Utc::now(),
            runtime_session: Arc::new(Mutex::new(ExclusiveSession::Idle)),
            recording_materializations: Arc::new(Mutex::new(HashSet::new())),
            output_media_cache: Arc::new(Mutex::new(HashMap::new())),
            output_mutations: Arc::new(Mutex::new(())),
            data_dir: Arc::new(data_dir),
            hlae_root: Arc::new(hlae_root),
        }
    }

    #[must_use]
    pub fn with_analysis(mut self, port: Arc<dyn AnalysisPort>) -> Self {
        self.analysis = port;
        self
    }

    #[must_use]
    pub fn with_camera_preview(mut self, port: Arc<dyn crate::CameraPreviewPort>) -> Self {
        self.camera_preview = port;
        self
    }

    #[must_use]
    pub fn with_review(mut self, port: Arc<dyn ReviewPort>) -> Self {
        self.review = port;
        self
    }

    #[must_use]
    pub fn with_cosmetics(mut self, port: Arc<dyn CosmeticsPort>) -> Self {
        self.cosmetics = port;
        self
    }

    #[must_use]
    pub fn with_recording(mut self, port: Arc<dyn RecordingPort>) -> Self {
        self.recording = port;
        self
    }

    #[must_use]
    pub fn with_exports(mut self, port: Arc<dyn ExportPort>) -> Self {
        self.exports = port;
        self
    }

    #[must_use]
    pub fn with_media(mut self, port: Arc<dyn MediaPort>) -> Self {
        self.media = port;
        self
    }

    #[must_use]
    pub fn with_players(mut self, port: Arc<dyn PlayerPort>) -> Self {
        self.players = port;
        self
    }

    #[must_use]
    pub fn with_source_assets(mut self, port: Arc<dyn SourceAssetPort>) -> Self {
        self.source_assets = port;
        self
    }

    #[must_use]
    pub fn with_integrations(mut self, port: Arc<dyn IntegrationPort>) -> Self {
        self.integrations = port;
        self
    }

    #[must_use]
    pub fn with_demo_watch(mut self, port: Arc<dyn DemoWatchPort>) -> Self {
        self.demo_watch = port;
        self
    }

    #[must_use]
    pub fn with_hlae_root(mut self, hlae_root: PathBuf) -> Self {
        self.hlae_root = Arc::new(hlae_root);
        self
    }

    #[must_use]
    pub fn storage(&self) -> &vibe_cs_storage::Storage {
        &self.storage
    }

    pub fn data_dir(&self) -> &PathBuf {
        &self.data_dir
    }

    #[must_use]
    pub fn hlae_root(&self) -> &PathBuf {
        &self.hlae_root
    }

    /// Starts the Take attachment owners after runtime recording recovery.
    ///
    /// # Errors
    /// Returns a storage error if durable recording jobs cannot be inspected.
    pub async fn recover_recording_materializations(&self) -> vibe_cs_storage::Result<()> {
        crate::recording_materialization::recover(self).await
    }

    pub(crate) async fn reserve_playback_session(&self) -> ApiResult<Uuid> {
        let token = Uuid::new_v4();
        let mut session = self.runtime_session.lock().await;
        match *session {
            ExclusiveSession::Idle => {
                *session = ExclusiveSession::Playback { token };
                Ok(token)
            }
            ExclusiveSession::Recording { .. } => Err(runtime_session_busy(
                "A recording job is using the local game session",
            )),
            ExclusiveSession::Playback { .. } => Err(runtime_session_busy(
                "The local game session is already reserved",
            )),
        }
    }

    pub(crate) async fn active_playback_token(&self) -> ApiResult<Uuid> {
        let session = self.runtime_session.lock().await;
        match *session {
            ExclusiveSession::Playback { token } => Ok(token),
            ExclusiveSession::Idle | ExclusiveSession::Recording { .. } => Err(ApiError::new(
                StatusCode::CONFLICT,
                "playback_not_active",
                "No local demo playback session is active",
            )),
        }
    }

    pub(crate) async fn release_playback_session(&self, token: Uuid) {
        let mut session = self.runtime_session.lock().await;
        if matches!(*session, ExclusiveSession::Playback { token: active } if active == token) {
            *session = ExclusiveSession::Idle;
        }
    }

    pub(crate) async fn reserve_recording_session(
        &self,
        id: Uuid,
        allow_existing: bool,
    ) -> ApiResult<bool> {
        let mut session = self.runtime_session.lock().await;
        match *session {
            ExclusiveSession::Idle => {
                *session = ExclusiveSession::Recording { job_id: id };
                Ok(true)
            }
            ExclusiveSession::Playback { .. } => Err(runtime_session_busy(
                "Demo playback is using the local game session",
            )),
            ExclusiveSession::Recording { job_id } if job_id == id && allow_existing => Ok(false),
            ExclusiveSession::Recording { job_id } if job_id == id => Err(ApiError::new(
                StatusCode::CONFLICT,
                "recording_job_active",
                "Recording job is already active",
            )),
            ExclusiveSession::Recording { .. } => Err(runtime_session_busy(
                "A different recording job is already active",
            )),
        }
    }

    pub(crate) async fn release_recording_session(&self, id: Uuid) {
        let mut session = self.runtime_session.lock().await;
        if matches!(*session, ExclusiveSession::Recording { job_id } if job_id == id) {
            *session = ExclusiveSession::Idle;
        }
    }

    pub(crate) async fn runtime_session_snapshot(&self) -> (&'static str, Option<Uuid>) {
        let session = self.runtime_session.lock().await;
        match *session {
            ExclusiveSession::Idle => ("idle", None),
            ExclusiveSession::Playback { .. } => ("playback", None),
            ExclusiveSession::Recording { job_id } => ("recording", Some(job_id)),
        }
    }
}
