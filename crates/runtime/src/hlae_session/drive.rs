use std::{path::PathBuf, sync::Arc};

use vibe_cs_hlae::{
    HlaeError, HlaeHostEvent, HlaeSessionMachine, HlaeSessionState, HlaeTakeExpectation,
    hlae_frame_count_bounds,
};
use vibe_cs_platform_windows::{PlatformError, ProcessCancellation};

use crate::{
    HlaeTakeMp4EncodeRequest, RecordingProgressSink, RecordingStage, wait_for_stable_hlae_take,
};

use super::{
    HLAE_ENCODED_OUTPUT_FILE, HLAE_PARTIAL_OUTPUT_FILE,
    backends::HlaeSessionProcess,
    cleanup::{remove_completed_encode_output, remove_owned_output},
    orchestrator::RuntimeHlaeSessionOrchestrator,
    types::{
        CompletedHlaeSession, ConnectedHlaeSession, PreparedHlaeSession, RuntimeHlaeSessionError,
        RuntimeHlaeSessionEvidence, RuntimeHlaeSessionRequest,
    },
};

impl RuntimeHlaeSessionOrchestrator {
    pub(super) async fn drive_authenticated_session(
        &self,
        request: &RuntimeHlaeSessionRequest,
        mut prepared: PreparedHlaeSession,
        process: &dyn HlaeSessionProcess,
        loader_process_id: u32,
        game_process_id: u32,
        progress: &RecordingProgressSink,
    ) -> Result<CompletedHlaeSession, RuntimeHlaeSessionError> {
        let accept = prepared.listener.accept(
            game_process_id,
            request.timeouts.bridge_accept,
            &request.cancellation,
        );
        let loader_wait = process.wait_loader(&request.cancellation);
        tokio::pin!(accept);
        tokio::pin!(loader_wait);
        let mut loader_exit_seen = false;
        let connection = loop {
            tokio::select! {
                biased;
                exited = &mut loader_wait, if !loader_exit_seen => {
                    apply_loader_exit(&mut prepared.machine, exited?)?;
                    loader_exit_seen = true;
                }
                accepted = &mut accept => break accepted?,
            }
        };
        apply_session_host_event(
            &mut prepared.machine,
            "game_hook_authenticated",
            HlaeHostEvent::GameHookAuthenticated { game_process_id },
        )?;

        let token = prepared.bridge_context.token.clone();
        let managed_config_contents = prepared.managed_config_contents;
        let demo_path = prepared.demo_path;
        let verified_total_ticks = prepared.verified_total_ticks;
        let persistent_commands = prepared.persistent_commands;
        let mut connected = ConnectedHlaeSession {
            session_root: request.managed_job_root.clone(),
            machine: prepared.machine,
            connection,
            token,
            manifest_path: prepared.manifest_path,
            disk_space: prepared.disk_space,
            capture: prepared.capture,
            tick_rate: prepared.tick_rate,
            protocol_origin: tokio::time::Instant::now(),
            loader_exit_seen,
        };
        let (evidence, take_directory) = self
            .drive_connected_take(
                request,
                &mut connected,
                process,
                loader_process_id,
                game_process_id,
                progress,
            )
            .await?;
        Ok(CompletedHlaeSession {
            evidence,
            take_directory,
            managed_config_contents,
            machine: connected.machine,
            connection: connected.connection,
            token: connected.token,
            manifest_path: connected.manifest_path,
            disk_space: connected.disk_space,
            capture: connected.capture,
            tick_rate: connected.tick_rate,
            demo_path,
            verified_total_ticks,
            persistent_commands,
            protocol_origin: connected.protocol_origin,
            loader_exit_seen: connected.loader_exit_seen,
        })
    }

    pub(super) async fn drive_connected_take(
        &self,
        request: &RuntimeHlaeSessionRequest,
        connected: &mut ConnectedHlaeSession,
        process: &dyn HlaeSessionProcess,
        loader_process_id: u32,
        game_process_id: u32,
        progress: &RecordingProgressSink,
    ) -> Result<(RuntimeHlaeSessionEvidence, PathBuf), RuntimeHlaeSessionError> {
        let loader_wait = process.wait_loader(&request.cancellation);
        tokio::pin!(loader_wait);
        let mut loader_exit_seen = connected.loader_exit_seen;
        let protocol_started = tokio::time::Instant::now();
        let protocol_deadline = protocol_started + request.timeouts.protocol;
        loop {
            match connected.machine.state() {
                HlaeSessionState::Finalizing => break,
                HlaeSessionState::Completed
                | HlaeSessionState::Failed
                | HlaeSessionState::Cancelled => {
                    return Err(terminal_session_error(&connected.machine));
                }
                _ => {}
            }
            let remaining =
                protocol_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(RuntimeHlaeSessionError::ProtocolTimedOut);
            }
            let receive_timeout = request.timeouts.bridge_receive.min(remaining);
            let receive = connected
                .connection
                .receive(receive_timeout, &request.cancellation);
            tokio::pin!(receive);
            let bytes = loop {
                tokio::select! {
                    biased;
                    exited = &mut loader_wait, if !loader_exit_seen => {
                        apply_loader_exit(&mut connected.machine, exited?)?;
                        loader_exit_seen = true;
                    }
                    received = &mut receive => break received?,
                }
            };
            let received_at_ms =
                u64::try_from(connected.protocol_origin.elapsed().as_millis()).unwrap_or(u64::MAX);
            let state = connected.machine.ingest_bridge(&bytes, received_at_ms)?;
            match state {
                HlaeSessionState::Seeking => progress.report(RecordingStage::Seeking),
                HlaeSessionState::Capturing => progress.report(RecordingStage::Capturing),
                _ => {}
            }
        }
        let observed_capture_span = connected.machine.observed_capture_span().ok_or(
            RuntimeHlaeSessionError::MissingEvidence("observed capture ticks"),
        )?;
        let take_directory = connected
            .machine
            .capture_take_directory()
            .ok_or(RuntimeHlaeSessionError::MissingEvidence(
                "bound HLAE take directory",
            ))?
            .to_path_buf();
        let frame_count_bounds = hlae_frame_count_bounds(
            observed_capture_span.start_tick(),
            observed_capture_span.end_tick(),
            connected.tick_rate,
            connected.capture.fps,
        )?;
        progress.report(RecordingStage::Stabilizing);
        {
            let stable_take = wait_for_stable_hlae_take(
                &connected.session_root,
                &take_directory,
                HlaeTakeExpectation {
                    width: connected.capture.width,
                    height: connected.capture.height,
                    require_audio: connected.capture.record_wav,
                    maximum_frames: frame_count_bounds.maximum,
                },
                request.take_stability,
                &request.cancellation,
            );
            tokio::pin!(stable_take);
            loop {
                tokio::select! {
                    biased;
                    exited = &mut loader_wait, if !loader_exit_seen => {
                        apply_loader_exit(&mut connected.machine, exited?)?;
                        loader_exit_seen = true;
                    }
                    stable = &mut stable_take => {
                        stable?;
                        break;
                    }
                }
            }
        }

        progress.report(RecordingStage::Encoding);
        let staged_output = request.managed_job_root.join(HLAE_ENCODED_OUTPUT_FILE);
        let partial_output = request.managed_job_root.join(HLAE_PARTIAL_OUTPUT_FILE);
        let encode_request = HlaeTakeMp4EncodeRequest {
            managed_output_root: request.managed_job_root.clone(),
            take_directory: take_directory.clone(),
            output_path: staged_output.clone(),
            partial_output_path: partial_output.clone(),
            width: connected.capture.width,
            height: connected.capture.height,
            fps: connected.capture.fps,
            target_bitrate_bps: request.target_bitrate_bps,
            require_audio: connected.capture.record_wav,
            maximum_frames: frame_count_bounds.maximum,
            minimum_frames: if connected.capture.record_wav {
                frame_count_bounds.minimum.saturating_mul(3).div_ceil(4)
            } else {
                frame_count_bounds.minimum
            },
        };
        let encoder = Arc::clone(&self.encoder);
        let encoding_cancel = ProcessCancellation::default();
        let encoding_cancel_for_task = encoding_cancel.clone();
        let mut encode_task = tokio::task::spawn_blocking(move || {
            encoder.encode(&encode_request, &encoding_cancel_for_task)
        });
        let encode_evidence = loop {
            tokio::select! {
                biased;
                exited = &mut loader_wait, if !loader_exit_seen => {
                    let exit_result = exited
                        .map_err(RuntimeHlaeSessionError::from)
                        .and_then(|exit| apply_loader_exit(&mut connected.machine, exit));
                    match exit_result {
                        Ok(()) => loader_exit_seen = true,
                        Err(error) => {
                            encoding_cancel.cancel();
                            if let Err(cleanup) = remove_completed_encode_output(
                                &mut encode_task,
                                request.timeouts.cancellation_grace,
                                &staged_output,
                                &partial_output,
                            ).await {
                                return Err(RuntimeHlaeSessionError::Cleanup {
                                    primary: error.to_string(),
                                    cleanup: cleanup.to_string(),
                                });
                            }
                            return Err(error);
                        }
                    }
                }
                () = request.cancellation.cancelled() => {
                    encoding_cancel.cancel();
                    remove_completed_encode_output(
                        &mut encode_task,
                        request.timeouts.cancellation_grace,
                        &staged_output,
                        &partial_output,
                    ).await?;
                    return Err(PlatformError::Cancelled {
                        process_id: Some(game_process_id),
                    }.into());
                }
                joined = &mut encode_task => {
                    break joined
                        .map_err(|error| RuntimeHlaeSessionError::EncoderTask(error.to_string()))??;
                }
            }
        };
        if encode_evidence.summary.output_path != staged_output {
            remove_owned_output(&staged_output)?;
            return Err(HlaeError::InvalidPlan(
                "native encoder returned an output outside its fixed job-local staging path"
                    .to_owned(),
            )
            .into());
        }
        let observer_evidence = connected.machine.observer_evidence();
        if connected.machine.state() != HlaeSessionState::Finalizing {
            remove_owned_output(&encode_evidence.summary.output_path)?;
            return Err(terminal_session_error(&connected.machine));
        }
        connected.loader_exit_seen = loader_exit_seen;
        Ok((
            RuntimeHlaeSessionEvidence {
                managed_job_root: request.managed_job_root.clone(),
                artifact_manifest: connected.manifest_path.clone(),
                loader_process_id,
                game_process_id,
                observed_capture_span,
                observer_evidence,
                frame_count_bounds,
                disk_space: connected.disk_space,
                mp4_summary: encode_evidence.summary,
                mp4_inspection: encode_evidence.inspection,
            },
            take_directory,
        ))
    }
}

pub(super) fn terminal_session_error(machine: &HlaeSessionMachine) -> RuntimeHlaeSessionError {
    match (machine.state(), machine.failure_reason()) {
        (HlaeSessionState::Failed, Some(reason)) => {
            RuntimeHlaeSessionError::BridgeReported(reason.to_owned())
        }
        (state, _) => RuntimeHlaeSessionError::UnexpectedTerminal(state),
    }
}

pub(super) fn apply_session_host_event(
    machine: &mut HlaeSessionMachine,
    stage: &'static str,
    event: HlaeHostEvent,
) -> Result<HlaeSessionState, RuntimeHlaeSessionError> {
    let before = machine.state();
    machine.apply_host_event(event).map_err(|error| {
        tracing::error!(
            stage,
            ?before,
            ?error,
            "managed HLAE host transition failed"
        );
        RuntimeHlaeSessionError::from(error)
    })
}

fn apply_loader_exit(
    machine: &mut HlaeSessionMachine,
    exit: vibe_cs_platform_windows::ProcessTreeExit,
) -> Result<(), RuntimeHlaeSessionError> {
    let exit_code = i32::from_ne_bytes(exit.exit_code.to_ne_bytes());
    apply_session_host_event(
        machine,
        "loader_exited",
        HlaeHostEvent::LoaderExited { exit_code },
    )?;
    if exit_code != 0 {
        return Err(RuntimeHlaeSessionError::LoaderExited { exit_code });
    }
    Ok(())
}
