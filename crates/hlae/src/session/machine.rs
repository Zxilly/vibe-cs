use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use super::{
    CaptureObserverContract, CaptureTickContract, HLAE_SESSION_MAX_MESSAGES_PER_SECOND,
    HLAE_SESSION_MAX_TAKES, HLAE_SESSION_RATE_WINDOW_MS, HlaeHostEvent, HlaeSessionProtocolError,
    HlaeSessionState, ObservedCaptureSpan, ObservedPlayerPov, SessionToken, ValidatedCapturePaths,
    paths::validate_failure_reason,
};

#[derive(Debug)]
pub struct HlaeSessionMachine {
    pub(super) token: SessionToken,
    pub(super) paths: ValidatedCapturePaths,
    pub(super) ticks: CaptureTickContract,
    pub(super) state: HlaeSessionState,
    pub(super) expected_bridge_sequence: u64,
    loader_process_id: Option<u32>,
    pub(super) game_process_id: Option<u32>,
    loader_exit_seen: bool,
    pub(super) current_tick: Option<u32>,
    pub(super) seek_completed: bool,
    pub(super) expected_observer: Option<CaptureObserverContract>,
    pub(super) observer_evidence: Option<ObservedPlayerPov>,
    pub(super) capture_observed_start: Option<u32>,
    pub(super) observed_capture_span: Option<ObservedCaptureSpan>,
    pub(super) capture_take_directory: Option<PathBuf>,
    pub(super) completed_take_directories: Vec<PathBuf>,
    pub(super) failure_reason: Option<String>,
    bridge_arrival_times_ms: VecDeque<u64>,
}

impl HlaeSessionMachine {
    #[must_use]
    pub fn new(
        token: SessionToken,
        paths: ValidatedCapturePaths,
        ticks: CaptureTickContract,
    ) -> Self {
        Self::new_inner(token, paths, ticks, None)
    }

    #[must_use]
    pub fn new_with_observer(
        token: SessionToken,
        paths: ValidatedCapturePaths,
        ticks: CaptureTickContract,
        observer: CaptureObserverContract,
    ) -> Self {
        Self::new_inner(token, paths, ticks, Some(observer))
    }

    fn new_inner(
        token: SessionToken,
        paths: ValidatedCapturePaths,
        ticks: CaptureTickContract,
        expected_observer: Option<CaptureObserverContract>,
    ) -> Self {
        Self {
            token,
            paths,
            ticks,
            state: HlaeSessionState::NotPrepared,
            expected_bridge_sequence: 1,
            loader_process_id: None,
            game_process_id: None,
            loader_exit_seen: false,
            current_tick: None,
            seek_completed: false,
            expected_observer,
            observer_evidence: None,
            capture_observed_start: None,
            observed_capture_span: None,
            capture_take_directory: None,
            completed_take_directories: Vec::new(),
            failure_reason: None,
            bridge_arrival_times_ms: VecDeque::with_capacity(HLAE_SESSION_MAX_MESSAGES_PER_SECOND),
        }
    }

    #[must_use]
    pub const fn state(&self) -> HlaeSessionState {
        self.state
    }

    #[must_use]
    pub fn capture_take_directory(&self) -> Option<&Path> {
        self.capture_take_directory.as_deref()
    }

    #[must_use]
    pub const fn observed_capture_span(&self) -> Option<ObservedCaptureSpan> {
        self.observed_capture_span
    }

    #[must_use]
    pub const fn observer_evidence(&self) -> Option<ObservedPlayerPov> {
        self.observer_evidence
    }

    #[must_use]
    pub fn completed_take_count(&self) -> usize {
        self.completed_take_directories.len()
    }

    /// Returns the validated reason supplied by the host or authenticated
    /// bridge when the session entered [`HlaeSessionState::Failed`].
    #[must_use]
    pub fn failure_reason(&self) -> Option<&str> {
        self.failure_reason.as_deref()
    }

    /// Applies one trusted host fact without serialization, rate limiting, or
    /// bridge sequence consumption.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid transition or malformed host evidence.
    pub fn apply_host_event(
        &mut self,
        event: HlaeHostEvent,
    ) -> Result<HlaeSessionState, HlaeSessionProtocolError> {
        if self.state.is_terminal() {
            return Err(HlaeSessionProtocolError::TerminalState(self.state));
        }
        let result = self.apply_active_host_event(event);
        if result.is_err() {
            self.state = HlaeSessionState::Failed;
        }
        result
    }

    fn apply_active_host_event(
        &mut self,
        event: HlaeHostEvent,
    ) -> Result<HlaeSessionState, HlaeSessionProtocolError> {
        match (self.state, event) {
            (_, HlaeHostEvent::FailureReported { reason }) => {
                validate_failure_reason(&reason)?;
                self.failure_reason = Some(reason);
                self.state = HlaeSessionState::Failed;
            }
            (_, HlaeHostEvent::CancelRequested) => {
                self.state = HlaeSessionState::Cancelled;
            }
            (HlaeSessionState::NotPrepared, HlaeHostEvent::PreparationVerified) => {
                self.state = HlaeSessionState::Ready;
            }
            (HlaeSessionState::Ready, HlaeHostEvent::LaunchRequested) => {
                self.state = HlaeSessionState::Launching;
            }
            (HlaeSessionState::Launching, HlaeHostEvent::LoaderStarted { process_id }) => {
                if process_id == 0 {
                    return Err(HlaeSessionProtocolError::InvalidProcessId);
                }
                self.loader_process_id = Some(process_id);
                self.state = HlaeSessionState::HookHandshaking;
            }
            (
                HlaeSessionState::HookHandshaking
                | HlaeSessionState::DemoReady
                | HlaeSessionState::Seeking
                | HlaeSessionState::Capturing
                | HlaeSessionState::Finalizing,
                HlaeHostEvent::LoaderExited { exit_code },
            ) if !self.loader_exit_seen => {
                self.loader_exit_seen = true;
                if exit_code != 0 {
                    self.state = HlaeSessionState::Failed;
                }
            }
            (
                HlaeSessionState::HookHandshaking,
                HlaeHostEvent::GameHookAuthenticated { game_process_id },
            ) => {
                if game_process_id == 0 || self.game_process_id.is_some() {
                    return Err(HlaeSessionProtocolError::InvalidHandshake);
                }
                self.game_process_id = Some(game_process_id);
            }
            (HlaeSessionState::Finalizing, HlaeHostEvent::AdvanceTake { ticks, observer }) => {
                if u32::try_from(self.completed_take_directories.len())
                    .map_or(true, |count| count >= HLAE_SESSION_MAX_TAKES)
                    || ticks.verified_total_ticks() != self.ticks.verified_total_ticks()
                {
                    return Err(HlaeSessionProtocolError::InvalidHostTransition);
                }
                self.ticks = ticks;
                self.expected_observer = observer;
                self.current_tick = None;
                self.seek_completed = false;
                self.observer_evidence = None;
                self.capture_observed_start = None;
                self.observed_capture_span = None;
                self.capture_take_directory = None;
                self.state = HlaeSessionState::DemoReady;
            }
            (HlaeSessionState::Finalizing, HlaeHostEvent::FinalizationCompleted) => {
                self.state = HlaeSessionState::Completed;
            }
            _ => return Err(HlaeSessionProtocolError::InvalidHostTransition),
        }
        Ok(self.state)
    }

    pub(super) fn validate_bridge_arrival(
        &mut self,
        received_at_ms: u64,
    ) -> Result<(), HlaeSessionProtocolError> {
        if self
            .bridge_arrival_times_ms
            .back()
            .is_some_and(|previous| received_at_ms < *previous)
        {
            return Err(HlaeSessionProtocolError::ReceiveTimeReordered);
        }
        while self.bridge_arrival_times_ms.front().is_some_and(|oldest| {
            received_at_ms.saturating_sub(*oldest) >= HLAE_SESSION_RATE_WINDOW_MS
        }) {
            self.bridge_arrival_times_ms.pop_front();
        }
        if self.bridge_arrival_times_ms.len() >= HLAE_SESSION_MAX_MESSAGES_PER_SECOND {
            return Err(HlaeSessionProtocolError::RateLimitExceeded {
                maximum: HLAE_SESSION_MAX_MESSAGES_PER_SECOND,
                window_ms: HLAE_SESSION_RATE_WINDOW_MS,
            });
        }
        self.bridge_arrival_times_ms.push_back(received_at_ms);
        Ok(())
    }
}
