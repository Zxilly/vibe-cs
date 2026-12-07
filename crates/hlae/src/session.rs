//! Authenticated protocol boundary for one managed HLAE capture session.
//!
//! Host lifecycle facts never cross the `mirv-script` WebSocket. The bridge
//! has its own small event vocabulary and an independent sequence space that
//! always starts at one.

mod bridge_ingest;
mod contracts;
mod error;
mod machine;
mod paths;
mod wire;

pub use contracts::{
    CaptureObserverContract, CaptureTickContract, ObservedCaptureSpan, ObservedPlayerPov,
    SessionToken, ValidatedCapturePaths,
};
pub use error::HlaeSessionProtocolError;
pub use machine::HlaeSessionMachine;
pub use wire::{
    HlaeBridgeControlMessage, HlaeBridgeEvent, HlaeBridgeMessage, HlaeHostEvent, HlaeSessionState,
};

pub const HLAE_SESSION_MIN_TOKEN_BYTES: usize = 16;
pub const HLAE_SESSION_MAX_TOKEN_BYTES: usize = 64;
pub const HLAE_SESSION_MAX_MESSAGE_BYTES: usize = 16 * 1_024;
pub const HLAE_SESSION_MAX_MESSAGES_PER_SECOND: usize = 120;
/// Maximum number of takes in one authenticated managed session.
pub const HLAE_SESSION_MAX_TAKES: u32 = 64;
pub const HLAE_SESSION_RATE_WINDOW_MS: u64 = 1_000;
pub const HLAE_SESSION_MAX_PATH_BYTES: usize = 1_024;
pub const HLAE_SESSION_MAX_TICK: u32 = i32::MAX as u32;
pub const HLAE_SESSION_MAX_FAILURE_REASON_BYTES: usize = 512;
/// `ObserverMode_t::OBS_MODE_IN_EYE` from the CS2 client schema. The managed
/// bridge reads this raw value through HLAE's `getObserverMode()` API.
pub const CS2_OBSERVER_MODE_IN_EYE: u8 = 2;
