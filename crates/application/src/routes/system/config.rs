use std::path::Path;

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use url::Url;
use vibe_cs_domain::AppConfig;

use crate::{ApiError, ApiJson, ApiResult, AppState};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the settings contract exposes one presence bit per independently stored secret"
)]
#[ts(export)]
pub(super) struct ConfigDto {
    pub(super) theme: String,
    pub(super) update_manifest_url: String,
    pub(super) demo_watch_paths: Vec<String>,
    pub(super) locale: String,
    pub(super) data_dir: String,
    pub(super) cs2_path: String,
    pub(super) steam_path: String,
    pub(super) steam: vibe_cs_domain::SteamConfig,
    pub(super) steam_has_web_api_key: bool,
    pub(super) steam_has_authentication_code: bool,
    pub(super) steam_has_share_code: bool,
    pub(super) llm: vibe_cs_domain::LlmConfig,
    pub(super) llm_has_api_key: bool,
    pub(super) clear_llm_api_key: bool,
    pub(super) recording: vibe_cs_domain::RecordingDefaults,
}

impl From<AppConfig> for ConfigDto {
    fn from(config: AppConfig) -> Self {
        let mut llm = config.llm;
        let llm_has_api_key = !llm.api_key.is_empty();
        llm.api_key.clear();
        let mut steam = config.steam;
        let steam_has_web_api_key = !steam.web_api_key.is_empty();
        let steam_has_authentication_code = !steam.authentication_code.is_empty();
        let steam_has_share_code = !steam.known_share_code.is_empty();
        steam.web_api_key.clear();
        steam.authentication_code.clear();
        steam.known_share_code.clear();
        Self {
            theme: config.theme.clone(),
            update_manifest_url: config.update_manifest_url.clone(),
            demo_watch_paths: config.demo_watch_paths.clone(),
            locale: config.locale,
            data_dir: config.data_dir,
            cs2_path: config.cs2_path,
            steam_path: config.steam_path,
            steam,
            steam_has_web_api_key,
            steam_has_authentication_code,
            steam_has_share_code,
            llm,
            llm_has_api_key,
            clear_llm_api_key: false,
            recording: config.recording,
        }
    }
}

pub(super) async fn get_config(State(state): State<AppState>) -> ApiResult<Json<ConfigDto>> {
    let config = state.storage.get_config().await?.unwrap_or_default();
    Ok(Json(config.into()))
}

pub(super) async fn put_config(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<Value>,
) -> ApiResult<Json<ConfigDto>> {
    let current = state.storage.get_config().await?.unwrap_or_default();
    let input = serde_json::from_value::<ConfigDto>(input)
        .map_err(|error| crate::ApiError::invalid(error.to_string()))?;
    let clear_llm_api_key = input.clear_llm_api_key;
    let mut config = AppConfig {
        locale: input.locale,
        theme: input.theme,
        update_manifest_url: input.update_manifest_url,
        data_dir: input.data_dir,
        demo_watch_paths: input.demo_watch_paths,
        cs2_path: input.cs2_path,
        steam_path: input.steam_path,
        steam: input.steam,
        llm: input.llm,
        recording: input.recording,
    };
    merge_llm_api_key(&current, &mut config, clear_llm_api_key)?;
    if is_secret_placeholder(&config.steam.web_api_key) {
        config
            .steam
            .web_api_key
            .clone_from(&current.steam.web_api_key);
    }
    if is_secret_placeholder(&config.steam.authentication_code) {
        config
            .steam
            .authentication_code
            .clone_from(&current.steam.authentication_code);
    }
    if is_secret_placeholder(&config.steam.known_share_code) {
        config
            .steam
            .known_share_code
            .clone_from(&current.steam.known_share_code);
    }
    validate_config(&config)?;
    let config = state.storage.put_config(config).await?;
    state
        .demo_watch
        .reconfigure(config.demo_watch_paths.clone())
        .await?;
    state.events.publish("config", "updated", None);
    Ok(Json(config.into()))
}

pub(super) fn validate_config(config: &AppConfig) -> ApiResult<()> {
    if !config.update_manifest_url.trim().is_empty() {
        crate::routes::product::validate_configured_manifest_url(&config.update_manifest_url)?;
    }
    if config.demo_watch_paths.len() > 64 {
        return Err(crate::ApiError::invalid(
            "at most 64 demo watch directories may be configured",
        ));
    }
    vibe_cs_domain::validate_llm_provider_parameters(&config.llm.parameters)
        .map_err(crate::ApiError::invalid)?;
    validate_game_path(config)?;
    if config
        .demo_watch_paths
        .iter()
        .any(|path| path.trim().is_empty() || !Path::new(path).is_absolute())
    {
        return Err(crate::ApiError::invalid(
            "demo watch directories must be non-empty absolute paths",
        ));
    }
    let recording = &config.recording;
    if !recording.pre_roll_seconds.is_finite()
        || !(0.0..=15.0).contains(&recording.pre_roll_seconds)
        || !recording.post_roll_seconds.is_finite()
        || !(0.0..=15.0).contains(&recording.post_roll_seconds)
    {
        return Err(crate::ApiError::invalid(
            "recording pre/post-roll must be between 0 and 15 seconds",
        ));
    }
    if !matches!(
        recording.resolution.as_str(),
        "1920x1080" | "2560x1440" | "3840x2160"
    ) {
        return Err(crate::ApiError::invalid(
            "recording resolution is not supported",
        ));
    }
    if !matches!(recording.fps, 30 | 60) {
        return Err(crate::ApiError::invalid(
            "recording frame rate must be 30 or 60 FPS",
        ));
    }
    if !recording.camera_fov.is_finite() || !(60.0..=140.0).contains(&recording.camera_fov) {
        return Err(ApiError::invalid(
            "recording camera FOV must be between 60 and 140",
        ));
    }
    if !recording.viewmodel_fov.is_finite() || !(54.0..=68.0).contains(&recording.viewmodel_fov) {
        return Err(ApiError::invalid(
            "recording viewmodel FOV must be between 54 and 68",
        ));
    }
    // The mutually-exclusive check that used to live here is gone with the two
    // booleans it guarded: `RecordingDefaults.voice` is a three-valued enum and
    // the illegal fourth state cannot be expressed. §10 note 5.
    if !(1..=100).contains(&config.steam.maximum_results) {
        return Err(crate::ApiError::invalid(
            "Steam history result limit must be between 1 and 100",
        ));
    }
    if !config.steam.steam_id.is_empty()
        && (config.steam.steam_id.len() != 17
            || !config
                .steam
                .steam_id
                .chars()
                .all(|character| character.is_ascii_digit()))
    {
        return Err(crate::ApiError::invalid(
            "Steam ID must contain exactly 17 digits",
        ));
    }
    if !config.steam.web_api_key.is_empty()
        && (config.steam.web_api_key.len() != 32
            || !config
                .steam
                .web_api_key
                .chars()
                .all(|character| character.is_ascii_hexdigit()))
    {
        return Err(crate::ApiError::invalid(
            "Steam Web API key must contain exactly 32 hexadecimal characters",
        ));
    }
    if !config.steam.authentication_code.is_empty()
        && !has_alphanumeric_groups(&config.steam.authentication_code, &[4, 5, 4], None)
    {
        return Err(crate::ApiError::invalid(
            "Steam game authentication code must use the XXXX-XXXXX-XXXX format",
        ));
    }
    if !config.steam.known_share_code.is_empty()
        && !is_match_sharing_code(&config.steam.known_share_code)
    {
        return Err(crate::ApiError::invalid(
            "Steam match sharing code must use the CSGO-xxxxx-xxxxx-xxxxx-xxxxx-xxxxx format",
        ));
    }
    Ok(())
}

fn validate_game_path(config: &AppConfig) -> ApiResult<()> {
    if !config.cs2_path.is_empty()
        && (!Path::new(&config.cs2_path).is_absolute()
            || config.cs2_path.trim() != config.cs2_path
            || config.cs2_path.chars().any(char::is_control))
    {
        return Err(ApiError::invalid(
            "CS2 path must be a normalized absolute path",
        ));
    }
    Ok(())
}

fn is_match_sharing_code(value: &str) -> bool {
    const ALPHABET: &str = "ABCDEFGHJKLMNOPQRSTUVWXYZabcdefhijkmnopqrstuvwxyz23456789";
    has_alphanumeric_groups(value, &[4, 5, 5, 5, 5, 5], Some("CSGO"))
        && value.strip_prefix("CSGO-").is_some_and(|code| {
            code.chars()
                .all(|character| character == '-' || ALPHABET.contains(character))
        })
}

fn has_alphanumeric_groups(value: &str, lengths: &[usize], prefix: Option<&str>) -> bool {
    let groups = value.split('-').collect::<Vec<_>>();
    groups.len() == lengths.len()
        && prefix.is_none_or(|prefix| groups.first() == Some(&prefix))
        && groups.iter().zip(lengths).all(|(group, length)| {
            group.len() == *length
                && group
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
}

fn is_secret_placeholder(value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || value == "********"
        || value == "••••••••"
        || value.eq_ignore_ascii_case("<redacted>")
}

fn llm_credential_scope_changed(current: &AppConfig, updated: &AppConfig) -> bool {
    current.llm.provider.trim() != updated.llm.provider.trim()
        || canonical_origin(&current.llm.base_url) != canonical_origin(&updated.llm.base_url)
}

pub(super) fn merge_llm_api_key(
    current: &AppConfig,
    updated: &mut AppConfig,
    clear_requested: bool,
) -> ApiResult<()> {
    if clear_requested {
        updated.llm.api_key.clear();
        return Ok(());
    }
    if !is_secret_placeholder(&updated.llm.api_key) {
        return Ok(());
    }
    if !current.llm.api_key.is_empty() && llm_credential_scope_changed(current, updated) {
        return Err(crate::ApiError::invalid(
            "changing the AI provider or endpoint requires re-entering its API key",
        ));
    }
    updated.llm.api_key.clone_from(&current.llm.api_key);
    Ok(())
}

fn canonical_origin(value: &str) -> Option<String> {
    let url = Url::parse(value.trim()).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let port = url.port_or_known_default()?;
    Some(format!(
        "{}://{host}:{port}",
        url.scheme().to_ascii_lowercase()
    ))
}
