mod clock;
mod evidence;
#[cfg(test)]
mod tests;

use std::{path::Path, sync::Mutex, time::Duration};

use async_trait::async_trait;
use vibe_cs_platform_windows::ProcessCancellation;

pub use self::{
    clock::{MonotonicClock, TokioMonotonicClock},
    evidence::{
        CommandAcknowledgement, CommandEvidenceGameController, CommandEvidenceSnapshot,
        CommandEvidenceStore,
    },
};
use crate::{
    PlaybackSnapshot, PlaybackSnapshotSource, PlaybackSynchronizer, RecordingError, RecordingResult,
};

/// Synchronizes playback from successful command acknowledgements plus fresh
/// GSI-style heartbeats. It intentionally does **not** claim direct tick telemetry.
#[derive(Debug)]
pub struct CommandAcknowledgedPlaybackSynchronizer<S, C = TokioMonotonicClock> {
    evidence: CommandEvidenceStore,
    source: S,
    clock: C,
    poll_interval: Duration,
    maximum_heartbeat_gap: Duration,
    confirmed_seek: Mutex<Option<ConfirmedSeek>>,
    confirmed_observer: Mutex<Option<ConfirmedObserver>>,
}

impl<S> CommandAcknowledgedPlaybackSynchronizer<S, TokioMonotonicClock> {
    #[must_use]
    pub fn new(evidence: CommandEvidenceStore, source: S) -> Self {
        Self::with_clock(evidence, source, TokioMonotonicClock::default())
    }
}

impl<S, C> CommandAcknowledgedPlaybackSynchronizer<S, C> {
    #[must_use]
    pub fn with_clock(evidence: CommandEvidenceStore, source: S, clock: C) -> Self {
        Self {
            evidence,
            source,
            clock,
            poll_interval: Duration::from_millis(50),
            maximum_heartbeat_gap: Duration::from_secs(3),
            confirmed_seek: Mutex::new(None),
            confirmed_observer: Mutex::new(None),
        }
    }

    /// Configures heartbeat polling and the largest acceptable heartbeat gap.
    ///
    /// # Errors
    ///
    /// Rejects zero values, a gap shorter than polling, or limits over 30 seconds.
    pub fn with_limits(
        mut self,
        poll_interval: Duration,
        maximum_heartbeat_gap: Duration,
    ) -> RecordingResult<Self> {
        if poll_interval.is_zero()
            || maximum_heartbeat_gap < poll_interval
            || maximum_heartbeat_gap > Duration::from_secs(30)
        {
            return Err(RecordingError::InvalidInput(
                "command-acknowledged heartbeat limits are invalid".to_owned(),
            ));
        }
        self.poll_interval = poll_interval;
        self.maximum_heartbeat_gap = maximum_heartbeat_gap;
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy)]
struct ConfirmedSeek {
    tick: u64,
    command_sequence: u64,
}

#[derive(Debug, Clone)]
struct ConfirmedObserver {
    player_id: String,
    command_sequence: u64,
}

#[derive(Debug)]
struct HeartbeatWait {
    matched: bool,
    last: Option<PlaybackSnapshot>,
}

impl<S, C> CommandAcknowledgedPlaybackSynchronizer<S, C>
where
    S: PlaybackSnapshotSource,
    C: MonotonicClock,
{
    async fn wait_for_post_command_heartbeat<F>(
        &self,
        stage: &'static str,
        timeout: Duration,
        cancellation: &ProcessCancellation,
        mut predicate: F,
    ) -> RecordingResult<HeartbeatWait>
    where
        F: FnMut(&PlaybackSnapshot) -> bool,
    {
        if timeout.is_zero() {
            return Err(RecordingError::InvalidInput(
                "heartbeat confirmation timeout must be positive".to_owned(),
            ));
        }
        let baseline = self
            .source
            .snapshot()
            .await?
            .map_or(0, |snapshot| snapshot.sequence);
        let started = self.clock.now();
        let mut last = None;
        loop {
            if cancellation.is_cancelled() {
                return Err(RecordingError::Cancelled { stage });
            }
            if let Some(snapshot) = self.source.snapshot().await?
                && snapshot.sequence > baseline
                && snapshot.ready
            {
                let matched = predicate(&snapshot);
                last = Some(snapshot);
                if matched {
                    return Ok(HeartbeatWait {
                        matched: true,
                        last,
                    });
                }
            }
            if monotonic_elapsed(self.clock.now(), started)? >= timeout {
                return Ok(HeartbeatWait {
                    matched: false,
                    last,
                });
            }
            tokio::select! {
                () = cancellation.cancelled() => {
                    return Err(RecordingError::Cancelled { stage });
                }
                () = self.clock.sleep(self.poll_interval) => {}
            }
        }
    }

    fn ensure_evidence_unchanged(&self, sequence: u64) -> RecordingResult<()> {
        if self.evidence.snapshot()?.command_sequence == sequence {
            Ok(())
        } else {
            Err(RecordingError::Preflight(
                "playback command evidence changed during heartbeat confirmation".to_owned(),
            ))
        }
    }
}

#[async_trait]
impl<S, C> PlaybackSynchronizer for CommandAcknowledgedPlaybackSynchronizer<S, C>
where
    S: PlaybackSnapshotSource,
    C: MonotonicClock,
{
    async fn confirm_demo_ready(
        &self,
        demo_path: &Path,
        timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        let state = self.evidence.snapshot()?;
        let acknowledgement = state.demo.ok_or_else(|| {
            RecordingError::Preflight("no successful playdemo command evidence".to_owned())
        })?;
        if acknowledgement.value != demo_path {
            return Err(RecordingError::Preflight(
                "playdemo command evidence belongs to another demo".to_owned(),
            ));
        }
        let waited = self
            .wait_for_post_command_heartbeat(
                "post-playdemo heartbeat",
                timeout,
                cancellation,
                |_| true,
            )
            .await?;
        self.ensure_evidence_unchanged(state.command_sequence)?;
        if waited.matched {
            Ok(())
        } else {
            Err(RecordingError::Timeout {
                stage: "post-playdemo CS2 heartbeat",
            })
        }
    }

    async fn confirm_tick(
        &self,
        tick: u64,
        timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        let state = self.evidence.snapshot()?;
        let demo_sequence = state
            .demo
            .as_ref()
            .map(|item| item.sequence)
            .ok_or_else(|| {
                RecordingError::Preflight("no successful playdemo command evidence".to_owned())
            })?;
        let pause_sequence = state.pause_sequence.ok_or_else(|| {
            RecordingError::Preflight("no successful pause command evidence".to_owned())
        })?;
        let seek = state.seek.ok_or_else(|| {
            RecordingError::Preflight("no successful seek command evidence".to_owned())
        })?;
        if seek.value != tick || !(demo_sequence < pause_sequence && pause_sequence < seek.sequence)
        {
            return Err(RecordingError::Preflight(
                "seek command evidence is missing, stale, or for another tick".to_owned(),
            ));
        }
        let waited = self
            .wait_for_post_command_heartbeat("post-seek heartbeat", timeout, cancellation, |_| true)
            .await?;
        self.ensure_evidence_unchanged(state.command_sequence)?;
        if !waited.matched {
            return Err(RecordingError::Timeout {
                stage: "post-seek CS2 heartbeat",
            });
        }
        *self.confirmed_seek.lock().map_err(|_| {
            RecordingError::Preflight("confirmed seek lock is poisoned".to_owned())
        })? = Some(ConfirmedSeek {
            tick,
            command_sequence: seek.sequence,
        });
        Ok(())
    }

    async fn confirm_observer(
        &self,
        player_id: &str,
        timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        let state = self.evidence.snapshot()?;
        let seek_sequence = state
            .seek
            .as_ref()
            .map(|item| item.sequence)
            .ok_or_else(|| {
                RecordingError::Preflight("no successful seek command evidence".to_owned())
            })?;
        let observer = state.observer.ok_or_else(|| {
            RecordingError::Preflight("no successful spectator command evidence".to_owned())
        })?;
        if observer.value != player_id || observer.sequence <= seek_sequence {
            return Err(RecordingError::Preflight(
                "spectator command evidence is stale or for another player".to_owned(),
            ));
        }
        let waited = self
            .wait_for_post_command_heartbeat(
                "observer heartbeat",
                timeout,
                cancellation,
                |snapshot| snapshot.observed_player_id.as_deref() == Some(player_id),
            )
            .await?;
        self.ensure_evidence_unchanged(state.command_sequence)?;
        if waited.matched {
            *self.confirmed_observer.lock().map_err(|_| {
                RecordingError::Preflight("confirmed observer lock is poisoned".to_owned())
            })? = Some(ConfirmedObserver {
                player_id: player_id.to_owned(),
                command_sequence: observer.sequence,
            });
            return Ok(());
        }
        if let Some(actual) = waited.last.and_then(|snapshot| snapshot.observed_player_id) {
            Err(RecordingError::ObserverMismatch {
                expected: player_id.to_owned(),
                actual,
            })
        } else {
            Err(RecordingError::Timeout {
                stage: "verified observer heartbeat",
            })
        }
    }

    async fn wait_until_tick(
        &self,
        tick: u64,
        tick_rate: f64,
        timeout: Duration,
        cancellation: &ProcessCancellation,
    ) -> RecordingResult<()> {
        if !tick_rate.is_finite() || !(1.0..=256.0).contains(&tick_rate) || timeout.is_zero() {
            return Err(RecordingError::InvalidInput(
                "segment clock tick rate or timeout is invalid".to_owned(),
            ));
        }
        let confirmed = self
            .confirmed_seek
            .lock()
            .map_err(|_| RecordingError::Preflight("confirmed seek lock is poisoned".to_owned()))?
            .ok_or_else(|| {
                RecordingError::Preflight("start tick has not been heartbeat-confirmed".to_owned())
            })?;
        if tick <= confirmed.tick {
            return Err(RecordingError::InvalidInput(
                "segment end tick must follow its confirmed start tick".to_owned(),
            ));
        }
        let state = self.evidence.snapshot()?;
        let seek = state
            .seek
            .as_ref()
            .ok_or_else(|| RecordingError::Preflight("seek evidence disappeared".to_owned()))?;
        let timescale = state.timescale.as_ref().ok_or_else(|| {
            RecordingError::Preflight("no successful timescale command evidence".to_owned())
        })?;
        let resume_sequence = state.resume_sequence.ok_or_else(|| {
            RecordingError::Preflight("no successful resume command evidence".to_owned())
        })?;
        let confirmed_observer = self
            .confirmed_observer
            .lock()
            .map_err(|_| {
                RecordingError::Preflight("confirmed observer lock is poisoned".to_owned())
            })?
            .clone()
            .ok_or_else(|| {
                RecordingError::Preflight("observer has not been heartbeat-confirmed".to_owned())
            })?;
        let observer = state.observer.as_ref().ok_or_else(|| {
            RecordingError::Preflight("spectator evidence disappeared".to_owned())
        })?;
        if seek.sequence != confirmed.command_sequence
            || seek.value != confirmed.tick
            || observer.sequence != confirmed_observer.command_sequence
            || observer.value != confirmed_observer.player_id
            || !timescale.value.is_finite()
            || !(0.1..=8.0).contains(&timescale.value)
            || timescale.sequence <= observer.sequence
            || resume_sequence <= timescale.sequence
        {
            return Err(RecordingError::Preflight(
                "segment clock command evidence is stale or out of order".to_owned(),
            ));
        }
        let tick_span = u32::try_from(tick - confirmed.tick).map_err(|_| {
            RecordingError::InvalidInput("segment tick span exceeds the supported range".to_owned())
        })?;
        let playback_duration =
            Duration::try_from_secs_f64(f64::from(tick_span) / tick_rate / timescale.value)
                .map_err(|_| {
                    RecordingError::InvalidInput("segment clock is out of range".to_owned())
                })?;
        if playback_duration.is_zero() || playback_duration > timeout {
            return Err(RecordingError::InvalidInput(
                "segment clock duration exceeds its timeout".to_owned(),
            ));
        }

        let baseline = self
            .source
            .snapshot()
            .await?
            .map_or(0, |snapshot| snapshot.sequence);
        let started = self.clock.now();
        let mut last_heartbeat_at = started;
        let mut last_sequence = baseline;
        let mut saw_post_resume_heartbeat = false;
        loop {
            if cancellation.is_cancelled() {
                return Err(RecordingError::Cancelled {
                    stage: "command-acknowledged segment clock",
                });
            }
            self.ensure_evidence_unchanged(state.command_sequence)?;
            if let Some(snapshot) = self.source.snapshot().await?
                && snapshot.ready
                && snapshot.sequence > last_sequence
            {
                last_sequence = snapshot.sequence;
                last_heartbeat_at = self.clock.now();
                saw_post_resume_heartbeat = snapshot.sequence > baseline;
            }
            let now = self.clock.now();
            let elapsed = monotonic_elapsed(now, started)?;
            if elapsed >= playback_duration && saw_post_resume_heartbeat {
                return Ok(());
            }
            if elapsed >= timeout {
                return Err(RecordingError::Timeout {
                    stage: "command-acknowledged segment clock",
                });
            }
            if monotonic_elapsed(now, last_heartbeat_at)? >= self.maximum_heartbeat_gap {
                return Err(RecordingError::Timeout {
                    stage: "continuous CS2 heartbeat",
                });
            }
            tokio::select! {
                () = cancellation.cancelled() => {
                    return Err(RecordingError::Cancelled {
                        stage: "command-acknowledged segment clock",
                    });
                }
                () = self.clock.sleep(self.poll_interval) => {}
            }
        }
    }
}

fn monotonic_elapsed(now: Duration, earlier: Duration) -> RecordingResult<Duration> {
    now.checked_sub(earlier)
        .ok_or_else(|| RecordingError::Preflight("monotonic clock moved backwards".to_owned()))
}
