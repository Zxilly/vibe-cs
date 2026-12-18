use std::{fs, path::PathBuf};

use vibe_cs_hlae::{
    CaptureTickContract, HlaeBridgeControlMessage, HlaeError, HlaeHostEvent, HlaeSessionMachine,
    HlaeSessionState, MirvScriptBridgeContract, SessionToken, ValidatedCapturePaths,
    build_hlae_launch_profile, build_hlae_managed_session_invocation,
    compile_hlae_managed_session_bootstrap, compile_mirv_script_bridge,
};
use vibe_cs_platform_windows::{PlatformError, atomic_write_new};

use crate::{RecordingProgressSink, RecordingStage, RuntimeHlaeBridgeListener};

use super::{
    artifacts::{
        ArtifactToPublish, publish_artifacts, publish_manifest, validate_published_artifacts,
    },
    backends::HlaeSessionProcess,
    cleanup::{publish_staged_output, remove_owned_output, remove_successful_capture_tree},
    drive::{apply_session_host_event, terminal_session_error},
    orchestrator::RuntimeHlaeSessionOrchestrator,
    types::{
        CaptureProgramView, CompletedHlaeSession, HlaeBridgeLaunchContext, PreparedHlaeSession,
        RuntimeHlaePersistentSession, RuntimeHlaeSessionError, RuntimeHlaeSessionEvidence,
        RuntimeHlaeSessionRequest,
    },
    user_config::{remove_user_config_snapshot, snapshot_cs2_user_config},
};

impl RuntimeHlaeSessionOrchestrator {
    pub(super) async fn run_claimed(
        &self,
        request: &RuntimeHlaeSessionRequest,
        program: CaptureProgramView,
        progress: &RecordingProgressSink,
    ) -> Result<RuntimeHlaeSessionEvidence, RuntimeHlaeSessionError> {
        let (process, mut completed) = self.start_claimed(request, program, progress).await?;
        let finish_result = async {
            let finish = HlaeBridgeControlMessage::finish_session(&completed.token, 1)?;
            completed
                .connection
                .send_control(
                    &finish,
                    request.timeouts.bridge_receive,
                    &request.cancellation,
                )
                .await?;
            apply_session_host_event(
                &mut completed.machine,
                "single_finish",
                HlaeHostEvent::FinalizationCompleted,
            )?;
            if completed.machine.state() != HlaeSessionState::Completed {
                return Err(terminal_session_error(&completed.machine));
            }
            Ok(())
        }
        .await;
        let close_result = process.close();
        match (finish_result, close_result) {
            (Ok(()), Ok(())) => {
                if request.cancellation.is_cancelled() {
                    remove_owned_output(&completed.evidence.mp4_summary.output_path)?;
                    return Err(PlatformError::Cancelled {
                        process_id: Some(completed.evidence.game_process_id),
                    }
                    .into());
                }
                remove_user_config_snapshot(
                    &request.managed_job_root,
                    &completed.managed_config_contents,
                )?;
                publish_staged_output(
                    &request.managed_job_root,
                    &completed.evidence.mp4_summary.output_path,
                    &request.output_mp4,
                    &request.cancellation,
                )?;
                completed
                    .evidence
                    .mp4_summary
                    .output_path
                    .clone_from(&request.output_mp4);
                if let Err(error) = remove_successful_capture_tree(
                    &request.managed_job_root,
                    &completed.take_directory,
                    &completed.evidence.mp4_summary.output_path,
                ) {
                    remove_owned_output(&completed.evidence.mp4_summary.output_path)?;
                    return Err(error);
                }
                Ok(completed.evidence)
            }
            (Err(primary), Ok(())) => Err(primary),
            (Ok(()), Err(close)) => {
                remove_owned_output(&completed.evidence.mp4_summary.output_path).map_err(
                    |cleanup| RuntimeHlaeSessionError::Cleanup {
                        primary: format!("closing managed HLAE process tree: {close}"),
                        cleanup: cleanup.to_string(),
                    },
                )?;
                Err(close.into())
            }
            (Err(primary), Err(close)) => Err(RuntimeHlaeSessionError::Cleanup {
                primary: primary.to_string(),
                cleanup: format!("closing managed HLAE process tree: {close}"),
            }),
        }
    }

    pub(super) async fn start_claimed(
        &self,
        request: &RuntimeHlaeSessionRequest,
        program: CaptureProgramView,
        progress: &RecordingProgressSink,
    ) -> Result<(Box<dyn HlaeSessionProcess>, CompletedHlaeSession), RuntimeHlaeSessionError> {
        let mut prepared = self.prepare(request, &program).await?;
        apply_session_host_event(
            &mut prepared.machine,
            "preparation_verified",
            HlaeHostEvent::PreparationVerified,
        )?;
        apply_session_host_event(
            &mut prepared.machine,
            "launch_requested",
            HlaeHostEvent::LaunchRequested,
        )?;

        progress.report(RecordingStage::Launching);
        self.steam_client
            .ensure_ready(
                &request.launch_inputs.steam_executable,
                &request.cancellation,
            )
            .await?;
        let process = self
            .process_launcher
            .launch(
                &prepared.invocation,
                &request.launch_inputs.game_executable,
                request.timeouts.game_discovery,
                &request.cancellation,
                &prepared.bridge_context,
            )
            .await?;
        let loader_process_id = process.loader_process_id();
        let game_process_id = process.game_process_id();
        apply_session_host_event(
            &mut prepared.machine,
            "loader_started",
            HlaeHostEvent::LoaderStarted {
                process_id: loader_process_id,
            },
        )?;

        let session_result = self
            .drive_authenticated_session(
                request,
                prepared,
                process.as_ref(),
                loader_process_id,
                game_process_id,
                progress,
            )
            .await;
        match session_result {
            Ok(completed) => Ok((process, completed)),
            Err(primary) => match process.close() {
                Ok(()) => Err(primary),
                Err(close) => Err(RuntimeHlaeSessionError::Cleanup {
                    primary: primary.to_string(),
                    cleanup: format!("closing managed HLAE process tree: {close}"),
                }),
            },
        }
    }

    async fn prepare(
        &self,
        request: &RuntimeHlaeSessionRequest,
        program: &CaptureProgramView,
    ) -> Result<PreparedHlaeSession, RuntimeHlaeSessionError> {
        let listener = RuntimeHlaeBridgeListener::bind().await?;
        let token = SessionToken::generate()?;
        let ticks = CaptureTickContract::try_new(
            request.verified_total_ticks,
            program.seek_tick,
            program.first_tick,
            program.last_tick,
            request.max_start_overshoot_ticks,
            request.max_end_overshoot_ticks,
        )?;
        let paths = ValidatedCapturePaths::verify(
            &program.demo_path,
            &request.managed_job_root,
            &program.output_directory,
        )?;
        let mut bridge_contract = MirvScriptBridgeContract::new(ticks);
        if let super::types::RuntimeHlaeCaptureProgram::Camera(plan) = &request.capture_program {
            bridge_contract = bridge_contract.with_camera_clock(plan);
        }
        if let Some(observer) = program.observer {
            bridge_contract = bridge_contract.with_observer(observer);
        }
        if let Some(commands) = program.persistent_pov_commands.as_ref() {
            bridge_contract = bridge_contract.with_persistent_pov(commands);
        }
        let bridge = compile_mirv_script_bridge(listener.endpoint(), &token, bridge_contract)?;

        let mut artifacts = Vec::with_capacity(program.auxiliary_artifacts.len() + 3);
        artifacts.push(ArtifactToPublish {
            relative_path: PathBuf::from("vibe_cs_commands.xml"),
            bytes: program.command_system.contents.as_bytes().to_vec(),
        });
        for artifact in &program.auxiliary_artifacts {
            let name = artifact.path.file_name().ok_or_else(|| {
                HlaeError::InvalidPlan("camera artifact has no direct-child filename".to_owned())
            })?;
            artifacts.push(ArtifactToPublish {
                relative_path: PathBuf::from(name),
                bytes: artifact.contents.as_bytes().to_vec(),
            });
        }
        artifacts.push(ArtifactToPublish {
            relative_path: PathBuf::from(bridge.file_name()),
            bytes: bridge.source().as_bytes().to_vec(),
        });
        publish_artifacts(&request.managed_job_root, &artifacts)?;

        let cfg_directory = request.managed_job_root.join("cfg");
        fs::create_dir(&cfg_directory).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "creating isolated cfg directory at",
            path: cfg_directory.clone(),
            source,
        })?;
        let user_config_directory = request
            .launch_inputs
            .user_config_directory
            .as_deref()
            .ok_or_else(|| {
                HlaeError::InvalidPlan(
                    "managed HLAE launch has no active Steam user configuration".to_owned(),
                )
            })?;
        snapshot_cs2_user_config(user_config_directory, &cfg_directory)?;
        let command_path = request.managed_job_root.join("vibe_cs_commands.xml");
        let bridge_path = request.managed_job_root.join(bridge.file_name());
        let bootstrap = compile_hlae_managed_session_bootstrap(
            &request.managed_job_root,
            &program.demo_path,
            &command_path,
            &bridge_path,
        )?;
        atomic_write_new(bootstrap.path(), bootstrap.contents().as_bytes())?;
        artifacts.push(ArtifactToPublish {
            relative_path: PathBuf::from(vibe_cs_hlae::HLAE_MANAGED_SESSION_CONFIG_RELATIVE_PATH),
            bytes: bootstrap.contents().as_bytes().to_vec(),
        });

        let manifest_path = publish_manifest(&request.managed_job_root, program.kind, &artifacts)?;
        validate_published_artifacts(&request.managed_job_root, &artifacts)?;

        let profile = build_hlae_launch_profile(
            &request.launch_inputs.installation,
            &request.launch_inputs.game_executable,
            &request.launch_inputs.steam_executable,
            &request.managed_job_root,
            request.launch_inputs.resolution,
        )?;
        let invocation = build_hlae_managed_session_invocation(&profile, &bootstrap)?;
        let disk_space = self
            .disk_preflight
            .preflight(&request.managed_job_root, program.maximum_staging_bytes)?;
        let machine = if let Some(observer) = program.observer {
            HlaeSessionMachine::new_with_observer(token.clone(), paths, ticks, observer)
        } else {
            HlaeSessionMachine::new(token.clone(), paths, ticks)
        };
        let bridge_context = HlaeBridgeLaunchContext {
            endpoint: listener.endpoint().to_owned(),
            token,
            demo_path: program.demo_path.clone(),
            capture_directory: program.output_directory.clone(),
            capture_start_tick: program.first_tick,
            capture_end_tick: program.last_tick,
            seek_target_tick: program.seek_tick,
            verified_total_ticks: request.verified_total_ticks,
            expected_observer_steam_id64: program
                .observer
                .map(|observer| observer.steam_id64().to_string()),
        };
        Ok(PreparedHlaeSession {
            listener,
            invocation,
            machine,
            bridge_context,
            manifest_path,
            disk_space,
            capture: program.capture.clone(),
            tick_rate: program.tick_rate,
            demo_path: program.demo_path.clone(),
            verified_total_ticks: request.verified_total_ticks,
            persistent_commands: program.persistent_pov_commands.clone(),
            managed_config_contents: bootstrap.contents().as_bytes().to_vec(),
        })
    }
}

pub(super) fn combine_start_cleanup(
    primary: RuntimeHlaeSessionError,
    close: Result<(), PlatformError>,
    cleanup: Result<(), RuntimeHlaeSessionError>,
) -> RuntimeHlaeSessionError {
    let mut failures = Vec::new();
    if let Err(error) = close {
        failures.push(format!("closing managed HLAE process tree: {error}"));
    }
    if let Err(error) = cleanup {
        failures.push(error.to_string());
    }
    if failures.is_empty() {
        primary
    } else {
        RuntimeHlaeSessionError::Cleanup {
            primary: primary.to_string(),
            cleanup: failures.join("; "),
        }
    }
}

pub(super) fn cleanup_persistent_session_files(
    session: &RuntimeHlaePersistentSession,
) -> Result<(), RuntimeHlaeSessionError> {
    remove_user_config_snapshot(&session.session_root, &session.managed_config_contents)?;
    remove_successful_capture_tree(
        &session.session_root,
        &session.last_take_directory,
        &session.last_published_output,
    )
}

pub(super) fn combine_persistent_finish(
    finish: Result<(), RuntimeHlaeSessionError>,
    close: Result<(), PlatformError>,
    cleanup: Result<(), RuntimeHlaeSessionError>,
) -> Result<(), RuntimeHlaeSessionError> {
    let mut cleanup_failures = Vec::new();
    let primary = match (finish.err(), close.err()) {
        (Some(primary), Some(close)) => {
            cleanup_failures.push(format!("closing managed HLAE process tree: {close}"));
            Some(primary)
        }
        (Some(primary), None) => Some(primary),
        (None, Some(close)) => Some(close.into()),
        (None, None) => None,
    };
    if let Err(error) = cleanup {
        cleanup_failures.push(error.to_string());
    }
    match (primary, cleanup_failures.is_empty()) {
        (None, true) => Ok(()),
        (Some(error), true) => Err(error),
        (Some(error), false) => Err(RuntimeHlaeSessionError::Cleanup {
            primary: error.to_string(),
            cleanup: cleanup_failures.join("; "),
        }),
        (None, false) => Err(RuntimeHlaeSessionError::Cleanup {
            primary: "persistent HLAE session cleanup failed".to_owned(),
            cleanup: cleanup_failures.join("; "),
        }),
    }
}
