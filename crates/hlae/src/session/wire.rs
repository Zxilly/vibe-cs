use std::fmt;

use serde::{Deserialize, Serialize};

use super::{
    CaptureObserverContract, CaptureTickContract, HLAE_SESSION_MAX_MESSAGE_BYTES,
    HLAE_SESSION_MAX_TAKES, HlaeSessionProtocolError, SessionToken,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HlaeSessionState {
    NotPrepared,
    Ready,
    Launching,
    HookHandshaking,
    DemoReady,
    Seeking,
    Capturing,
    Finalizing,
    Completed,
    Failed,
    Cancelled,
}

impl HlaeSessionState {
    pub(super) const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// Facts produced by trusted host code. They are never serialized onto the
/// game bridge and never affect the bridge's sequence counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HlaeHostEvent {
    PreparationVerified,
    LaunchRequested,
    LoaderStarted {
        process_id: u32,
    },
    LoaderExited {
        exit_code: i32,
    },
    /// The caller has externally bound the accepted connection to this exact
    /// CS2 process. It is intentionally independent from the HLAE loader PID.
    GameHookAuthenticated {
        game_process_id: u32,
    },
    /// Advances an already-authenticated, already-loaded Demo session to its
    /// next take. Only trusted host code may change the bounded tick and
    /// observer contracts; no console command crosses the bridge.
    AdvanceTake {
        ticks: CaptureTickContract,
        observer: Option<CaptureObserverContract>,
    },
    FinalizationCompleted,
    FailureReported {
        reason: String,
    },
    CancelRequested,
}

/// Strict whitelist of observations the generated bridge may send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HlaeBridgeEvent {
    DemoLoaded {
        demo_path: String,
        current_tick: u32,
        total_ticks: u32,
    },
    SeekRequested {
        target_tick: u32,
    },
    SeekCompleted {
        current_tick: u32,
    },
    ObserverVerified {
        steam_id64: String,
        observer_mode: u8,
        observed_tick: u32,
    },
    CaptureStarted {
        output_directory: String,
        observed_tick: u32,
    },
    CaptureStopped {
        observed_tick: u32,
    },
    FailureReported {
        reason: String,
    },
    Heartbeat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BridgeWireMessage {
    pub(super) session_token: String,
    pub(super) sequence: u64,
    pub(super) event: HlaeBridgeEvent,
}

#[derive(Clone, PartialEq, Eq)]
pub struct HlaeBridgeMessage(BridgeWireMessage);

impl fmt::Debug for HlaeBridgeMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HlaeBridgeMessage")
            .field("session_token", &"[REDACTED]")
            .field("sequence", &self.0.sequence)
            .field("event", &self.0.event)
            .finish()
    }
}

impl HlaeBridgeMessage {
    #[must_use]
    pub fn new(token: &SessionToken, sequence: u64, event: HlaeBridgeEvent) -> Self {
        Self(BridgeWireMessage {
            session_token: token.as_hex(),
            sequence,
            event,
        })
    }

    /// Serializes this bounded authenticated bridge envelope.
    ///
    /// # Errors
    ///
    /// Returns an error when serialization fails or exceeds the message cap.
    pub fn encode(&self) -> Result<Vec<u8>, HlaeSessionProtocolError> {
        let bytes = serde_json::to_vec(&self.0).map_err(HlaeSessionProtocolError::Encode)?;
        if bytes.len() > HLAE_SESSION_MAX_MESSAGE_BYTES {
            return Err(HlaeSessionProtocolError::MessageTooLarge {
                actual: bytes.len(),
                maximum: HLAE_SESSION_MAX_MESSAGE_BYTES,
            });
        }
        Ok(bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BridgeControlObserverWire {
    steam_id64: String,
    spectator_slot: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum BridgeControlWire {
    AdvanceTake {
        take_index: u32,
        verified_total_ticks: u32,
        seek_target_tick: u32,
        max_start_overshoot_ticks: u32,
        capture_start_tick: u32,
        capture_end_tick: u32,
        max_end_overshoot_ticks: u32,
        observer: Option<BridgeControlObserverWire>,
    },
    FinishSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BridgeControlWireMessage {
    session_token: String,
    sequence: u64,
    control: BridgeControlWire,
}

/// Authenticated server-to-bridge control envelope. Its constructors expose
/// only the two protocol operations required by a persistent capture session;
/// arbitrary console text cannot be represented by this type.
#[derive(Clone, PartialEq, Eq)]
pub struct HlaeBridgeControlMessage(BridgeControlWireMessage);

impl fmt::Debug for HlaeBridgeControlMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HlaeBridgeControlMessage")
            .field("session_token", &"[REDACTED]")
            .field("sequence", &self.0.sequence)
            .field("control", &self.0.control)
            .finish()
    }
}

impl HlaeBridgeControlMessage {
    /// Creates the only control capable of advancing a loaded Demo to another
    /// bounded take. All command text is compiled locally by the bridge from
    /// these validated numeric and identity facts.
    ///
    /// # Errors
    ///
    /// Returns an error for zero-based/zero-sequence envelopes, which are not
    /// valid after the initial take has completed.
    pub fn advance_take(
        token: &SessionToken,
        sequence: u64,
        take_index: u32,
        ticks: CaptureTickContract,
        observer: Option<CaptureObserverContract>,
    ) -> Result<Self, HlaeSessionProtocolError> {
        validate_control_position(sequence, Some(take_index))?;
        Ok(Self(BridgeControlWireMessage {
            session_token: token.as_hex(),
            sequence,
            control: BridgeControlWire::AdvanceTake {
                take_index,
                verified_total_ticks: ticks.verified_total_ticks(),
                seek_target_tick: ticks.seek_target_tick(),
                max_start_overshoot_ticks: ticks.max_start_overshoot_ticks(),
                capture_start_tick: ticks.capture_start_tick(),
                capture_end_tick: ticks.capture_end_tick(),
                max_end_overshoot_ticks: ticks.max_end_overshoot_ticks(),
                observer: observer.map(|observer| BridgeControlObserverWire {
                    steam_id64: observer.steam_id64().to_string(),
                    spectator_slot: observer.spectator_slot(),
                }),
            },
        }))
    }

    /// Creates the only terminal control accepted by the bridge.
    ///
    /// # Errors
    ///
    /// Returns an error for sequence zero.
    pub fn finish_session(
        token: &SessionToken,
        sequence: u64,
    ) -> Result<Self, HlaeSessionProtocolError> {
        validate_control_position(sequence, None)?;
        Ok(Self(BridgeControlWireMessage {
            session_token: token.as_hex(),
            sequence,
            control: BridgeControlWire::FinishSession,
        }))
    }

    /// Serializes this bounded authenticated control envelope.
    ///
    /// # Errors
    ///
    /// Returns an error when serialization fails or exceeds the message cap.
    pub fn encode(&self) -> Result<Vec<u8>, HlaeSessionProtocolError> {
        let bytes = serde_json::to_vec(&self.0).map_err(HlaeSessionProtocolError::Encode)?;
        if bytes.len() > HLAE_SESSION_MAX_MESSAGE_BYTES {
            return Err(HlaeSessionProtocolError::MessageTooLarge {
                actual: bytes.len(),
                maximum: HLAE_SESSION_MAX_MESSAGE_BYTES,
            });
        }
        Ok(bytes)
    }
}

fn validate_control_position(
    sequence: u64,
    take_index: Option<u32>,
) -> Result<(), HlaeSessionProtocolError> {
    if sequence == 0
        || take_index
            .is_some_and(|take_index| take_index == 0 || take_index >= HLAE_SESSION_MAX_TAKES)
    {
        return Err(HlaeSessionProtocolError::InvalidControlEnvelope);
    }
    Ok(())
}
