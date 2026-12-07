mod decompression;
mod download;
#[cfg(test)]
mod tests;

use async_trait::async_trait;
use serde::Deserialize;
use url::Url;

pub use self::{
    decompression::{
        DemoDecompressionLimits, decompress_bz2_archive, decompress_bz2_archive_cancellable,
        decompress_bz2_archive_with_limits,
    },
    download::{
        DemoDownloadObserver, DemoDownloadPort, DemoDownloadProgress, DemoDownloadRequest,
        DownloadCancellation,
    },
};
use crate::{IntegrationError, IntegrationResult, SecretString};

const MATCH_SHARING_ALPHABET: &[u8; 57] =
    b"ABCDEFGHJKLMNOPQRSTUVWXYZabcdefhijkmnopqrstuvwxyz23456789";

#[derive(Clone, PartialEq, Eq)]
pub struct MatchHistoryRequest {
    pub steam_id: String,
    pub authentication_code: SecretString,
    pub known_code: String,
    pub maximum_results: usize,
}

impl std::fmt::Debug for MatchHistoryRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MatchHistoryRequest")
            .field("steam_id", &self.steam_id)
            .field("authentication_code", &self.authentication_code)
            .field("known_code", &"[REDACTED]")
            .field("maximum_results", &self.maximum_results)
            .finish()
    }
}

impl MatchHistoryRequest {
    /// Validates Steam64 ID, sharing code, and result count.
    ///
    /// # Errors
    ///
    /// Returns an error when any field is outside its accepted format or range.
    pub fn validate(&self) -> IntegrationResult<()> {
        if self.steam_id.len() != 17
            || !self
                .steam_id
                .chars()
                .all(|character| character.is_ascii_digit())
        {
            return Err(IntegrationError::InvalidInput(
                "Steam ID must contain exactly 17 digits".to_owned(),
            ));
        }
        if !is_sharing_code(&self.known_code) {
            return Err(IntegrationError::InvalidInput(
                "known match code is invalid".to_owned(),
            ));
        }
        if !is_authentication_code(self.authentication_code.expose()) {
            return Err(IntegrationError::InvalidInput(
                "game authentication code must use the XXXX-XXXXX-XXXX format".to_owned(),
            ));
        }
        if !(1..=100).contains(&self.maximum_results) {
            return Err(IntegrationError::InvalidInput(
                "maximum_results must be between 1 and 100".to_owned(),
            ));
        }
        Ok(())
    }
}

fn is_authentication_code(value: &str) -> bool {
    let groups = value.split('-').collect::<Vec<_>>();
    groups.len() == 3
        && groups[0].len() == 4
        && groups[1].len() == 5
        && groups[2].len() == 4
        && groups.iter().all(|group| {
            group
                .chars()
                .all(|character| character.is_ascii_alphanumeric())
        })
}

fn is_sharing_code(value: &str) -> bool {
    let groups = value.split('-').collect::<Vec<_>>();
    groups.len() == 6
        && groups[0] == "CSGO"
        && groups[1..].iter().all(|group| {
            group.len() == 5
                && group
                    .bytes()
                    .all(|character| MATCH_SHARING_ALPHABET.contains(&character))
        })
}

#[derive(Clone, PartialEq, Eq)]
pub struct SteamMatchReference {
    pub sharing_code: String,
    pub match_id: u64,
    pub outcome_id: u64,
    pub token: u16,
}

impl std::fmt::Debug for SteamMatchReference {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SteamMatchReference")
            .field("sharing_code", &"[REDACTED]")
            .field("match_id", &self.match_id)
            .field("outcome_id", &self.outcome_id)
            .field("token", &self.token)
            .finish()
    }
}

impl SteamMatchReference {
    /// Builds the bounded Valve replay URL represented by this match reference.
    ///
    /// # Errors
    ///
    /// Returns an error only if the internally generated URL cannot be parsed.
    pub fn replay_url(&self) -> IntegrationResult<Url> {
        let server = self.match_id % 10 + 131;
        Ok(Url::parse(&format!(
            "http://replay{server}.valve.net/730/{}_{}.dem.bz2",
            self.match_id, self.outcome_id
        ))?)
    }
}

/// Decodes Valve's 25-character base-57 match sharing code.
///
/// # Errors
///
/// Returns an error for malformed prefixes, groups, alphabet characters, or overflow.
pub fn decode_match_sharing_code(value: &str) -> IntegrationResult<SteamMatchReference> {
    if !is_sharing_code(value) {
        return Err(IntegrationError::InvalidInput(
            "match sharing code is invalid".to_owned(),
        ));
    }
    let compact = value
        .strip_prefix("CSGO-")
        .unwrap_or_default()
        .bytes()
        .filter(|byte| *byte != b'-')
        .collect::<Vec<_>>();
    let mut decoded = [0_u8; 18];
    for character in compact.iter().rev() {
        let digit = MATCH_SHARING_ALPHABET
            .iter()
            .position(|candidate| candidate == character)
            .ok_or_else(|| {
                IntegrationError::InvalidInput(
                    "match sharing code contains an unsupported character".to_owned(),
                )
            })?;
        let mut carry = u16::try_from(digit).unwrap_or(u16::MAX);
        for byte in &mut decoded {
            let value = u16::from(*byte) * 57 + carry;
            *byte = u8::try_from(value & 0xff).unwrap_or_default();
            carry = value >> 8;
        }
        if carry != 0 {
            return Err(IntegrationError::InvalidInput(
                "match sharing code exceeds the supported identifier size".to_owned(),
            ));
        }
    }
    Ok(SteamMatchReference {
        sharing_code: value.to_owned(),
        match_id: u64::from_le_bytes(decoded[0..8].try_into().unwrap_or_default()),
        outcome_id: u64::from_le_bytes(decoded[8..16].try_into().unwrap_or_default()),
        token: u16::from_le_bytes(decoded[16..18].try_into().unwrap_or_default()),
    })
}

#[async_trait]
pub trait SteamMatchHistoryPort: Send + Sync {
    async fn history(
        &self,
        request: MatchHistoryRequest,
    ) -> IntegrationResult<Vec<SteamMatchReference>>;
}

#[derive(Debug, Clone)]
pub struct SteamWebClient {
    http: reqwest::Client,
    api_key: SecretString,
    endpoint: Url,
}

impl SteamWebClient {
    /// Creates the Steam HTTP adapter.
    ///
    /// # Errors
    ///
    /// Returns an error if the bounded HTTP client or fixed API URL cannot be created.
    pub fn new(api_key: SecretString) -> IntegrationResult<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            api_key,
            endpoint: Url::parse(
                "https://api.steampowered.com/ICSGOPlayers_730/GetNextMatchSharingCode/v1/",
            )?,
        })
    }
}

#[derive(Debug, Deserialize)]
struct NextCodeResponse {
    result: NextCodeResult,
}

#[derive(Debug, Deserialize)]
struct NextCodeResult {
    nextcode: Option<String>,
}

#[async_trait]
impl SteamMatchHistoryPort for SteamWebClient {
    async fn history(
        &self,
        request: MatchHistoryRequest,
    ) -> IntegrationResult<Vec<SteamMatchReference>> {
        request.validate()?;
        if self.api_key.is_empty() {
            return Err(IntegrationError::NotConfigured {
                integration: "Steam Web API",
                message: "API key is empty".to_owned(),
            });
        }
        let mut known = request.known_code;
        let mut matches = Vec::new();
        for _ in 0..request.maximum_results {
            let response = self
                .http
                .get(self.endpoint.clone())
                .query(&[
                    ("key", self.api_key.expose()),
                    ("steamid", request.steam_id.as_str()),
                    ("steamidkey", request.authentication_code.expose()),
                    ("knowncode", known.as_str()),
                ])
                .send()
                .await?;
            let status = response.status();
            let bytes = response.bytes().await?;
            if bytes.len() > 256 * 1024 {
                return Err(IntegrationError::ResponseLimit(256 * 1024));
            }
            if !status.is_success() {
                return Err(IntegrationError::HttpStatus {
                    status: status.as_u16(),
                    message: String::from_utf8_lossy(&bytes).chars().take(500).collect(),
                });
            }
            let response: NextCodeResponse = serde_json::from_slice(&bytes)?;
            let Some(next) = response
                .result
                .nextcode
                .filter(|code| is_sharing_code(code))
            else {
                break;
            };
            if next == known {
                return Err(IntegrationError::Protocol(
                    "Steam returned a repeated match code".to_owned(),
                ));
            }
            known.clone_from(&next);
            matches.push(decode_match_sharing_code(&next)?);
            if matches.len() < request.maximum_results {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
        Ok(matches)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnconfiguredSteamPort;

#[async_trait]
impl SteamMatchHistoryPort for UnconfiguredSteamPort {
    async fn history(
        &self,
        request: MatchHistoryRequest,
    ) -> IntegrationResult<Vec<SteamMatchReference>> {
        request.validate()?;
        Err(IntegrationError::NotConfigured {
            integration: "Steam match history",
            message: "no Steam history provider is configured".to_owned(),
        })
    }
}

fn usize_limit(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}
