use super::{
    CS2_OBSERVER_MODE_IN_EYE, CaptureObserverContract, HLAE_SESSION_MAX_MESSAGE_BYTES,
    HLAE_SESSION_MAX_TOKEN_BYTES, HLAE_SESSION_MIN_TOKEN_BYTES, HlaeBridgeEvent,
    HlaeSessionMachine, HlaeSessionProtocolError, HlaeSessionState, ObservedCaptureSpan,
    ObservedPlayerPov,
    paths::{
        constant_time_eq, revalidate_capture_paths, revalidate_capture_take,
        validate_failure_reason, validate_reported_path, validate_reported_take_directory,
    },
    wire::BridgeWireMessage,
};

impl HlaeSessionMachine {
    /// Authenticates, rate-limits, sequences, and applies one bridge message.
    /// Any malformed or state-invalid bridge input fails the session closed.
    ///
    /// # Errors
    ///
    /// Returns the first envelope, authentication, sequencing, evidence, or
    /// state-transition failure.
    pub fn ingest_bridge(
        &mut self,
        bytes: &[u8],
        received_at_ms: u64,
    ) -> Result<HlaeSessionState, HlaeSessionProtocolError> {
        if self.state.is_terminal() {
            return Err(HlaeSessionProtocolError::TerminalState(self.state));
        }
        let result = self.ingest_active_bridge(bytes, received_at_ms);
        if result.is_err() {
            self.state = HlaeSessionState::Failed;
        }
        result
    }

    fn ingest_active_bridge(
        &mut self,
        bytes: &[u8],
        received_at_ms: u64,
    ) -> Result<HlaeSessionState, HlaeSessionProtocolError> {
        if bytes.len() > HLAE_SESSION_MAX_MESSAGE_BYTES {
            return Err(HlaeSessionProtocolError::MessageTooLarge {
                actual: bytes.len(),
                maximum: HLAE_SESSION_MAX_MESSAGE_BYTES,
            });
        }
        self.validate_bridge_arrival(received_at_ms)?;
        let message: BridgeWireMessage =
            serde_json::from_slice(bytes).map_err(HlaeSessionProtocolError::Decode)?;
        let supplied_token = hex::decode(&message.session_token)
            .map_err(HlaeSessionProtocolError::InvalidTokenEncoding)?;
        if supplied_token.len() < HLAE_SESSION_MIN_TOKEN_BYTES
            || supplied_token.len() > HLAE_SESSION_MAX_TOKEN_BYTES
            || !constant_time_eq(&supplied_token, self.token.as_bytes())
        {
            return Err(HlaeSessionProtocolError::TokenMismatch);
        }
        if message.sequence != self.expected_bridge_sequence {
            return Err(HlaeSessionProtocolError::SequenceMismatch {
                expected: self.expected_bridge_sequence,
                actual: message.sequence,
            });
        }
        if self.game_process_id.is_none() {
            return Err(HlaeSessionProtocolError::InvalidHandshake);
        }
        self.apply_active_bridge_event(message.event)?;
        self.expected_bridge_sequence += 1;
        Ok(self.state)
    }

    fn apply_active_bridge_event(
        &mut self,
        event: HlaeBridgeEvent,
    ) -> Result<(), HlaeSessionProtocolError> {
        match (self.state, event) {
            (
                HlaeSessionState::HookHandshaking
                | HlaeSessionState::DemoReady
                | HlaeSessionState::Seeking
                | HlaeSessionState::Capturing
                | HlaeSessionState::Finalizing,
                HlaeBridgeEvent::FailureReported { reason },
            ) => {
                validate_failure_reason(&reason)?;
                self.failure_reason = Some(reason);
                self.state = HlaeSessionState::Failed;
            }
            (
                HlaeSessionState::HookHandshaking
                | HlaeSessionState::DemoReady
                | HlaeSessionState::Seeking
                | HlaeSessionState::Capturing
                | HlaeSessionState::Finalizing,
                HlaeBridgeEvent::Heartbeat,
            ) => {}
            (
                HlaeSessionState::HookHandshaking,
                HlaeBridgeEvent::DemoLoaded {
                    demo_path,
                    current_tick,
                    total_ticks,
                },
            ) if self.game_process_id.is_some() => {
                validate_reported_path(&demo_path, &self.paths.demo)?;
                if total_ticks != self.ticks.verified_total_ticks() || current_tick > total_ticks {
                    return Err(HlaeSessionProtocolError::InvalidTick);
                }
                self.current_tick = Some(current_tick);
                self.state = HlaeSessionState::DemoReady;
            }
            (HlaeSessionState::DemoReady, HlaeBridgeEvent::SeekRequested { target_tick }) => {
                if self.seek_completed || target_tick != self.ticks.seek_target_tick() {
                    return Err(HlaeSessionProtocolError::InvalidTick);
                }
                self.state = HlaeSessionState::Seeking;
            }
            (HlaeSessionState::Seeking, HlaeBridgeEvent::SeekCompleted { current_tick }) => {
                if !self.ticks.seek_completion_is_bounded(current_tick) {
                    return Err(HlaeSessionProtocolError::InvalidTick);
                }
                self.current_tick = Some(current_tick);
                self.seek_completed = true;
                self.state = HlaeSessionState::DemoReady;
            }
            (
                HlaeSessionState::DemoReady,
                HlaeBridgeEvent::ObserverVerified {
                    steam_id64,
                    observer_mode,
                    observed_tick,
                },
            ) => {
                if !self.seek_completed || self.observer_evidence.is_some() {
                    return Err(HlaeSessionProtocolError::InvalidBridgeTransition);
                }
                let expected = self
                    .expected_observer
                    .ok_or(HlaeSessionProtocolError::InvalidBridgeTransition)?;
                let observed =
                    CaptureObserverContract::try_new(&steam_id64, expected.spectator_slot())?;
                if observed != expected
                    || observer_mode != CS2_OBSERVER_MODE_IN_EYE
                    || observed_tick < self.ticks.seek_target_tick()
                    || observed_tick
                        > self.ticks.capture_start_tick() + self.ticks.max_start_overshoot_ticks()
                {
                    return Err(HlaeSessionProtocolError::InvalidObserverEvidence);
                }
                self.observer_evidence = Some(ObservedPlayerPov {
                    steam_id64: observed.steam_id64(),
                    observer_mode,
                    verified_before_capture_tick: observed_tick,
                    verified_at_capture_stop_tick: None,
                });
            }
            (
                HlaeSessionState::Capturing,
                HlaeBridgeEvent::ObserverVerified {
                    steam_id64,
                    observer_mode,
                    observed_tick,
                },
            ) => {
                let expected = self
                    .expected_observer
                    .ok_or(HlaeSessionProtocolError::InvalidBridgeTransition)?;
                let start_evidence = self
                    .observer_evidence
                    .ok_or(HlaeSessionProtocolError::InvalidBridgeTransition)?;
                let observed =
                    CaptureObserverContract::try_new(&steam_id64, expected.spectator_slot())?;
                if observed != expected
                    || observer_mode != start_evidence.observer_mode
                    || observer_mode != CS2_OBSERVER_MODE_IN_EYE
                    || !self.ticks.capture_end_is_bounded(observed_tick)
                {
                    return Err(HlaeSessionProtocolError::InvalidObserverEvidence);
                }
                self.observer_evidence = Some(ObservedPlayerPov {
                    steam_id64: observed.steam_id64(),
                    observer_mode,
                    verified_before_capture_tick: start_evidence.verified_before_capture_tick,
                    verified_at_capture_stop_tick: Some(observed_tick),
                });
            }
            (
                HlaeSessionState::DemoReady,
                HlaeBridgeEvent::CaptureStarted {
                    output_directory,
                    observed_tick,
                },
            ) => {
                if !self.seek_completed {
                    return Err(HlaeSessionProtocolError::InvalidBridgeTransition);
                }
                if self.expected_observer.is_some() && self.observer_evidence.is_none() {
                    return Err(HlaeSessionProtocolError::InvalidBridgeTransition);
                }
                if !self.ticks.capture_start_is_bounded(observed_tick) {
                    return Err(HlaeSessionProtocolError::InvalidTick);
                }
                revalidate_capture_paths(&self.paths)?;
                let take_directory = validate_reported_take_directory(
                    &output_directory,
                    &self.paths.output_directory,
                )?;
                if self.completed_take_directories.contains(&take_directory) {
                    return Err(HlaeSessionProtocolError::InvalidPath(
                        "each capture take must use a fresh managed directory".into(),
                    ));
                }
                self.current_tick = Some(observed_tick);
                self.capture_observed_start = Some(observed_tick);
                self.capture_take_directory = Some(take_directory);
                self.state = HlaeSessionState::Capturing;
            }
            (HlaeSessionState::Capturing, HlaeBridgeEvent::CaptureStopped { observed_tick }) => {
                if self.expected_observer.is_some() {
                    let evidence = self
                        .observer_evidence
                        .ok_or(HlaeSessionProtocolError::InvalidObserverEvidence)?;
                    if evidence.verified_at_capture_stop_tick != Some(observed_tick) {
                        return Err(HlaeSessionProtocolError::InvalidObserverEvidence);
                    }
                }
                let start_tick = self
                    .capture_observed_start
                    .ok_or(HlaeSessionProtocolError::InvalidBridgeTransition)?;
                if !self.ticks.capture_end_is_bounded(observed_tick) || observed_tick < start_tick {
                    return Err(HlaeSessionProtocolError::InvalidTick);
                }
                revalidate_capture_take(self.capture_take_directory.as_deref())?;
                self.current_tick = Some(observed_tick);
                self.observed_capture_span = Some(ObservedCaptureSpan {
                    start_tick,
                    end_tick: observed_tick,
                });
                self.completed_take_directories.push(
                    self.capture_take_directory
                        .clone()
                        .ok_or(HlaeSessionProtocolError::InvalidBridgeTransition)?,
                );
                self.state = HlaeSessionState::Finalizing;
            }
            _ => return Err(HlaeSessionProtocolError::InvalidBridgeTransition),
        }
        Ok(())
    }
}
