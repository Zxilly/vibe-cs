use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, LlmConfig, MatchDownloadJob, MatchHistoryQuery, Page, SteamMatchRecord,
};

#[derive(Debug, Clone, PartialEq)]
pub struct RadarTransformData {
    pub position_x: f64,
    pub position_y: f64,
    pub scale: f64,
    pub rotate: bool,
    pub zoom: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarImageData {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub browser_displayable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RadarOverviewData {
    pub map_name: String,
    pub transform: Option<RadarTransformData>,
    pub image: Option<RadarImageData>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct MapGeometryCacheSummary {
    pub files: u32,
    pub bytes: u64,
}

#[async_trait]
pub trait SourceAssetPort: Send + Sync + std::fmt::Debug {
    async fn radar_overview(&self, map_name: String) -> Result<RadarOverviewData, DomainError>;
    /// The game's own HUD icons as SVG text, keyed `group/name`.
    async fn hud_icons(&self) -> Result<BTreeMap<String, String>, DomainError>;
    /// Cached collision geometry files (`.vmap`) used by camera planning.
    async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError>;
    async fn clear_map_geometry_cache(&self) -> Result<(), DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledSourceAssetPort;

#[async_trait]
impl SourceAssetPort for DisabledSourceAssetPort {
    async fn radar_overview(&self, _map_name: String) -> Result<RadarOverviewData, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local game asset store".to_owned(),
        ))
    }

    async fn hud_icons(&self) -> Result<BTreeMap<String, String>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local game asset store".to_owned(),
        ))
    }

    async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local map geometry".to_owned(),
        ))
    }
    async fn clear_map_geometry_cache(&self) -> Result<(), DomainError> {
        Err(DomainError::DependencyUnavailable(
            "local map geometry".to_owned(),
        ))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DemoPlaybackLaunchRequest {
    pub session_token: Uuid,
    pub demo_id: Uuid,
    pub path: String,
    pub expected_sha256: Option<String>,
    pub start_tick: Option<u64>,
    pub player: Option<String>,
    pub timescale: Option<f64>,
}

/// A started playback process.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DemoPlaybackLaunch {
    pub started: bool,
    pub process_id: u32,
    #[ts(optional)]
    pub demo_id: Option<String>,
}

/// The result of stopping playback, including stopping one already stopped.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DemoPlaybackStop {
    pub stopped: bool,
    pub process_id: Option<u32>,
    pub already_stopped: bool,
    pub forced_process_stop: bool,
}

/// What one share-code sync pass wrote.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct MatchHistorySyncResult {
    pub synced: usize,
    pub created: u64,
    pub total: u64,
    pub cursor_advanced: bool,
}

/// The reachability probe for the configured LLM.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct LlmTestResult {
    pub ok: bool,
    pub provider: String,
    pub model: String,
    pub capabilities: LlmCapabilities,
}

/// What the provider's API supports, as probed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct LlmCapabilities {
    pub protocol: LlmProtocol,
    pub chat: bool,
    pub stream: bool,
    pub tools: bool,
}

/// The wire protocol spoken to the provider.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LlmProtocol {
    OpenaiChatCompletions,
}

#[async_trait]
pub trait IntegrationPort: Send + Sync + std::fmt::Debug {
    async fn llm_test(&self, config: LlmConfig) -> Result<LlmTestResult, DomainError>;
    async fn play_demo(
        &self,
        request: DemoPlaybackLaunchRequest,
    ) -> Result<DemoPlaybackLaunch, DomainError>;
    async fn stop_demo(&self, session_token: Uuid) -> Result<DemoPlaybackStop, DomainError>;
    async fn list_match_history(
        &self,
        query: MatchHistoryQuery,
    ) -> Result<Page<SteamMatchRecord>, DomainError>;
    async fn sync_match_history(&self) -> Result<MatchHistorySyncResult, DomainError>;
    async fn start_match_download(&self, match_id: String)
    -> Result<MatchDownloadJob, DomainError>;
    async fn list_active_match_downloads(&self) -> Result<Vec<MatchDownloadJob>, DomainError>;
    async fn cancel_match_download(&self, job_id: Uuid) -> Result<MatchDownloadJob, DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledIntegrationPort;

#[async_trait]
impl IntegrationPort for DisabledIntegrationPort {
    async fn llm_test(&self, _config: LlmConfig) -> Result<LlmTestResult, DomainError> {
        Err(DomainError::DependencyUnavailable("llm_test".to_owned()))
    }

    async fn play_demo(
        &self,
        _request: DemoPlaybackLaunchRequest,
    ) -> Result<DemoPlaybackLaunch, DomainError> {
        Err(DomainError::DependencyUnavailable("demo_play".to_owned()))
    }

    async fn stop_demo(&self, _session_token: Uuid) -> Result<DemoPlaybackStop, DomainError> {
        Err(DomainError::DependencyUnavailable("demo_stop".to_owned()))
    }

    async fn list_match_history(
        &self,
        _query: MatchHistoryQuery,
    ) -> Result<Page<SteamMatchRecord>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history".to_owned(),
        ))
    }

    async fn sync_match_history(&self) -> Result<MatchHistorySyncResult, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_sync".to_owned(),
        ))
    }

    async fn start_match_download(
        &self,
        _match_id: String,
    ) -> Result<MatchDownloadJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_download".to_owned(),
        ))
    }

    async fn list_active_match_downloads(&self) -> Result<Vec<MatchDownloadJob>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_downloads_active".to_owned(),
        ))
    }

    async fn cancel_match_download(&self, _job_id: Uuid) -> Result<MatchDownloadJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "match_history_download_cancel".to_owned(),
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DemoWatchRootStatus {
    pub path: String,
    pub state: String,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DemoWatchStatus {
    pub running: bool,
    pub roots: Vec<DemoWatchRootStatus>,
    pub last_scan_at: Option<DateTime<Utc>>,
    pub last_event_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub imported: u64,
    pub updated: u64,
    pub missing: u64,
}

#[async_trait]
pub trait DemoWatchPort: Send + Sync + std::fmt::Debug {
    async fn reconfigure(&self, paths: Vec<String>) -> Result<DemoWatchStatus, DomainError>;
    async fn rescan(&self) -> Result<DemoWatchStatus, DomainError>;
    async fn status(&self) -> DemoWatchStatus;
}

#[derive(Debug, Default)]
pub struct DisabledDemoWatchPort;

#[async_trait]
impl DemoWatchPort for DisabledDemoWatchPort {
    async fn reconfigure(&self, paths: Vec<String>) -> Result<DemoWatchStatus, DomainError> {
        Ok(DemoWatchStatus {
            roots: paths
                .into_iter()
                .map(|path| DemoWatchRootStatus {
                    path,
                    state: "disabled".to_owned(),
                    message: Some("directory watcher is not available in this host".to_owned()),
                })
                .collect(),
            ..DemoWatchStatus::default()
        })
    }

    async fn rescan(&self) -> Result<DemoWatchStatus, DomainError> {
        Ok(DemoWatchStatus::default())
    }

    async fn status(&self) -> DemoWatchStatus {
        DemoWatchStatus::default()
    }
}
