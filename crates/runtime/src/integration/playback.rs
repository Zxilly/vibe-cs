use std::{
    ffi::OsString,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use uuid::Uuid;
use vibe_cs_application::{DemoPlaybackLaunch, DemoPlaybackLaunchRequest, DemoPlaybackStop};
use vibe_cs_demo::{ParseCancellation, ValidatedDemo, ValidationLimits, validate_demo};
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_hlae::{
    HlaeDiscoverySource, LaunchResolution, build_hlae_custom_loader_invocation,
    build_hlae_launch_profile, discover_managed_hlae,
};
use vibe_cs_integrations::{discover_active_cs2_user_config, discover_paths};

use crate::{analysis::map_demo_error, hlae_session::snapshot_cs2_user_config};

use super::{
    RuntimeIntegrationPort,
    playback_cache::stage_managed_playback,
    playback_tracking::{
        ActivePlayback, TrackedPlaybackState, playback_child_error, spawn_managed_hlae_playback,
    },
};

pub(super) const MAXIMUM_PLAYBACK_TICK: u64 = 2_147_483_647;

impl RuntimeIntegrationPort {
    pub(super) async fn play_demo_isolated(
        &self,
        config: &AppConfig,
        request: DemoPlaybackLaunchRequest,
    ) -> Result<DemoPlaybackLaunch, DomainError> {
        {
            let mut tracked = self.tracked_playback.lock().await;
            if let TrackedPlaybackState::Active(active) = &mut *tracked {
                let exited = active
                    .child
                    .try_wait()
                    .map_err(|error| playback_child_error("inspect", active.process_id, &error))?
                    .is_some();
                if exited {
                    if let Some(root) = active.isolated_root.take() {
                        let _ = tokio::fs::remove_dir_all(root).await;
                    }
                    *tracked = TrackedPlaybackState::Idle;
                } else {
                    return Err(DomainError::Conflict(
                        "managed demo playback is already running".to_owned(),
                    ));
                }
            }
        }

        let requested_path = request.path.trim().to_owned();
        if requested_path.is_empty() {
            return Err(DomainError::InvalidInput(
                "demo path is required".to_owned(),
            ));
        }
        let demo_path = PathBuf::from(&requested_path);
        if !demo_path.is_absolute() {
            return Err(DomainError::InvalidInput(
                "demo path must be absolute".to_owned(),
            ));
        }
        if let Some(start_tick) = request.start_tick
            && start_tick > MAXIMUM_PLAYBACK_TICK
        {
            return Err(DomainError::InvalidInput(format!(
                "demo start tick must not exceed {MAXIMUM_PLAYBACK_TICK}"
            )));
        }
        if let Some(player) = request.player.as_deref() {
            validate_playback_player(player)?;
        }
        if let Some(timescale) = request.timescale
            && (!timescale.is_finite() || !(0.1..=8.0).contains(&timescale))
        {
            return Err(DomainError::InvalidInput(
                "demo timescale must be between 0.1 and 8.0".to_owned(),
            ));
        }

        let expected_sha256 = request.expected_sha256.clone();
        let validated = tokio::task::spawn_blocking(move || {
            let canonical_path = dunce::canonicalize(&demo_path).map_err(|error| {
                DomainError::DependencyUnavailable(format!(
                    "demo file is unavailable at {}: {error}",
                    dunce::simplified(&demo_path).display()
                ))
            })?;
            let validated = validate_demo(
                canonical_path,
                ValidationLimits::default(),
                &ParseCancellation::default(),
            )
            .map_err(map_demo_error)?;
            validate_expected_demo_hash(expected_sha256.as_deref(), &validated)?;
            Ok::<_, DomainError>(validated)
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("demo validation task failed to join: {error}"))
        })??;

        let staged_demo_path = stage_managed_playback(&self.data_dir, &validated).await?;
        let isolated_root = self
            .data_dir
            .join("playback-sessions")
            .join(request.session_token.to_string());
        let hlae_root = self.hlae_root.clone();
        let launch_config = config.clone();
        let launch_root = isolated_root.clone();
        let start_tick = request.start_tick;
        let player = request.player.clone();
        let timescale = request.timescale;

        let (executable, arguments) = tokio::task::spawn_blocking(move || {
            build_isolated_hlae_playback_invocation(
                &hlae_root,
                &launch_config,
                &launch_root,
                &staged_demo_path,
                start_tick,
                player.as_deref(),
                timescale,
            )
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("managed playback task failed to join: {error}"))
        })??;

        let child = match spawn_managed_hlae_playback(&executable, &arguments) {
            Ok(child) => child,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&isolated_root).await;
                return Err(error);
            }
        };
        let process_id = child.id().ok_or_else(|| {
            DomainError::DependencyUnavailable(
                "managed HLAE demo playback exited before exposing a process ID".to_owned(),
            )
        })?;
        *self.tracked_playback.lock().await =
            TrackedPlaybackState::Active(Box::new(ActivePlayback {
                token: request.session_token,
                process_id,
                child,
                isolated_root: Some(isolated_root),
            }));
        Ok(DemoPlaybackLaunch {
            started: true,
            process_id,
            demo_id: Some(request.demo_id.to_string()),
        })
    }

    pub(super) async fn stop_demo_isolated(
        &self,
        session_token: Uuid,
    ) -> Result<DemoPlaybackStop, DomainError> {
        let mut tracked = self.tracked_playback.lock().await;
        match &mut *tracked {
            TrackedPlaybackState::Stopped { token, process_id } if *token == session_token => {
                Ok(DemoPlaybackStop {
                    stopped: true,
                    process_id: Some(*process_id),
                    already_stopped: true,
                    forced_process_stop: false,
                })
            }
            TrackedPlaybackState::Idle | TrackedPlaybackState::Stopped { .. } => {
                Ok(DemoPlaybackStop {
                    stopped: true,
                    process_id: None,
                    already_stopped: true,
                    forced_process_stop: false,
                })
            }
            TrackedPlaybackState::Active(active) if active.token != session_token => {
                Err(DomainError::Conflict(
                    "a different demo playback session owns the managed game process".to_owned(),
                ))
            }
            TrackedPlaybackState::Active(active) => {
                let process_id = active.process_id;
                let (already_stopped, forced_process_stop) =
                    if active
                        .child
                        .try_wait()
                        .map_err(|error| playback_child_error("inspect", process_id, &error))?
                        .is_some()
                    {
                        (true, false)
                    } else {
                        active.child.kill().await.map_err(|error| {
                            playback_child_error("terminate", process_id, &error)
                        })?;
                        let _ = active.child.wait().await;
                        (false, true)
                    };
                if let Some(root) = active.isolated_root.take() {
                    let _ = tokio::fs::remove_dir_all(root).await;
                }
                *tracked = TrackedPlaybackState::Stopped {
                    token: session_token,
                    process_id,
                };
                Ok(DemoPlaybackStop {
                    stopped: true,
                    process_id: Some(process_id),
                    already_stopped,
                    forced_process_stop,
                })
            }
        }
    }
}

/// Builds an isolated HLAE custom-loader invocation for ad-hoc CS2 demo playback.
///
/// Enforces `-afxDisableSteamStorage` and a dedicated disposable `USRLOCALCSGO`
/// snapshot so CS2 never mutates the user's global Steam configuration.
fn build_isolated_hlae_playback_invocation(
    hlae_root: &Path,
    config: &AppConfig,
    isolated_root: &Path,
    demo_path: &Path,
    start_tick: Option<u64>,
    player: Option<&str>,
    timescale: Option<f64>,
) -> Result<(PathBuf, Vec<OsString>), DomainError> {
    let discovery = discover_managed_hlae(hlae_root);
    let installation = discovery.installation.ok_or_else(|| {
        DomainError::DependencyUnavailable(
            "the bundled HLAE engine is missing or failed integrity verification".to_owned(),
        )
    })?;
    if installation.source != HlaeDiscoverySource::Managed {
        return Err(DomainError::DependencyUnavailable(
            "demo playback requires the integrity-verified app-managed HLAE engine".to_owned(),
        ));
    }
    let paths = discover_paths(config);
    let cs2_executable = paths.cs2.ok_or_else(|| {
        DomainError::DependencyUnavailable("CS2 executable was not found".to_owned())
    })?;
    let steam_executable = paths.steam.ok_or_else(|| {
        DomainError::DependencyUnavailable("Steam executable was not found".to_owned())
    })?;
    let cfg_dir = isolated_root.join("cfg");
    std::fs::create_dir_all(&cfg_dir).map_err(|error| {
        DomainError::DependencyUnavailable(format!(
            "unable to prepare isolated playback config directory {}: {error}",
            cfg_dir.display()
        ))
    })?;
    if let Ok(source_cfg) = discover_active_cs2_user_config(&steam_executable) {
        snapshot_cs2_user_config(&source_cfg, &cfg_dir).map_err(|error| {
            DomainError::DependencyUnavailable(format!(
                "unable to snapshot isolated CS2 user config: {error}"
            ))
        })?;
    }
    let resolution = parse_launch_resolution(&config.recording.resolution);
    let profile = build_hlae_launch_profile(
        &installation,
        &cs2_executable,
        &steam_executable,
        isolated_root,
        resolution,
    )
    .map_err(|error| DomainError::InvalidInput(error.to_string()))?;
    let invocation = build_hlae_custom_loader_invocation(&profile)
        .map_err(|error| DomainError::InvalidInput(error.to_string()))?;
    let mut arguments = invocation.arguments().to_vec();
    let cmdline_index = arguments
        .iter()
        .position(|arg| arg == "-cmdLine")
        .and_then(|idx| idx.checked_add(1))
        .ok_or_else(|| {
            DomainError::Internal("HLAE custom-loader invocation omitted -cmdLine".to_owned())
        })?;
    let mut cmdline = arguments[cmdline_index]
        .to_str()
        .ok_or_else(|| {
            DomainError::InvalidInput("HLAE command line is not valid UTF-8".to_owned())
        })?
        .to_owned();
    let demo_str = demo_path
        .to_str()
        .ok_or_else(|| DomainError::InvalidInput("demo path is not valid UTF-8".to_owned()))?;
    if demo_str.contains(['"', '\0', '\r', '\n']) {
        return Err(DomainError::InvalidInput(
            "demo path contains unsupported characters".to_owned(),
        ));
    }
    let _ = write!(cmdline, " +playdemo \"{demo_str}\"");
    if let Some(tick) = start_tick {
        let _ = write!(cmdline, " +demo_gototick {tick}");
    }
    if let Some(player) = player {
        validate_playback_player(player)?;
        let _ = write!(cmdline, " +spec_player \"{player}\"");
    }
    if let Some(scale) = timescale {
        let _ = write!(cmdline, " +demo_timescale {scale}");
    }
    arguments[cmdline_index] = OsString::from(cmdline);
    Ok((invocation.executable().to_path_buf(), arguments))
}

fn parse_launch_resolution(value: &str) -> LaunchResolution {
    if let Some((w, h)) = value.split_once('x')
        && let (Ok(width), Ok(height)) = (w.parse::<u32>(), h.parse::<u32>())
        && (640..=7680).contains(&width)
        && (360..=4320).contains(&height)
    {
        return LaunchResolution { width, height };
    }
    LaunchResolution {
        width: 1920,
        height: 1080,
    }
}

pub(super) fn validate_playback_player(player: &str) -> Result<(), DomainError> {
    if player.is_empty()
        || player.len() > 128
        || player.trim() != player
        || player
            .chars()
            .any(|character| character.is_control() || matches!(character, '"' | ';' | '\\'))
    {
        return Err(DomainError::InvalidInput(
            "spectator target contains unsupported characters".to_owned(),
        ));
    }
    Ok(())
}

fn validate_expected_demo_hash(
    expected: Option<&str>,
    validated: &ValidatedDemo,
) -> Result<(), DomainError> {
    let Some(expected) = expected.filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(DomainError::InvalidInput(
            "expected demo SHA-256 must contain exactly 64 hexadecimal characters".to_owned(),
        ));
    }
    if !validated.sha256.eq_ignore_ascii_case(expected) {
        return Err(DomainError::Conflict(
            "demo content changed after it was indexed; rescan it before playback".to_owned(),
        ));
    }
    Ok(())
}
