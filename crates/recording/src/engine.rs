mod capture_commands;
#[cfg(test)]
mod tests;
mod validation;

use std::collections::HashSet;

use chrono::Utc;
use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::RecordedClip;
use vibe_cs_platform_windows::{ConsoleCommand, ProcessCancellation, RecoveryStatus};

use self::{
    capture_commands::capture_command_pairs,
    validation::{
        planned_duration, select_process, validate_engine_config, validate_output_directory,
        validate_segment, validate_segment_commands,
    },
};
use crate::{
    CaptureRecorder, EngineConfig, GameController, PlaybackSynchronizer, PreflightReport,
    RecordingError, RecordingResult, RecoveryGate, SegmentPlan, io_error, publish_capture_artifact,
};

#[derive(Debug)]
pub struct RecordingEngine<G, C, S, J> {
    config: EngineConfig,
    game: G,
    capture: C,
    synchronizer: S,
    recovery: J,
}

impl<G, C, S, J> RecordingEngine<G, C, S, J>
where
    G: GameController,
    C: CaptureRecorder,
    S: PlaybackSynchronizer,
    J: RecoveryGate,
{
    #[must_use]
    pub const fn new(
        config: EngineConfig,
        game: G,
        capture: C,
        synchronizer: S,
        recovery: J,
    ) -> Self {
        Self {
            config,
            game,
            capture,
            synchronizer,
            recovery,
        }
    }

    /// Returns the recorder adapter so a composition layer can perform
    /// session-scoped setup and restoration around a recording run.
    #[must_use]
    pub fn recorder_mut(&mut self) -> &mut C {
        &mut self.capture
    }

    /// Validates all immutable inputs and external idle state before launching
    /// a process or issuing a playback command.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid demos, CS2/output paths, a pending recovery
    /// journal, ambiguous processes, unsafe commands, or an active capture.
    pub async fn preflight(
        &mut self,
        segments: &[SegmentPlan],
    ) -> RecordingResult<PreflightReport> {
        validate_engine_config(&self.config)?;
        validate_output_directory(&self.config.output_directory)?;
        if !matches!(self.recovery.recovery_status()?, RecoveryStatus::Clean) {
            return Err(RecordingError::RecoveryPending);
        }
        if segments.is_empty() || segments.len() > 256 {
            return Err(RecordingError::InvalidInput(
                "recording plan must contain 1..=256 segments".to_owned(),
            ));
        }
        let mut outputs = HashSet::with_capacity(segments.len());
        for segment in segments {
            validate_segment(segment, &self.config)?;
            validate_segment_commands(segment)?;
            let key = if cfg!(windows) {
                segment.output_file_name.to_lowercase()
            } else {
                segment.output_file_name.clone()
            };
            if !outputs.insert(key) {
                return Err(RecordingError::InvalidInput(
                    "recording plan contains duplicate output file names".to_owned(),
                ));
            }
            let destination = self.config.output_directory.join(&segment.output_file_name);
            if destination.try_exists().map_err(|error| {
                io_error("checking managed recording output", &destination, error)
            })? {
                return Err(RecordingError::OutputInvalid {
                    path: destination,
                    reason: "managed output already exists".to_owned(),
                });
            }
        }
        if self.capture.capture_status().await?.active {
            return Err(RecordingError::capture_busy());
        }
        let processes = self.game.discover_cs2()?;
        let running_process_id = select_process(&processes, self.config.preferred_process_id)?;
        Ok(PreflightReport {
            segment_count: segments.len(),
            running_process_id,
        })
    }

    /// Records every segment with one reused CS2 process and one independently
    /// published output per segment.
    ///
    /// # Errors
    ///
    /// Returns the first validation, playback, capture, cancellation,
    /// publication, or cleanup failure. Capture stop and game cleanup are
    /// attempted on every path.
    pub async fn record_segments(
        &mut self,
        segments: &[SegmentPlan],
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<Vec<RecordedClip>> {
        let report = self.preflight(segments).await?;
        if cancellation.is_cancelled() {
            return Err(RecordingError::Cancelled {
                stage: "recording preflight",
            });
        }
        let process_id = match report.running_process_id {
            Some(process_id) => process_id,
            None => {
                self.game
                    .launch_cs2(
                        &self.config.cs2_executable,
                        self.config.launch_policy,
                        self.config.launch_timeout,
                        cancellation,
                    )
                    .await?
            }
        };
        let mut clips = Vec::with_capacity(segments.len());
        for segment in segments {
            if cancellation.is_cancelled() {
                return Err(RecordingError::Cancelled {
                    stage: "recording segment dispatch",
                });
            }
            clips.push(
                self.record_segment(process_id, segment, cancellation)
                    .await?,
            );
        }
        Ok(clips)
    }

    async fn record_segment(
        &mut self,
        process_id: u32,
        segment: &SegmentPlan,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<RecordedClip> {
        let mut session = SessionState {
            process_id,
            capture_maybe_active: false,
            restore_commands: Vec::new(),
        };
        let execution = self
            .execute_segment(&mut session, segment, cancellation)
            .await;
        let cleanup = self.cleanup_session(&mut session).await;
        match (execution, cleanup) {
            (Ok(clip), Ok(())) => Ok(clip),
            (Ok(_), Err(cleanup)) => Err(RecordingError::CleanupFailed(cleanup)),
            (Err(primary), Ok(())) => Err(primary),
            (Err(primary), Err(cleanup)) => Err(RecordingError::Cleanup {
                primary: Box::new(primary),
                cleanup,
            }),
        }
    }

    async fn execute_segment(
        &mut self,
        session: &mut SessionState,
        segment: &SegmentPlan,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<RecordedClip> {
        self.send(
            session.process_id,
            &ConsoleCommand::PlayDemo(segment.demo_path.clone()),
            cancellation,
            "playdemo command",
        )?;
        self.synchronizer
            .confirm_demo_ready(
                &segment.demo_path,
                self.config.synchronization_timeout,
                cancellation,
            )
            .await?;
        self.send(
            session.process_id,
            &ConsoleCommand::Pause,
            cancellation,
            "pause command",
        )?;
        self.send(
            session.process_id,
            &ConsoleCommand::GoToTick(segment.start_tick),
            cancellation,
            "seek command",
        )?;
        self.synchronizer
            .confirm_tick(
                segment.start_tick,
                self.config.synchronization_timeout,
                cancellation,
            )
            .await?;
        self.send(
            session.process_id,
            &ConsoleCommand::SpectatePlayer(segment.player_id.clone()),
            cancellation,
            "spectator command",
        )?;
        self.synchronizer
            .confirm_observer(
                &segment.player_id,
                self.config.synchronization_timeout,
                cancellation,
            )
            .await?;
        for (target, restore) in capture_command_pairs(segment)? {
            self.send(
                session.process_id,
                &target,
                cancellation,
                "capture preheat command",
            )?;
            session.restore_commands.push(restore);
        }
        if self.capture.capture_status().await?.active {
            return Err(RecordingError::capture_busy());
        }
        // Mark active before awaiting the response: the backend may have
        // started even when a transport error loses the acknowledgement.
        session.capture_maybe_active = true;
        self.capture.start_capture().await?;
        if !self.capture.capture_status().await?.active {
            return Err(RecordingError::Preflight(
                "capture backend did not report an active session after start".to_owned(),
            ));
        }
        self.send(
            session.process_id,
            &ConsoleCommand::Resume,
            cancellation,
            "resume command",
        )?;
        let planned_duration = planned_duration(segment)?;
        let end_timeout = planned_duration
            .checked_add(self.config.synchronization_timeout)
            .ok_or_else(|| RecordingError::InvalidInput("segment timeout overflow".to_owned()))?;
        self.synchronizer
            .wait_until_tick(
                segment.end_tick,
                segment.tick_rate,
                end_timeout,
                cancellation,
            )
            .await?;
        let output = self.capture.stop_capture().await?;
        session.capture_maybe_active = false;
        let artifact = output.ok_or(RecordingError::OutputMissing)?;
        let destination = self.config.output_directory.join(&segment.output_file_name);
        let published = publish_capture_artifact(
            &artifact,
            &destination,
            self.config.maximum_clip_bytes,
            cancellation,
        )
        .await?;
        let path = published
            .path
            .to_str()
            .ok_or_else(|| RecordingError::OutputInvalid {
                path: published.path.clone(),
                reason: "managed output path is not valid Unicode".to_owned(),
            })?;
        Ok(RecordedClip {
            id: Uuid::new_v4(),
            path: path.to_owned(),
            title: segment.title.clone(),
            duration_seconds: planned_duration.as_secs_f64(),
            demo_id: Some(segment.demo_id),
            player_name: segment.player_name.clone(),
            category: segment.category.clone(),
            tags: segment.tags.clone(),
            metadata: json!({
                "player_id": segment.player_id,
                "start_tick": segment.start_tick,
                "end_tick": segment.end_tick,
                "tick_rate": segment.tick_rate,
                "bytes": published.bytes,
                "sha256": published.sha256,
                "custom": segment.metadata,
            }),
            created_at: Utc::now(),
        })
    }

    fn send(
        &self,
        process_id: u32,
        command: &ConsoleCommand,
        cancellation: &ProcessCancellation,
        stage: &'static str,
    ) -> RecordingResult<()> {
        if cancellation.is_cancelled() {
            return Err(RecordingError::Cancelled { stage });
        }
        self.game.send_command(process_id, command)
    }

    async fn cleanup_session(&mut self, session: &mut SessionState) -> Result<(), String> {
        let mut errors = Vec::new();
        if session.capture_maybe_active {
            match self.capture.stop_capture().await {
                Ok(_) => session.capture_maybe_active = false,
                Err(error) => errors.push(format!("stopping capture backend: {error}")),
            }
        }
        let mut cleanup_commands = session
            .restore_commands
            .drain(..)
            .rev()
            .map(|command| ("restoring capture setting", command))
            .collect::<Vec<_>>();
        cleanup_commands.extend([
            ("pausing playback", ConsoleCommand::Pause),
            ("disconnecting demo", ConsoleCommand::Disconnect),
        ]);
        for (label, command) in cleanup_commands {
            if let Err(error) = self.game.send_command(session.process_id, &command) {
                errors.push(format!("{label}: {error}"));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

#[derive(Debug)]
struct SessionState {
    process_id: u32,
    capture_maybe_active: bool,
    restore_commands: Vec<ConsoleCommand>,
}
