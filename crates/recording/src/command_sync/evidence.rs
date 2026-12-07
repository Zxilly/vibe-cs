use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use vibe_cs_platform_windows::{ConsoleCommand, ProcessCancellation, ProcessInfo};

use crate::{GameController, LaunchPolicy, RecordingError, RecordingResult};

#[derive(Debug, Clone, PartialEq)]
pub struct CommandAcknowledgement<T> {
    pub value: T,
    pub sequence: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommandEvidenceSnapshot {
    pub command_sequence: u64,
    pub demo: Option<CommandAcknowledgement<PathBuf>>,
    pub pause_sequence: Option<u64>,
    pub seek: Option<CommandAcknowledgement<u64>>,
    pub observer: Option<CommandAcknowledgement<String>>,
    pub timescale: Option<CommandAcknowledgement<f64>>,
    pub resume_sequence: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct CommandEvidenceStore {
    inner: Arc<Mutex<CommandEvidenceSnapshot>>,
}

impl CommandEvidenceStore {
    /// Returns a coherent copy of successful typed-command evidence.
    ///
    /// # Errors
    ///
    /// Returns an error if another thread panicked while updating evidence.
    pub fn snapshot(&self) -> RecordingResult<CommandEvidenceSnapshot> {
        self.inner
            .lock()
            .map(|state| state.clone())
            .map_err(|_| RecordingError::Preflight("command evidence lock is poisoned".to_owned()))
    }

    fn acknowledge(&self, command: &ConsoleCommand) -> RecordingResult<()> {
        let mut state = self.inner.lock().map_err(|_| {
            RecordingError::Preflight("command evidence lock is poisoned".to_owned())
        })?;
        state.command_sequence = state.command_sequence.saturating_add(1);
        let sequence = state.command_sequence;
        match command {
            ConsoleCommand::PlayDemo(path) => {
                state.demo = Some(CommandAcknowledgement {
                    value: path.clone(),
                    sequence,
                });
                state.pause_sequence = None;
                state.seek = None;
                state.observer = None;
                state.timescale = None;
                state.resume_sequence = None;
            }
            ConsoleCommand::Pause => {
                state.pause_sequence = Some(sequence);
                state.resume_sequence = None;
            }
            ConsoleCommand::GoToTick(tick) => {
                state.seek = Some(CommandAcknowledgement {
                    value: *tick,
                    sequence,
                });
            }
            ConsoleCommand::SpectatePlayer(player) => {
                state.observer = Some(CommandAcknowledgement {
                    value: player.clone(),
                    sequence,
                });
            }
            ConsoleCommand::Timescale(timescale) => {
                state.timescale = Some(CommandAcknowledgement {
                    value: *timescale,
                    sequence,
                });
            }
            ConsoleCommand::RadarVisibility(_)
            | ConsoleCommand::VoiceVolume(_)
            | ConsoleCommand::VoicePlayerVolume { .. }
            | ConsoleCommand::CameraFov(_)
            | ConsoleCommand::ViewmodelFov(_)
            | ConsoleCommand::FlashAlpha(_)
            | ConsoleCommand::GrenadeTrajectory(_)
            | ConsoleCommand::HudVisibility(_) => {}
            ConsoleCommand::Resume => state.resume_sequence = Some(sequence),
            ConsoleCommand::Disconnect => {
                *state = CommandEvidenceSnapshot {
                    command_sequence: sequence,
                    ..CommandEvidenceSnapshot::default()
                };
            }
        }
        Ok(())
    }
}

/// A game-controller decorator that records evidence only after the wrapped
/// controller successfully delivers an allowlisted typed command.
#[derive(Debug)]
pub struct CommandEvidenceGameController<G> {
    inner: G,
    evidence: CommandEvidenceStore,
}

impl<G> CommandEvidenceGameController<G> {
    #[must_use]
    pub const fn new(inner: G, evidence: CommandEvidenceStore) -> Self {
        Self { inner, evidence }
    }

    #[must_use]
    pub const fn inner(&self) -> &G {
        &self.inner
    }
}

#[async_trait]
impl<G> GameController for CommandEvidenceGameController<G>
where
    G: GameController,
{
    fn discover_cs2(&self) -> RecordingResult<Vec<ProcessInfo>> {
        self.inner.discover_cs2()
    }

    async fn launch_cs2(
        &self,
        executable: &Path,
        policy: LaunchPolicy,
        timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<u32> {
        self.inner
            .launch_cs2(executable, policy, timeout, cancellation)
            .await
    }

    fn send_command(&self, process_id: u32, command: &ConsoleCommand) -> RecordingResult<()> {
        self.inner.send_command(process_id, command)?;
        self.evidence.acknowledge(command)
    }
}
