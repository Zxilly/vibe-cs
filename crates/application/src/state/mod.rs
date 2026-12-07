mod events;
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

use events::load_or_create_gsi_token;
use sessions::{RuntimeSessionState, runtime_session_busy};

pub use events::{ChangedEvent, EventHub};
pub(crate) use sessions::{
    OutputMediaCache, PlaybackSessionReservation, PlaybackStopReservation, RecordingPlanLease,
    RecordingPlanLeaseState,
};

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
    pub(crate) events: EventHub,
    pub(crate) started_at: DateTime<Utc>,
    pub(crate) active_recording: Arc<Mutex<Option<Uuid>>>,
    runtime_session: Arc<Mutex<RuntimeSessionState>>,
    pub(crate) recording_materializations: Arc<Mutex<HashSet<Uuid>>>,
    pub(crate) recording_plans: Arc<Mutex<HashMap<Uuid, RecordingPlanLease>>>,
    /// Probed media facts for the outputs list, keyed by path and size. See
    /// `routes::outputs::attach_media_info` for why it exists and what
    /// invalidates it.
    pub(crate) output_media_cache: OutputMediaCache,
    pub(crate) output_mutations: Arc<Mutex<()>>,
    pub(crate) gsi_last_timestamp: Arc<Mutex<Option<i64>>>,
    gsi_token: Arc<str>,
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
            .field("events", &self.events)
            .field("started_at", &self.started_at)
            .field("data_dir", &self.data_dir)
            .field("hlae_root", &self.hlae_root)
            .finish_non_exhaustive()
    }
}

impl AppState {
    pub fn new(storage: vibe_cs_storage::Storage, data_dir: PathBuf) -> Self {
        let gsi_token = load_or_create_gsi_token(&data_dir);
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
            events: EventHub::default(),
            started_at: Utc::now(),
            active_recording: Arc::new(Mutex::new(None)),
            runtime_session: Arc::new(Mutex::new(RuntimeSessionState::Idle)),
            recording_materializations: Arc::new(Mutex::new(HashSet::new())),
            recording_plans: Arc::new(Mutex::new(HashMap::new())),
            output_media_cache: Arc::new(Mutex::new(HashMap::new())),
            output_mutations: Arc::new(Mutex::new(())),
            gsi_last_timestamp: Arc::new(Mutex::new(None)),
            gsi_token: Arc::from(gsi_token),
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

    pub fn event_hub(&self) -> EventHub {
        self.events.clone()
    }

    pub(crate) fn gsi_token(&self) -> &str {
        &self.gsi_token
    }

    pub(crate) async fn reserve_playback_session(&self) -> ApiResult<PlaybackSessionReservation> {
        let token = Uuid::new_v4();
        let mut session = self.runtime_session.lock().await;
        let active_recording = *self.active_recording.lock().await;
        if let Some(job_id) = active_recording {
            *session = RuntimeSessionState::Recording { job_id };
            return Err(runtime_session_busy(
                "A recording job is using the local game session",
            ));
        }
        if !matches!(*session, RuntimeSessionState::Idle) {
            return Err(runtime_session_busy(
                "The local game session is already reserved",
            ));
        }
        *session = RuntimeSessionState::PlaybackLaunching { token };
        Ok(PlaybackSessionReservation {
            sessions: Arc::clone(&self.runtime_session),
            cleanup: Arc::clone(&self.integrations),
            token,
            runtime_launch_started: false,
            armed: true,
        })
    }

    pub(crate) async fn reserve_recording_session(
        &self,
        id: Uuid,
        allow_existing: bool,
    ) -> ApiResult<bool> {
        let mut session = self.runtime_session.lock().await;
        let mut active = self.active_recording.lock().await;
        if matches!(
            *session,
            RuntimeSessionState::PlaybackLaunching { .. }
                | RuntimeSessionState::PlaybackActive { .. }
                | RuntimeSessionState::PlaybackStopping { .. }
        ) {
            return Err(runtime_session_busy(
                "Demo playback is using the local game session",
            ));
        }
        if let Some(active_id) = *active {
            if active_id == id && allow_existing {
                *session = RuntimeSessionState::Recording { job_id: id };
                return Ok(false);
            }
            let (code, message) = if active_id == id {
                ("recording_job_active", "Recording job is already active")
            } else {
                (
                    "runtime_session_busy",
                    "A different recording job is already active",
                )
            };
            return Err(ApiError::new(StatusCode::CONFLICT, code, message));
        }
        if let RuntimeSessionState::Recording { job_id } = *session {
            if job_id == id && allow_existing {
                *active = Some(id);
                return Ok(false);
            }
            return Err(runtime_session_busy(
                "A recording job is already using the local game session",
            ));
        }
        *active = Some(id);
        *session = RuntimeSessionState::Recording { job_id: id };
        Ok(true)
    }

    pub(crate) async fn release_recording_session(&self, id: Uuid) {
        let mut session = self.runtime_session.lock().await;
        let mut active = self.active_recording.lock().await;
        if *active == Some(id) {
            *active = None;
        }
        if matches!(*session, RuntimeSessionState::Recording { job_id } if job_id == id) {
            *session = RuntimeSessionState::Idle;
        }
    }

    pub(crate) async fn begin_playback_stop(&self) -> ApiResult<PlaybackStopReservation> {
        let mut session = self.runtime_session.lock().await;
        let token = match *session {
            RuntimeSessionState::PlaybackActive { token } => token,
            RuntimeSessionState::PlaybackLaunching { .. } => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "playback_launching",
                    "Demo playback is still launching and cannot be stopped yet",
                ));
            }
            RuntimeSessionState::PlaybackStopping { .. } => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "playback_stopping",
                    "Demo playback is already stopping",
                ));
            }
            RuntimeSessionState::Idle | RuntimeSessionState::Recording { .. } => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "playback_not_active",
                    "No local demo playback session is active",
                ));
            }
        };
        *session = RuntimeSessionState::PlaybackStopping { token };
        Ok(PlaybackStopReservation {
            sessions: Arc::clone(&self.runtime_session),
            cleanup: Arc::clone(&self.integrations),
            token,
            armed: true,
        })
    }

    pub(crate) async fn runtime_session_snapshot(&self) -> (&'static str, Option<Uuid>) {
        let session = self.runtime_session.lock().await;
        let active_recording = self.active_recording.lock().await;
        match *session {
            RuntimeSessionState::Idle => ("idle", None),
            RuntimeSessionState::PlaybackLaunching { .. } => ("playback_launching", None),
            RuntimeSessionState::PlaybackActive { .. } => ("playback", None),
            RuntimeSessionState::PlaybackStopping { .. } => ("playback_stopping", None),
            RuntimeSessionState::Recording { job_id } => {
                debug_assert_eq!(*active_recording, Some(job_id));
                ("recording", Some(job_id))
            }
        }
    }

    #[cfg(test)]
    pub(crate) async fn lock_runtime_session_for_test(&self) -> impl Drop + '_ {
        self.runtime_session.lock().await
    }
}
