use std::path::{Path, PathBuf};

use axum::{Json, extract::State};
use serde::Serialize;
use ts_rs::TS;
use vibe_cs_domain::{AppConfig, HlaeStatus, ManagedHlaeReleaseStatus};
use vibe_cs_hlae::{
    HlaeBundleLaunchInputs, LaunchResolution, ManagedHlaeRelease, build_hlae_launch_profile,
    verify_managed_hlae_installation,
};
use vibe_cs_integrations::discover_paths;

use crate::{ApiError, ApiResult, AppState};

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub(super) struct ManagedHlaeStatusDto {
    available: bool,
    executable: Option<String>,
    source2_hook: Option<String>,
    source: Option<String>,
    managed_release: ManagedHlaeReleaseStatus,
    messages: Vec<String>,
    cs2_executable: Option<String>,
    launch_profile_ready: bool,
    automatic_launch_enabled: bool,
    safety_boundary: HlaeSafetyBoundaryDto,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct HlaeSafetyBoundaryDto {
    insecure_mode_required: bool,
    vac_servers_prohibited: bool,
    demo_playback_only: bool,
}

impl From<HlaeStatus> for ManagedHlaeStatusDto {
    fn from(status: HlaeStatus) -> Self {
        Self {
            available: status.available,
            executable: status.executable,
            source2_hook: status.source2_hook,
            source: status.source,
            managed_release: status.managed_release,
            messages: status.messages,
            cs2_executable: status.cs2_executable,
            launch_profile_ready: status.launch_profile_ready,
            automatic_launch_enabled: status.automatic_launch_enabled,
            safety_boundary: HlaeSafetyBoundaryDto {
                insecure_mode_required: status.insecure_mode_required,
                vac_servers_prohibited: status.vac_servers_prohibited,
                demo_playback_only: status.demo_playback_only,
            },
        }
    }
}

pub(super) async fn hlae_status(
    State(state): State<AppState>,
) -> ApiResult<Json<ManagedHlaeStatusDto>> {
    Ok(Json(current_hlae_status(&state).await?.into()))
}

pub(in crate::routes) async fn current_hlae_status(state: &AppState) -> ApiResult<HlaeStatus> {
    let config = state.storage.get_config().await?.unwrap_or_default();
    let profile_root = state.data_dir().join("hlae-plans");
    let managed_root = state.hlae_root().clone();
    let status = tokio::task::spawn_blocking(move || {
        let config = config_with_discovered_game_paths(config);
        build_hlae_status(&config, &profile_root, &managed_root)
    })
    .await
    .map_err(|error| {
        ApiError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "hlae_status_failed",
            format!("HLAE status task failed: {error}"),
        )
    })?;
    Ok(status)
}

fn config_with_discovered_game_paths(config: AppConfig) -> AppConfig {
    let paths = discover_paths(&config);
    apply_discovered_game_paths(config, paths)
}

pub(super) fn apply_discovered_game_paths(
    mut config: AppConfig,
    paths: vibe_cs_integrations::DiscoveredPaths,
) -> AppConfig {
    if let Some(path) = paths.cs2 {
        config.cs2_path = dunce::simplified(&path).to_string_lossy().into_owned();
    }
    if let Some(path) = paths.steam {
        config.steam_path = dunce::simplified(&path).to_string_lossy().into_owned();
    }
    config
}

fn resolve_hlae_launch_inputs(
    config: &AppConfig,
    managed_root: &Path,
) -> Option<HlaeBundleLaunchInputs> {
    let installation = verify_managed_hlae_installation(managed_root).ok()?;
    let game_executable = PathBuf::from(&config.cs2_path);
    let steam_executable = discover_paths(config).steam?;
    if !game_executable.is_file()
        || !game_executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cs2.exe"))
    {
        return None;
    }
    Some(HlaeBundleLaunchInputs {
        installation,
        game_executable,
        steam_executable,
        user_config_directory: None,
        resolution: LaunchResolution {
            width: 1920,
            height: 1080,
        },
    })
}

pub(super) fn build_hlae_status(
    config: &AppConfig,
    profile_root: &Path,
    managed_root: &Path,
) -> HlaeStatus {
    let verification = verify_managed_hlae_installation(managed_root);
    let installation = verification.as_ref().ok();
    let cs2 = (!config.cs2_path.trim().is_empty())
        .then(|| Path::new(&config.cs2_path))
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case("cs2.exe"))
        });
    let launch_inputs = resolve_hlae_launch_inputs(config, managed_root);
    let launch_profile_ready = launch_inputs.as_ref().is_some_and(|inputs| {
        build_hlae_launch_profile(
            &inputs.installation,
            &inputs.game_executable,
            &inputs.steam_executable,
            profile_root,
            inputs.resolution,
        )
        .is_ok()
    });
    let automatic_launch_enabled = launch_profile_ready && installation.is_some();
    let mut messages = verification
        .as_ref()
        .err()
        .map(|error| vec![error.to_string()])
        .unwrap_or_default();
    if installation.is_some() && cs2.is_none() {
        messages.push(
            "CS2.exe is required before a typed HLAE launch profile can be prepared".to_owned(),
        );
    }
    messages.push(if automatic_launch_enabled {
        "Recording jobs launch a fresh managed HLAE and CS2 process for offline Demo playback with -insecure; proposal exports remain process-free"
            .to_owned()
    } else {
        "Automatic recording launch requires the integrity-verified bundled HLAE release"
            .to_owned()
    });
    HlaeStatus {
        available: installation.is_some(),
        executable: installation.map(|value| {
            dunce::simplified(&value.executable)
                .to_string_lossy()
                .into_owned()
        }),
        source2_hook: installation.map(|value| {
            dunce::simplified(&value.source2_hook)
                .to_string_lossy()
                .into_owned()
        }),
        source: installation.map(|_| "managed".to_owned()),
        managed_release: ManagedHlaeReleaseStatus {
            version: ManagedHlaeRelease::current().version,
            archive_sha256: ManagedHlaeRelease::current().archive_sha256,
            signing_fingerprint: ManagedHlaeRelease::current().signing_fingerprint,
            prepared: installation.is_some(),
        },
        messages,
        cs2_executable: cs2.map(|path| dunce::simplified(path).to_string_lossy().into_owned()),
        launch_profile_ready,
        automatic_launch_enabled,
        insecure_mode_required: true,
        vac_servers_prohibited: true,
        demo_playback_only: true,
    }
}
