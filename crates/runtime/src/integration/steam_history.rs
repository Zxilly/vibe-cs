use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::{Value, json};
use vibe_cs_domain::{
    AppConfig, DomainError, MatchDemoStatus, MatchHistoryQuery, MatchHistoryResult, SteamConfig,
    SteamMatchRecord,
};
use vibe_cs_integrations::{
    DemoDownloadObserver, DemoDownloadPort, DemoDownloadRequest, DownloadCancellation,
    IntegrationError, MatchHistoryRequest, SecretString, SteamMatchHistoryPort,
    SteamMatchReference, SteamWebClient, decode_match_sharing_code,
};

use super::{
    RuntimeIntegrationPort, integration_error, is_secret_placeholder, json_error,
    responses::{MatchHistorySyncResult, typed_response},
    storage_error,
};

#[async_trait]
pub(super) trait RuntimeSteamBackend: Send + Sync + std::fmt::Debug {
    async fn history(
        &self,
        api_key: SecretString,
        request: MatchHistoryRequest,
    ) -> Result<Vec<SteamMatchReference>, IntegrationError>;

    async fn download(
        &self,
        api_key: SecretString,
        request: DemoDownloadRequest,
        cancellation: DownloadCancellation,
        observer: Arc<dyn DemoDownloadObserver>,
    ) -> Result<PathBuf, IntegrationError>;
}

#[derive(Debug, Default)]
pub(super) struct SystemSteamBackend;

#[async_trait]
impl RuntimeSteamBackend for SystemSteamBackend {
    async fn history(
        &self,
        api_key: SecretString,
        request: MatchHistoryRequest,
    ) -> Result<Vec<SteamMatchReference>, IntegrationError> {
        SteamWebClient::new(api_key)?.history(request).await
    }

    async fn download(
        &self,
        api_key: SecretString,
        request: DemoDownloadRequest,
        cancellation: DownloadCancellation,
        observer: Arc<dyn DemoDownloadObserver>,
    ) -> Result<PathBuf, IntegrationError> {
        SteamWebClient::new(api_key)?
            .download_archive_observed(request, cancellation, Some(observer))
            .await
    }
}

impl RuntimeIntegrationPort {
    pub(super) fn steam_test_config(
        mut config: SteamConfig,
        request: &Value,
    ) -> Result<SteamConfig, DomainError> {
        let mut requested =
            serde_json::from_value::<SteamConfig>(request.clone()).map_err(|error| {
                DomainError::InvalidInput(format!("invalid Steam test configuration: {error}"))
            })?;
        if is_secret_placeholder(&requested.web_api_key) {
            requested.web_api_key = config.web_api_key;
        }
        if is_secret_placeholder(&requested.authentication_code) {
            requested.authentication_code = config.authentication_code;
        }
        if is_secret_placeholder(&requested.known_share_code) {
            requested.known_share_code = config.known_share_code;
        }
        config = requested;
        Ok(config)
    }

    fn steam_history_request(
        config: &SteamConfig,
        maximum_results: usize,
    ) -> Result<MatchHistoryRequest, DomainError> {
        if config.web_api_key.trim().is_empty() {
            return Err(DomainError::DependencyUnavailable(
                "Steam match history is not configured; add a Web API key in Settings".to_owned(),
            ));
        }
        let request = MatchHistoryRequest {
            steam_id: config.steam_id.trim().to_owned(),
            authentication_code: SecretString::new(config.authentication_code.trim()),
            known_code: config.known_share_code.trim().to_owned(),
            maximum_results,
        };
        request.validate().map_err(integration_error)?;
        Ok(request)
    }

    pub(super) async fn test_steam_history(
        &self,
        config: &SteamConfig,
    ) -> Result<Value, DomainError> {
        let request = Self::steam_history_request(config, 1)?;
        let matches = self
            .steam_backend
            .history(SecretString::new(config.web_api_key.trim()), request)
            .await
            .map_err(integration_error)?;
        Ok(json!({ "ok": true, "next_match_available": !matches.is_empty() }))
    }

    pub(super) async fn sync_steam_history(
        &self,
        config: &AppConfig,
    ) -> Result<Value, DomainError> {
        let maximum_results =
            usize::try_from(config.steam.maximum_results.clamp(1, 100)).unwrap_or(100);
        let request = Self::steam_history_request(&config.steam, maximum_results)?;
        let seed = decode_match_sharing_code(&request.known_code).map_err(integration_error)?;
        let fetched = self
            .steam_backend
            .history(SecretString::new(config.steam.web_api_key.trim()), request)
            .await
            .map_err(integration_error)?;
        let latest_code = fetched.last().map_or_else(
            || seed.sharing_code.clone(),
            |reference| reference.sharing_code.clone(),
        );
        let mut references = Vec::with_capacity(fetched.len() + 1);
        references.push(seed);
        references.extend(fetched);
        references.sort_unstable_by_key(|reference| reference.match_id);
        references.dedup_by_key(|reference| reference.match_id);

        let now = Utc::now();
        let mut records = Vec::with_capacity(references.len());
        for reference in references {
            let id = steam_match_record_id(&config.steam.steam_id, reference.match_id);
            records.push(SteamMatchRecord {
                id,
                steam_id: config.steam.steam_id.clone(),
                match_id: reference.match_id.to_string(),
                outcome_id: reference.outcome_id.to_string(),
                token: reference.token,
                map_name: None,
                played_at: None,
                score: None,
                result: MatchHistoryResult::Unknown,
                demo_status: MatchDemoStatus::Available,
                demo_id: None,
                last_error: None,
                synced_at: now,
                updated_at: now,
            });
        }
        let synced = records.len();
        let (_, created) = self
            .storage
            .merge_synced_steam_matches(records)
            .await
            .map_err(|error| storage_error(&error))?;

        if latest_code != config.steam.known_share_code {
            let mut updated = config.clone();
            updated.steam.known_share_code = latest_code.clone();
            self.storage
                .put_config(updated)
                .await
                .map_err(|error| storage_error(&error))?;
        }
        let total = self
            .storage
            .list_steam_matches(MatchHistoryQuery {
                steam_id: Some(config.steam.steam_id.clone()),
                search: None,
                page: Some(1),
                page_size: Some(1),
            })
            .await
            .map_err(|error| storage_error(&error))?
            .total;
        typed_response(MatchHistorySyncResult {
            synced,
            created,
            total,
            cursor_advanced: latest_code != config.steam.known_share_code,
        })
    }

    pub(super) async fn list_steam_history(
        &self,
        config: &AppConfig,
        request: &Value,
    ) -> Result<Value, DomainError> {
        if config.steam.steam_id.trim().is_empty() {
            return Err(DomainError::DependencyUnavailable(
                "Steam match history is not configured; open Settings to connect an account"
                    .to_owned(),
            ));
        }
        let page = request.get("page").and_then(Value::as_u64).unwrap_or(1);
        let search = request
            .get("search")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);
        let page_size = request
            .get("page_size")
            .and_then(Value::as_u64)
            .unwrap_or(50);
        let result = self
            .storage
            .list_steam_matches(MatchHistoryQuery {
                steam_id: Some(config.steam.steam_id.clone()),
                search,
                page: Some(u32::try_from(page).unwrap_or(u32::MAX).max(1)),
                page_size: Some(u32::try_from(page_size).unwrap_or(u32::MAX).clamp(1, 200)),
            })
            .await
            .map_err(|error| storage_error(&error))?;
        serde_json::to_value(result).map_err(|error| json_error(&error))
    }

    pub(super) async fn disconnect_steam(&self, config: &AppConfig) -> Result<Value, DomainError> {
        let mut updated = config.clone();
        updated.steam = SteamConfig::default();
        self.storage
            .put_config(updated)
            .await
            .map_err(|error| storage_error(&error))?;
        Ok(json!({ "disconnected": true }))
    }
}

fn steam_match_record_id(steam_id: &str, match_id: u64) -> String {
    format!("{}:{match_id}", steam_id.trim())
}
