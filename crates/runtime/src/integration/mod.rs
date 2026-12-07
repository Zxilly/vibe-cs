mod gsi;
mod llm;
mod playback;
mod playback_cache;
mod playback_cache_io;
mod playback_tracking;
mod responses;
mod steam_download;
mod steam_history;
mod steam_import;

#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex as StdMutex},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;
use vibe_cs_application::IntegrationPort;
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_integrations::{
    DependencyInspector, DownloadCancellation, GsiPayload, GsiState, IntegrationError,
    parse_gsi_payload,
};
use vibe_cs_storage::Storage;

use self::{
    gsi::MAXIMUM_GSI_PAYLOAD_BYTES,
    playback_cache::{PlaybackDataDirectory, open_playback_data_directory},
    playback_tracking::{PlaybackLaunchGuard, TrackedPlaybackState},
    responses::typed_response,
    steam_history::{RuntimeSteamBackend, SystemSteamBackend},
};

/// Concrete adapter for locally configured services and tools.
#[derive(Debug, Clone)]
pub struct RuntimeIntegrationPort {
    storage: Storage,
    data_dir: PathBuf,
    inspector: DependencyInspector,
    gsi: Arc<RwLock<GsiState>>,
    steam_backend: Arc<dyn RuntimeSteamBackend>,
    steam_downloads: Arc<Mutex<HashMap<Uuid, DownloadCancellation>>>,
    #[cfg(test)]
    steam_terminal_failure_budget: Arc<std::sync::atomic::AtomicUsize>,
    tracked_playback: Arc<StdMutex<TrackedPlaybackState>>,
    playback_data_dir: Arc<PlaybackDataDirectory>,
    playback_guards: Arc<StdMutex<HashMap<Uuid, PlaybackLaunchGuard>>>,
}

impl RuntimeIntegrationPort {
    #[must_use]
    pub fn new(storage: Storage, data_dir: PathBuf) -> Self {
        Self::new_with_state(
            storage,
            data_dir,
            Arc::new(RwLock::new(GsiState::default())),
        )
    }

    #[must_use]
    pub fn new_with_state(storage: Storage, data_dir: PathBuf, gsi: Arc<RwLock<GsiState>>) -> Self {
        let playback_data_dir = Arc::new(open_playback_data_directory(&data_dir).map_or_else(
            |error| PlaybackDataDirectory::Unavailable(error.to_string()),
            PlaybackDataDirectory::Open,
        ));
        Self {
            storage,
            data_dir,
            inspector: DependencyInspector,
            gsi,
            steam_backend: Arc::new(SystemSteamBackend),
            steam_downloads: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            steam_terminal_failure_budget: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            tracked_playback: Arc::new(StdMutex::new(TrackedPlaybackState::Idle)),
            playback_data_dir,
            playback_guards: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    #[cfg(test)]
    fn with_steam_backend(mut self, backend: Arc<dyn RuntimeSteamBackend>) -> Self {
        self.steam_backend = backend;
        self
    }

    #[cfg(test)]
    fn with_steam_terminal_failures(self, failures: usize) -> Self {
        self.steam_terminal_failure_budget
            .store(failures, std::sync::atomic::Ordering::SeqCst);
        self
    }

    /// Updates the in-memory GSI snapshot after a host validates an incoming payload.
    pub async fn apply_gsi(&self, payload: GsiPayload, received_at: DateTime<Utc>) {
        self.gsi.write().await.apply(payload, received_at);
    }

    async fn config(&self) -> Result<AppConfig, DomainError> {
        self.storage
            .get_config()
            .await
            .map_err(|error| storage_error(&error))
            .map(Option::unwrap_or_default)
    }

    /// Marks non-terminal download records left by a previous process as failed.
    /// A new download can then be started explicitly without reusing partial files.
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
    async fn request(&self, capability: &str, request: Value) -> Result<Value, DomainError> {
        let config = self.config().await?;
        match capability {
            "dependency_status" => serde_json::to_value(self.inspector.inspect(&config))
                .map_err(|error| json_error(&error)),
            "llm_status" => Ok(Self::llm_status(&config)),
            "llm_test" => {
                let test_config = Self::llm_test_config(config, &request)?;
                self.llm_agent_test(&test_config).await
            }
            "llm_commentary" => self.llm_commentary(&config, &request, false).await,
            "gsi_ingest" => {
                let bytes = serde_json::to_vec(&request).map_err(|error| json_error(&error))?;
                let payload = parse_gsi_payload(&bytes, MAXIMUM_GSI_PAYLOAD_BYTES)
                    .map_err(integration_error)?;
                self.apply_gsi(payload, Utc::now()).await;
                Ok(json!({ "accepted": true }))
            }
            "gsi_status" => self.gsi_status(&config).await,
            "gsi_install" => self.install_gsi(&config, &request).await,
            "gsi_remove" | "config_backup_restore" => self.restore_gsi(&config).await,
            "config_backup_status" => self.recovery_status().await,
            "demo_playback_status" => self.playback_status(&config).await.and_then(typed_response),
            "demo_playback_preflight" => self
                .playback_preflight(&config, &request)
                .await
                .and_then(|(_, response)| typed_response(response)),
            "demo_play" => self.play_demo(&config, &request).await,
            "demo_stop" => self.stop_demo(&request).await,
            "match_history" => self.list_steam_history(&config, &request).await,
            "match_history_sync" => self.sync_steam_history(&config).await,
            "match_history_test" => {
                let test_config = Self::steam_test_config(config.steam, &request)?;
                self.test_steam_history(&test_config).await
            }
            "match_history_download" => self.start_steam_download(&config, &request).await,
            "match_history_downloads_active" => self.list_active_steam_downloads(&config).await,
            "match_history_download_status" => self.steam_download_status(&request).await,
            "match_history_download_cancel" => self.cancel_steam_download(&request).await,
            "match_history_disconnect" => self.disconnect_steam(&config).await,
            _ => Err(DomainError::DependencyUnavailable(format!(
                "unsupported integration capability: {capability}"
            ))),
        }
    }
}

fn parse_request_uuid(request: &Value, field: &str) -> Result<Uuid, DomainError> {
    request
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| DomainError::InvalidInput(format!("{field} is required")))?
        .parse()
        .map_err(|_| DomainError::InvalidInput(format!("{field} must be a UUID")))
}

fn is_secret_placeholder(value: &str) -> bool {
    matches!(value.trim(), "" | "********" | "••••••••" | "<redacted>")
}

fn integration_error(error: IntegrationError) -> DomainError {
    match error {
        IntegrationError::NotConfigured {
            integration,
            message,
        }
        | IntegrationError::Unavailable {
            integration,
            message,
        } => DomainError::DependencyUnavailable(format!("{integration}: {message}")),
        IntegrationError::InvalidConfiguration(message)
        | IntegrationError::InvalidInput(message)
        | IntegrationError::Protocol(message) => DomainError::InvalidInput(message),
        IntegrationError::HttpStatus { status, message } => DomainError::DependencyUnavailable(
            format!("remote service returned HTTP {status}: {message}"),
        ),
        IntegrationError::ResponseLimit(limit) => {
            DomainError::InvalidInput(format!("integration response exceeded {limit} bytes"))
        }
        IntegrationError::Cancelled => DomainError::Conflict("download cancelled".to_owned()),
        IntegrationError::Io { path, source } => DomainError::DependencyUnavailable(format!(
            "I/O failure for {}: {source}",
            path.display()
        )),
        IntegrationError::Http(error) => {
            DomainError::DependencyUnavailable(format!("integration request failed: {error}"))
        }
        IntegrationError::Url(error) => DomainError::InvalidInput(format!("invalid URL: {error}")),
        IntegrationError::Json(error) => {
            DomainError::InvalidInput(format!("invalid integration response: {error}"))
        }
    }
}

fn storage_error(error: &vibe_cs_storage::StorageError) -> DomainError {
    match error {
        vibe_cs_storage::StorageError::Domain(DomainError::NotFound(message)) => {
            DomainError::NotFound(message.clone())
        }
        vibe_cs_storage::StorageError::Domain(DomainError::InvalidInput(message)) => {
            DomainError::InvalidInput(message.clone())
        }
        vibe_cs_storage::StorageError::Domain(DomainError::Conflict(message)) => {
            DomainError::Conflict(message.clone())
        }
        vibe_cs_storage::StorageError::Domain(DomainError::DependencyUnavailable(message)) => {
            DomainError::DependencyUnavailable(message.clone())
        }
        vibe_cs_storage::StorageError::Domain(DomainError::CleanupFailed(message)) => {
            DomainError::CleanupFailed(message.clone())
        }
        vibe_cs_storage::StorageError::Domain(DomainError::Internal(message)) => {
            DomainError::Internal(message.clone())
        }
        _ => DomainError::Internal(format!("storage operation failed: {error}")),
    }
}

fn json_error(error: &serde_json::Error) -> DomainError {
    DomainError::Internal(format!("JSON operation failed: {error}"))
}

fn io_error(operation: &str, error: &std::io::Error) -> DomainError {
    DomainError::Internal(format!("{operation}: {error}"))
}
