use std::{ffi::OsString, path::PathBuf, sync::Arc};

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;
use vibe_cs_demo::{ParseCancellation, ValidatedDemo, ValidationLimits, validate_demo};
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_integrations::{
    GameLaunchOptions, LaunchCommand, build_cs2_launch_command, discover_paths,
};

use crate::analysis::map_demo_error;

use super::{
    RuntimeIntegrationPort,
    gsi::gsi_config_path_from_executable,
    integration_error, parse_request_uuid,
    playback_cache::{
        ManagedPlaybackSnapshot, PlaybackDataDirectory, playback_cache_io, stage_managed_playback,
    },
    playback_cache_io::verify_managed_playback_mapping,
    playback_tracking::{
        PlaybackLaunchGuard, PlaybackLaunchSignal, PlaybackStopSignal, TrackedPlaybackLaunch,
        TrackedPlaybackState, TrackedPlaybackStop, playback_child_error, spawn_managed_playback,
    },
    responses::{
        DemoPlaybackLaunch, DemoPlaybackPreflight, DemoPlaybackStatus, playback_stopped_response,
        typed_response,
    },
};

pub(super) const MAXIMUM_PLAYBACK_TICK: u64 = 2_147_483_647;

impl RuntimeIntegrationPort {
    pub(super) async fn playback_status(
        &self,
        config: &AppConfig,
    ) -> Result<DemoPlaybackStatus, DomainError> {
        let discovery_config = config.clone();
        let discovered = tokio::task::spawn_blocking(move || discover_paths(&discovery_config))
            .await
            .map_err(|error| {
                DomainError::Internal(format!("game discovery task failed to join: {error}"))
            })?;
        let state = self.gsi.read().await.clone();
        let now = Utc::now();
        let gsi_fresh = state.is_fresh(now, chrono::Duration::seconds(15));
        let gsi_installed = discovered
            .cs2
            .as_deref()
            .and_then(gsi_config_path_from_executable)
            .is_some_and(|path| path.is_file());
        let latest = state.latest.as_ref();
        let provider_is_cs2 = latest
            .and_then(|payload| payload.provider.as_ref())
            .and_then(|provider| provider.appid)
            == Some(730);
        let executable = discovered
            .cs2
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let executable_available = executable.is_some();
        let gsi_ready = executable_available && gsi_installed && gsi_fresh && provider_is_cs2;
        let mut warnings = Vec::new();
        if !executable_available {
            warnings.push("CS2 executable was not found".to_owned());
        }
        if !gsi_installed {
            warnings.push("managed GSI configuration is not installed".to_owned());
        } else if !gsi_fresh {
            warnings.push("no fresh GSI heartbeat is available".to_owned());
        } else if !provider_is_cs2 {
            warnings.push("the latest GSI heartbeat does not identify CS2".to_owned());
        }
        Ok(DemoPlaybackStatus {
            executable_available,
            executable,
            gsi_installed,
            gsi_fresh,
            gsi_sequence: state.sequence,
            gsi_received_at: state.received_at,
            map_name: latest
                .and_then(|payload| payload.map.as_ref())
                .and_then(|map| map.name.clone()),
            map_phase: latest
                .and_then(|payload| payload.map.as_ref())
                .and_then(|map| map.phase.clone()),
            player_name: latest
                .and_then(|payload| payload.player.as_ref())
                .and_then(|player| player.name.clone()),
            player_activity: latest
                .and_then(|payload| payload.player.as_ref())
                .and_then(|player| player.activity.clone()),
            ready_to_launch: executable_available,
            gsi_ready,
            warnings,
        })
    }

    pub(super) async fn playback_preflight(
        &self,
        config: &AppConfig,
        request: &Value,
    ) -> Result<(ValidatedDemo, DemoPlaybackPreflight), DomainError> {
        let preflight_config = config.clone();
        let preflight_request = request.clone();
        let (command, validated) = tokio::task::spawn_blocking(move || {
            let command = build_playback_command(&preflight_config, &preflight_request)?;
            let demo_path = command
                .args
                .windows(2)
                .find(|pair| pair.first().is_some_and(|argument| argument == "+playdemo"))
                .and_then(|pair| pair.get(1))
                .map(PathBuf::from)
                .ok_or_else(|| {
                    DomainError::Internal("playback command omitted demo path".to_owned())
                })?;
            let validated = validate_demo(
                demo_path,
                ValidationLimits::default(),
                &ParseCancellation::default(),
            )
            .map_err(map_demo_error)?;
            validate_expected_demo_hash(&preflight_request, &validated)?;
            Ok::<_, DomainError>((command, validated))
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("demo preflight task failed to join: {error}"))
        })??;

        let status = self.playback_status(config).await?;
        let mut warnings = status.warnings.clone();
        if !status.gsi_ready {
            warnings.push(
                "launch is available, but recording controls cannot be verified until GSI is fresh"
                    .to_owned(),
            );
        }
        let arguments = command
            .args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let response = DemoPlaybackPreflight {
            ready: true,
            executable: command.program.to_string_lossy().into_owned(),
            demo_path: validated.path.to_string_lossy().into_owned(),
            launch_path: validated.path.to_string_lossy().into_owned(),
            demo_size: validated.size,
            demo_sha256: validated.sha256.clone(),
            arguments,
            managed_copy: false,
            status,
            warnings,
        };
        Ok((validated, response))
    }

    async fn managed_playback_copy(
        &self,
        validated: &ValidatedDemo,
    ) -> Result<ManagedPlaybackSnapshot, DomainError> {
        let data_directory = Arc::clone(&self.playback_data_dir);
        let validated = validated.clone();
        tokio::task::spawn_blocking(move || match data_directory.as_ref() {
            PlaybackDataDirectory::Open(directory) => stage_managed_playback(directory, &validated),
            PlaybackDataDirectory::Unavailable(reason) => Err(DomainError::DependencyUnavailable(
                format!("managed playback data directory is unavailable: {reason}"),
            )),
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("managed playback copy task failed: {error}"))
        })?
    }

    fn retain_playback_guard(&self, session_token: Uuid, snapshot: ManagedPlaybackSnapshot) {
        self.playback_guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                session_token,
                PlaybackLaunchGuard {
                    _directory: snapshot.directory,
                    _file: snapshot.file,
                },
            );
    }

    pub(super) async fn play_demo(
        &self,
        config: &AppConfig,
        request: &Value,
    ) -> Result<Value, DomainError> {
        let session_token = parse_request_uuid(request, "session_token")?;
        let tracked_launch =
            TrackedPlaybackLaunch::reserve(Arc::clone(&self.tracked_playback), session_token)?;
        let (validated, mut preflight) = self.playback_preflight(config, request).await?;
        tracked_launch.ensure_not_cancelled()?;
        let managed = self.managed_playback_copy(&validated).await?;
        tracked_launch.ensure_not_cancelled()?;
        let launch_path = managed.path.clone();
        let mut launch_request = request.clone();
        let launch_object = launch_request.as_object_mut().ok_or_else(|| {
            DomainError::InvalidInput("demo playback request must be an object".to_owned())
        })?;
        launch_object.insert(
            "path".to_owned(),
            Value::String(launch_path.to_string_lossy().into_owned()),
        );
        launch_object.insert(
            "expected_sha256".to_owned(),
            Value::String(validated.sha256.clone()),
        );
        let launch_config = config.clone();
        let command = tokio::task::spawn_blocking(move || {
            build_playback_command(&launch_config, &launch_request)
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("managed playback task failed to join: {error}"))
        })??;
        tracked_launch.ensure_not_cancelled()?;
        let verification_path = launch_path.clone();
        let verification_directory = managed
            .directory
            .try_clone()
            .map_err(|error| playback_cache_io("clone playback cache capability", &error))?;
        let verification_file = managed
            .file
            .try_clone()
            .map_err(|error| playback_cache_io("clone managed playback guard", &error))?;
        tokio::task::spawn_blocking(move || {
            verify_managed_playback_mapping(
                &verification_directory,
                &verification_file,
                &verification_path,
            )
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!(
                "managed playback verification task failed: {error}"
            ))
        })??;
        tracked_launch.ensure_not_cancelled()?;
        // The preflight described the demo where it was found; the launch runs a
        // staged copy with its own argument list. Three fields, assigned — the
        // `as_object_mut()` this replaces returned an `Option`, so a preflight
        // that was somehow not an object skipped all three in silence and the
        // response claimed an unmanaged launch of the original path.
        preflight.launch_path = launch_path.to_string_lossy().into_owned();
        preflight.managed_copy = true;
        preflight.arguments = command
            .args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let child = spawn_managed_playback(&command)?;
        self.retain_playback_guard(session_token, managed);
        let (process_id, cancelled_after_spawn) = match tracked_launch.activate(child) {
            Ok(activated) => activated,
            Err(error) => {
                self.playback_guards
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&session_token);
                return Err(error);
            }
        };
        if cancelled_after_spawn {
            self.stop_demo(request).await?;
            return Err(DomainError::Conflict(
                "managed playback launch was cancelled while the process started".to_owned(),
            ));
        }
        typed_response(DemoPlaybackLaunch {
            started: true,
            process_id,
            // Echoed only when the caller sent a string. It used to be forwarded
            // as whatever `Value` arrived, so a number or an object would have
            // been reflected back under a key the TypeScript calls an id.
            demo_id: request
                .get("demo_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            preflight,
        })
    }

    pub(super) async fn stop_demo(&self, request: &Value) -> Result<Value, DomainError> {
        enum PendingTransaction {
            Launch(Arc<PlaybackLaunchSignal>),
            Stop(Arc<PlaybackStopSignal>),
        }

        let session_token = parse_request_uuid(request, "session_token")?;
        loop {
            let pending = {
                let tracked = self
                    .tracked_playback
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match &*tracked {
                    TrackedPlaybackState::Stopped { token, process_id }
                        if *token == session_token =>
                    {
                        return Ok(playback_stopped_response(Some(*process_id), true, false));
                    }
                    TrackedPlaybackState::Idle | TrackedPlaybackState::Stopped { .. } => {
                        return Ok(playback_stopped_response(None, true, false));
                    }
                    TrackedPlaybackState::Launching { token, signal }
                        if *token == session_token =>
                    {
                        signal.cancel();
                        Some(PendingTransaction::Launch(Arc::clone(signal)))
                    }
                    TrackedPlaybackState::Stopping { token, signal, .. }
                        if *token == session_token =>
                    {
                        Some(PendingTransaction::Stop(Arc::clone(signal)))
                    }
                    TrackedPlaybackState::Launching { .. }
                    | TrackedPlaybackState::Active { .. }
                    | TrackedPlaybackState::Stopping { .. } => None,
                }
            };
            match pending {
                Some(PendingTransaction::Launch(signal)) => signal.wait().await,
                Some(PendingTransaction::Stop(signal)) => signal.wait().await,
                None => break,
            }
        }

        let mut stop =
            TrackedPlaybackStop::begin(Arc::clone(&self.tracked_playback), session_token)?;
        let process_id = stop.process_id;
        let (already_stopped, forced_process_stop) = if stop
            .child_mut()
            .try_wait()
            .map_err(|error| playback_child_error("inspect", process_id, &error))?
            .is_some()
        {
            (true, false)
        } else {
            stop.child_mut()
                .kill()
                .await
                .map_err(|error| playback_child_error("terminate", process_id, &error))?;
            (false, true)
        };
        stop.complete();
        self.playback_guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&session_token);
        Ok(playback_stopped_response(
            Some(process_id),
            already_stopped,
            forced_process_stop,
        ))
    }
}

pub(super) fn build_playback_command(
    config: &AppConfig,
    request: &Value,
) -> Result<LaunchCommand, DomainError> {
    let paths = discover_paths(config);
    let executable = paths.cs2.ok_or_else(|| {
        DomainError::DependencyUnavailable("CS2 executable was not found".to_owned())
    })?;
    let steam_executable = paths.steam.ok_or_else(|| {
        DomainError::DependencyUnavailable("Steam executable was not found".to_owned())
    })?;
    let requested_path = request
        .get("path")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| DomainError::InvalidInput("demo path is required".to_owned()))?;
    let path = PathBuf::from(requested_path);
    if !path.is_absolute() {
        return Err(DomainError::InvalidInput(
            "demo path must be absolute".to_owned(),
        ));
    }
    let canonical_path = dunce::canonicalize(&path).map_err(|error| {
        DomainError::DependencyUnavailable(format!(
            "demo file is unavailable at {}: {error}",
            dunce::simplified(&path).display()
        ))
    })?;
    let mut command = build_cs2_launch_command(
        &executable,
        &steam_executable,
        &canonical_path,
        GameLaunchOptions {
            skip_intro: true,
            ..GameLaunchOptions::default()
        },
    )
    .map_err(integration_error)?;

    if let Some(start_tick) = request.get("start_tick").and_then(Value::as_u64) {
        if start_tick > MAXIMUM_PLAYBACK_TICK {
            return Err(DomainError::InvalidInput(format!(
                "demo start tick must not exceed {MAXIMUM_PLAYBACK_TICK}"
            )));
        }
        command.args.push(OsString::from("+demo_gototick"));
        command.args.push(OsString::from(start_tick.to_string()));
    }
    if let Some(player) = request.get("player").and_then(Value::as_str) {
        validate_playback_player(player)?;
        command.args.push(OsString::from("+spec_player"));
        command.args.push(OsString::from(player));
    }
    if let Some(timescale) = request.get("timescale").and_then(Value::as_f64) {
        if !timescale.is_finite() || !(0.1..=8.0).contains(&timescale) {
            return Err(DomainError::InvalidInput(
                "demo timescale must be between 0.1 and 8.0".to_owned(),
            ));
        }
        command.args.push(OsString::from("+demo_timescale"));
        command.args.push(OsString::from(timescale.to_string()));
    }
    Ok(command)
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
    request: &Value,
    validated: &ValidatedDemo,
) -> Result<(), DomainError> {
    let Some(expected) = request
        .get("expected_sha256")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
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
