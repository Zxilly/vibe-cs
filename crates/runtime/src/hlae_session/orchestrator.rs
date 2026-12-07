use std::{fmt, sync::Arc};

use vibe_cs_hlae::{
    CaptureTickContract, HlaeBridgeControlMessage, HlaeError, HlaeHostEvent,
    HlaeSessionProtocolError, HlaeSessionState,
};
use vibe_cs_platform_windows::PlatformError;

use crate::{RecordingProgressSink, recording_progress::recording_progress_channel};

#[cfg(test)]
use super::backends::TestHlaeSteamClientReadiness;
use super::{
    backends::{
        HlaeSessionDiskPreflight, HlaeSessionEncoder, HlaeSessionProcess,
        HlaeSessionProcessLauncher, HlaeSteamClientReadiness, SystemHlaeSessionDiskPreflight,
        SystemHlaeSessionEncoder, SystemHlaeSessionProcessLauncher, SystemHlaeSteamClientReadiness,
    },
    cleanup::{cleanup_failed_session, publish_staged_output, remove_owned_output},
    drive::{apply_session_host_event, terminal_session_error},
    prepare::{cleanup_persistent_session_files, combine_persistent_finish, combine_start_cleanup},
    types::{
        CompletedHlaeSession, ConnectedHlaeSession, RuntimeHlaeCaptureProgram,
        RuntimeHlaePersistentSession, RuntimeHlaeSessionError, RuntimeHlaeSessionEvidence,
        RuntimeHlaeSessionRequest,
    },
    validation::{
        capture_program_view, claim_managed_job, validate_compiled_capture_contract,
        validate_declared_capture_contract, validate_request_basics, validate_request_mode,
    },
};

/// Owns the real HLAE listener, process tree, protocol, take finalizer, and
/// native Windows encoder used by a managed session.
pub struct RuntimeHlaeSessionOrchestrator {
    pub(super) process_launcher: Arc<dyn HlaeSessionProcessLauncher>,
    pub(super) encoder: Arc<dyn HlaeSessionEncoder>,
    pub(super) disk_preflight: Arc<dyn HlaeSessionDiskPreflight>,
    pub(super) steam_client: Arc<dyn HlaeSteamClientReadiness>,
}

impl fmt::Debug for RuntimeHlaeSessionOrchestrator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeHlaeSessionOrchestrator")
            .finish_non_exhaustive()
    }
}

impl Default for RuntimeHlaeSessionOrchestrator {
    fn default() -> Self {
        Self {
            process_launcher: Arc::new(SystemHlaeSessionProcessLauncher),
            encoder: Arc::new(SystemHlaeSessionEncoder),
            disk_preflight: Arc::new(SystemHlaeSessionDiskPreflight),
            steam_client: Arc::new(SystemHlaeSteamClientReadiness),
        }
    }
}

impl RuntimeHlaeSessionOrchestrator {
    /// Runs one managed offline capture and publishes a verified MP4 only after
    /// the authenticated session reaches finalization.
    ///
    /// # Errors
    ///
    /// Returns a fail-closed error before creating the job for an invalid
    /// request, or after cleaning artifacts created by a failed session.
    pub async fn run(
        &self,
        request: RuntimeHlaeSessionRequest,
    ) -> Result<RuntimeHlaeSessionEvidence, RuntimeHlaeSessionError> {
        let (progress, receiver) = recording_progress_channel();
        drop(receiver);
        self.run_with_progress(request, progress).await
    }

    /// Runs one managed capture while publishing bounded, verified pipeline
    /// milestones through a non-blocking sink.
    ///
    /// # Errors
    ///
    /// Returns the same fail-closed validation, launch, protocol, encoding, or
    /// cleanup error as [`Self::run`].
    pub async fn run_with_progress(
        &self,
        request: RuntimeHlaeSessionRequest,
        progress: RecordingProgressSink,
    ) -> Result<RuntimeHlaeSessionEvidence, RuntimeHlaeSessionError> {
        if matches!(
            &request.capture_program,
            RuntimeHlaeCaptureProgram::PlayerPov(_)
        ) {
            let output = request.output_mp4.clone();
            let (session, evidence) = self
                .begin_persistent_with_progress(request, progress)
                .await?;
            if let Err(primary) = self.finish_persistent(session).await {
                return match remove_owned_output(&output) {
                    Ok(()) => Err(primary),
                    Err(cleanup) => Err(RuntimeHlaeSessionError::Cleanup {
                        primary: primary.to_string(),
                        cleanup: cleanup.to_string(),
                    }),
                };
            }
            return Ok(evidence);
        }
        if request.cancellation.is_cancelled() {
            return Err(PlatformError::Cancelled { process_id: None }.into());
        }
        validate_request_mode(&request)?;
        validate_request_basics(&request)?;
        validate_declared_capture_contract(&request)?;
        claim_managed_job(&request)?;

        let result = async {
            let program = capture_program_view(&request)?;
            validate_compiled_capture_contract(&request, &program)?;
            self.run_claimed(&request, program, &progress).await
        }
        .await;
        if let Err(primary) = result {
            return match cleanup_failed_session(&request).await {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(RuntimeHlaeSessionError::Cleanup {
                    primary: primary.to_string(),
                    cleanup: cleanup.to_string(),
                }),
            };
        }
        result
    }

    /// Opens one authenticated POV session, publishes its first verified Take,
    /// and retains the process/socket/state machine for typed subsequent Takes.
    ///
    /// # Errors
    ///
    /// Returns the same fail-closed validation, launch, protocol, encoding, or
    /// cleanup errors as [`Self::run_with_progress`].
    pub async fn begin_persistent_with_progress(
        &self,
        request: RuntimeHlaeSessionRequest,
        progress: RecordingProgressSink,
    ) -> Result<(RuntimeHlaePersistentSession, RuntimeHlaeSessionEvidence), RuntimeHlaeSessionError>
    {
        if request.cancellation.is_cancelled() {
            return Err(PlatformError::Cancelled { process_id: None }.into());
        }
        validate_request_mode(&request)?;
        validate_request_basics(&request)?;
        validate_declared_capture_contract(&request)?;
        claim_managed_job(&request)?;
        let result = async {
            let program = capture_program_view(&request)?;
            validate_compiled_capture_contract(&request, &program)?;
            if program.persistent_pov_commands.is_none() {
                return Err(HlaeError::InvalidPlan(
                    "persistent HLAE session requires a player-POV capture program".to_owned(),
                )
                .into());
            }
            self.start_claimed(&request, program, &progress).await
        }
        .await;
        let (process, mut completed) = match result {
            Ok(value) => value,
            Err(primary) => {
                return match cleanup_failed_session(&request).await {
                    Ok(()) => Err(primary),
                    Err(cleanup) => Err(RuntimeHlaeSessionError::Cleanup {
                        primary: primary.to_string(),
                        cleanup: cleanup.to_string(),
                    }),
                };
            }
        };
        if let Err(primary) = publish_staged_output(
            &request.managed_job_root,
            &completed.evidence.mp4_summary.output_path,
            &request.output_mp4,
            &request.cancellation,
        ) {
            let close = process.close();
            let cleanup = cleanup_failed_session(&request).await;
            return Err(combine_start_cleanup(primary, close, cleanup));
        }
        completed
            .evidence
            .mp4_summary
            .output_path
            .clone_from(&request.output_mp4);
        let CompletedHlaeSession {
            evidence,
            take_directory,
            managed_config_contents,
            machine,
            connection,
            token,
            manifest_path,
            disk_space,
            capture,
            tick_rate,
            demo_path,
            verified_total_ticks,
            persistent_commands,
            protocol_origin,
            loader_exit_seen,
        } = completed;
        let persistent_commands = persistent_commands.ok_or_else(|| {
            RuntimeHlaeSessionError::from(HlaeError::InvalidPlan(
                "verified POV session lost its persistent command contract".to_owned(),
            ))
        })?;
        let session = RuntimeHlaePersistentSession {
            job_id: request.job_id,
            session_root: request.managed_job_root.clone(),
            connected: ConnectedHlaeSession {
                session_root: request.managed_job_root.clone(),
                machine,
                connection,
                token,
                manifest_path,
                disk_space,
                capture,
                tick_rate,
                protocol_origin,
                loader_exit_seen,
            },
            process: Some(process),
            loader_process_id: evidence.loader_process_id,
            game_process_id: evidence.game_process_id,
            demo_path,
            verified_total_ticks,
            persistent_commands,
            launch_inputs: request.launch_inputs,
            managed_config_contents,
            timeouts: request.timeouts,
            cancellation: request.cancellation,
            control_sequence: 1,
            next_take_index: request.take_index.saturating_add(1),
            last_take_directory: take_directory,
            last_published_output: request.output_mp4,
        };
        Ok((session, evidence))
    }

    /// Advances one authenticated POV session to its next immutable Take and
    /// publishes the verified MP4 without launching another process.
    ///
    /// # Errors
    ///
    /// Rejects changed job/session/capture facts, a missing database-ACK
    /// sequence, invalid typed controls, or any capture/encode failure.
    pub async fn capture_next_persistent_with_progress(
        &self,
        session: &mut RuntimeHlaePersistentSession,
        request: RuntimeHlaeSessionRequest,
        progress: RecordingProgressSink,
    ) -> Result<RuntimeHlaeSessionEvidence, RuntimeHlaeSessionError> {
        if request.job_id != session.job_id
            || request.take_index != session.next_take_index
            || request.managed_job_root != session.session_root
            || request.launch_inputs != session.launch_inputs
            || request.verified_total_ticks != session.verified_total_ticks
            || request.timeouts != session.timeouts
        {
            return Err(HlaeError::InvalidPlan(
                "persistent HLAE Take changed its immutable session binding".to_owned(),
            )
            .into());
        }
        if request.cancellation.is_cancelled()
            || !request.output_mp4.is_absolute()
            || request.output_mp4.exists()
            || request
                .output_mp4
                .parent()
                .is_none_or(|parent| !parent.is_dir())
        {
            return Err(HlaeError::InvalidPlan(
                "persistent HLAE Take has an invalid output or cancellation state".to_owned(),
            )
            .into());
        }
        validate_request_mode(&request)?;
        validate_declared_capture_contract(&request)?;
        let program = capture_program_view(&request)?;
        if program.demo_path != session.demo_path
            || program.output_directory != session.session_root.join("capture")
            || program.capture != session.connected.capture
            || program.persistent_pov_commands.as_ref() != Some(&session.persistent_commands)
        {
            return Err(HlaeError::InvalidPlan(
                "persistent HLAE Take changed its POV program or capture root".to_owned(),
            )
            .into());
        }
        let ticks = CaptureTickContract::try_new(
            session.verified_total_ticks,
            program.seek_tick,
            program.first_tick,
            program.last_tick,
            request.max_start_overshoot_ticks,
            request.max_end_overshoot_ticks,
        )?;
        apply_session_host_event(
            &mut session.connected.machine,
            "advance_take",
            HlaeHostEvent::AdvanceTake {
                ticks,
                observer: program.observer,
            },
        )?;
        let take_index = u32::try_from(request.take_index)
            .map_err(|_| HlaeSessionProtocolError::InvalidControlEnvelope)?;
        let advance = HlaeBridgeControlMessage::advance_take(
            &session.connected.token,
            session.control_sequence,
            take_index,
            ticks,
            program.observer,
        )?;
        session
            .connected
            .connection
            .send_control(
                &advance,
                request.timeouts.bridge_receive,
                &request.cancellation,
            )
            .await?;
        session.control_sequence += 1;
        let process = session.process.as_deref().ok_or_else(|| {
            RuntimeHlaeSessionError::from(HlaeError::InvalidPlan(
                "persistent HLAE process is unavailable".to_owned(),
            ))
        })?;
        let (mut evidence, take_directory) = self
            .drive_connected_take(
                &request,
                &mut session.connected,
                process,
                session.loader_process_id,
                session.game_process_id,
                &progress,
            )
            .await?;
        publish_staged_output(
            &session.session_root,
            &evidence.mp4_summary.output_path,
            &request.output_mp4,
            &request.cancellation,
        )?;
        evidence
            .mp4_summary
            .output_path
            .clone_from(&request.output_mp4);
        session.next_take_index += 1;
        session.last_take_directory = take_directory;
        session.last_published_output = request.output_mp4;
        session.cancellation = request.cancellation;
        Ok(evidence)
    }

    /// Sends the typed terminal control, closes the one retained process tree,
    /// restores the snapshotted user configuration, and removes raw takes.
    ///
    /// # Errors
    ///
    /// Returns a fail-closed protocol, process, or cleanup error. Published MP4
    /// files remain outside the disposable session root.
    pub async fn finish_persistent(
        &self,
        mut session: RuntimeHlaePersistentSession,
    ) -> Result<(), RuntimeHlaeSessionError> {
        let finish_result = async {
            let finish = HlaeBridgeControlMessage::finish_session(
                &session.connected.token,
                session.control_sequence,
            )?;
            session
                .connected
                .connection
                .send_control(
                    &finish,
                    session.timeouts.bridge_receive,
                    &session.cancellation,
                )
                .await?;
            apply_session_host_event(
                &mut session.connected.machine,
                "persistent_finish",
                HlaeHostEvent::FinalizationCompleted,
            )?;
            if session.connected.machine.state() != HlaeSessionState::Completed {
                return Err(terminal_session_error(&session.connected.machine));
            }
            Ok(())
        }
        .await;
        let close_result = session
            .process
            .take()
            .map_or(Ok(()), HlaeSessionProcess::close);
        let cleanup_result = cleanup_persistent_session_files(&session);
        combine_persistent_finish(finish_result, close_result, cleanup_result)
    }

    /// Closes a failed/cancelled persistent process without sending another
    /// protocol control, then removes only its disposable raw/config state.
    /// Published prefix MP4 files remain untouched.
    ///
    /// # Errors
    ///
    /// Returns a process-close or managed-session cleanup error after making a
    /// bounded attempt at both operations.
    pub fn abort_persistent(
        &self,
        mut session: RuntimeHlaePersistentSession,
    ) -> Result<(), RuntimeHlaeSessionError> {
        let close_result = session
            .process
            .take()
            .map_or(Ok(()), HlaeSessionProcess::close);
        let cleanup_result = cleanup_persistent_session_files(&session);
        combine_persistent_finish(Ok(()), close_result, cleanup_result)
    }

    #[cfg(test)]
    pub(super) fn with_backends(
        process_launcher: Arc<dyn HlaeSessionProcessLauncher>,
        encoder: Arc<dyn HlaeSessionEncoder>,
        disk_preflight: Arc<dyn HlaeSessionDiskPreflight>,
    ) -> Self {
        Self {
            process_launcher,
            encoder,
            disk_preflight,
            steam_client: Arc::new(TestHlaeSteamClientReadiness),
        }
    }

    #[cfg(test)]
    pub(super) fn with_all_backends(
        process_launcher: Arc<dyn HlaeSessionProcessLauncher>,
        encoder: Arc<dyn HlaeSessionEncoder>,
        disk_preflight: Arc<dyn HlaeSessionDiskPreflight>,
        steam_client: Arc<dyn HlaeSteamClientReadiness>,
    ) -> Self {
        Self {
            process_launcher,
            encoder,
            disk_preflight,
            steam_client,
        }
    }
}
