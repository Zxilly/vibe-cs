mod llm;
mod playback;
mod playback_cache;
mod playback_tracking;
mod steam_download;
mod steam_history;
mod steam_import;

#[cfg(test)]
mod tests;

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_application::{
    DemoPlaybackLaunch, DemoPlaybackLaunchRequest, DemoPlaybackStop, IntegrationPort,
    LlmTestResult, MatchHistorySyncResult,
};
use vibe_cs_domain::{
    AppConfig, DomainError, LlmConfig, MatchDownloadJob, MatchHistoryQuery, Page, SteamMatchRecord,
};
use vibe_cs_integrations::{DownloadCancellation, IntegrationError};
use vibe_cs_storage::Storage;

use self::{
    playback_tracking::TrackedPlaybackState,
    steam_history::{RuntimeSteamBackend, SystemSteamBackend},
};

/// Concrete adapter for locally configured services and tools.
#[derive(Debug, Clone)]
pub struct RuntimeIntegrationPort {
    storage: Storage,
    data_dir: PathBuf,
    hlae_root: PathBuf,
    steam_backend: Arc<dyn RuntimeSteamBackend>,
    steam_downloads: Arc<Mutex<HashMap<Uuid, DownloadCancellation>>>,
    tracked_playback: Arc<Mutex<TrackedPlaybackState>>,
}

impl RuntimeIntegrationPort {
    #[must_use]
    pub fn new(storage: Storage, data_dir: PathBuf, hlae_root: PathBuf) -> Self {
        Self {
            storage,
            data_dir,
            hlae_root,
            steam_backend: Arc::new(SystemSteamBackend),
            steam_downloads: Arc::new(Mutex::new(HashMap::new())),
            tracked_playback: Arc::new(Mutex::new(TrackedPlaybackState::Idle)),
        }
    }

    #[cfg(test)]
    fn with_steam_backend(mut self, backend: Arc<dyn RuntimeSteamBackend>) -> Self {
        self.steam_backend = backend;
        self
    }

    async fn config(&self) -> Result<AppConfig, DomainError> {
        self.storage
            .get_config()
            .await
            .map_err(|error| storage_error(&error))
            .map(Option::unwrap_or_default)
    }

    /// Marks non-terminal download records left by a previous process as failed.
    ///
    /// # Errors
    ///
    /// Returns the storage error without starting the runtime when the download
    /// jobs and their Steam match records cannot be recovered atomically.
    pub async fn recover_orphaned_downloads(&self) -> vibe_cs_storage::Result<u64> {
        self.storage
            .recover_orphaned_match_downloads(
                "the local service stopped before the download completed".to_owned(),
            )
            .await
    }
}

#[async_trait]
impl IntegrationPort for RuntimeIntegrationPort {
    async fn llm_test(&self, requested: LlmConfig) -> Result<LlmTestResult, DomainError> {
        let config = self.config().await?;
        let test_config = Self::llm_test_config(config, requested);
        self.llm_agent_test(&test_config).await
    }

    async fn play_demo(
        &self,
        request: DemoPlaybackLaunchRequest,
    ) -> Result<DemoPlaybackLaunch, DomainError> {
        let config = self.config().await?;
        self.play_demo_isolated(&config, request).await
    }

    async fn stop_demo(&self, session_token: Uuid) -> Result<DemoPlaybackStop, DomainError> {
        self.stop_demo_isolated(session_token).await
    }

    async fn list_match_history(
        &self,
        query: MatchHistoryQuery,
    ) -> Result<Page<SteamMatchRecord>, DomainError> {
        let config = self.config().await?;
        self.list_steam_history(&config, query).await
    }

    async fn sync_match_history(&self) -> Result<MatchHistorySyncResult, DomainError> {
        let config = self.config().await?;
        self.sync_steam_history(&config).await
    }

    async fn start_match_download(
        &self,
        match_id: String,
    ) -> Result<MatchDownloadJob, DomainError> {
        let config = self.config().await?;
        self.start_steam_download(&config, &match_id).await
    }

    async fn list_active_match_downloads(&self) -> Result<Vec<MatchDownloadJob>, DomainError> {
        let config = self.config().await?;
        self.list_active_steam_downloads(&config).await
    }

    async fn cancel_match_download(&self, job_id: Uuid) -> Result<MatchDownloadJob, DomainError> {
        self.cancel_steam_download(job_id).await
    }
}

fn is_secret_placeholder(value: &str) -> bool {
    matches!(value.trim(), "" | "********" | "••••••••" | "<redacted>")
}

fn integration_error(error: IntegrationError) -> DomainError {
    match error {
        IntegrationError::NotConfigured {
            integration,
            message,
        } => DomainError::DependencyUnavailable(format!(
            "{integration} is not configured: {message}"
        )),
        IntegrationError::InvalidConfiguration(message) => {
            DomainError::InvalidInput(format!("invalid configuration: {message}"))
        }
        IntegrationError::InvalidInput(message) => DomainError::InvalidInput(message),
        IntegrationError::Unavailable {
            integration,
            message,
        } => DomainError::DependencyUnavailable(format!("{integration} is unavailable: {message}")),
        IntegrationError::Cancelled => DomainError::Conflict("download cancelled".to_owned()),
        IntegrationError::Io { path, source } => DomainError::DependencyUnavailable(format!(
            "local file operation failed at {}: {source}",
            path.display()
        )),
        IntegrationError::Http(error) => {
            DomainError::DependencyUnavailable(format!("external service request failed: {error}"))
        }
        IntegrationError::HttpStatus { status, message } => DomainError::DependencyUnavailable(
            format!("remote service returned HTTP {status}: {message}"),
        ),
        IntegrationError::ResponseLimit(limit) => DomainError::DependencyUnavailable(format!(
            "response exceeded the configured limit of {limit} bytes"
        )),
        IntegrationError::Protocol(message) => {
            DomainError::DependencyUnavailable(format!("external service error: {message}"))
        }
        IntegrationError::Url(error) => DomainError::InvalidInput(format!("invalid URL: {error}")),
        IntegrationError::Json(error) => {
            DomainError::DependencyUnavailable(format!("invalid external JSON response: {error}"))
        }
    }
}

fn storage_error(error: &vibe_cs_storage::StorageError) -> DomainError {
    match error {
        vibe_cs_storage::StorageError::Domain(domain) => match domain {
            DomainError::NotFound(message) => DomainError::NotFound(message.clone()),
            DomainError::InvalidInput(message) => DomainError::InvalidInput(message.clone()),
            DomainError::Conflict(message) => DomainError::Conflict(message.clone()),
            DomainError::DependencyUnavailable(message) => {
                DomainError::DependencyUnavailable(message.clone())
            }
            DomainError::CleanupFailed(message) => DomainError::CleanupFailed(message.clone()),
            DomainError::Internal(message) => DomainError::Internal(message.clone()),
        },
        other => DomainError::Internal(format!("storage operation failed: {other}")),
    }
}

fn io_error(operation: &str, error: &std::io::Error) -> DomainError {
    DomainError::DependencyUnavailable(format!("unable to {operation}: {error}"))
}
