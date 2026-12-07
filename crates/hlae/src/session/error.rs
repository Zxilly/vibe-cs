use thiserror::Error;

use super::HlaeSessionState;

#[derive(Debug, Error)]
pub enum HlaeSessionProtocolError {
    #[error("operating system failed to generate an HLAE session token: {0}")]
    TokenGeneration(getrandom::Error),
    #[error("session token is {actual} bytes; at least {minimum} bytes are required")]
    TokenTooShort { actual: usize, minimum: usize },
    #[error("session token is {actual} bytes; maximum is {maximum} bytes")]
    TokenTooLong { actual: usize, maximum: usize },
    #[error("session token is not valid hexadecimal: {0}")]
    InvalidTokenEncoding(hex::FromHexError),
    #[error("invalid capture path: {0}")]
    InvalidPath(String),
    #[error("failed to encode HLAE bridge message: {0}")]
    Encode(serde_json::Error),
    #[error("failed to decode HLAE bridge message: {0}")]
    Decode(serde_json::Error),
    #[error("HLAE bridge message is {actual} bytes; maximum is {maximum}")]
    MessageTooLarge { actual: usize, maximum: usize },
    #[error("HLAE bridge message receive time moved backwards")]
    ReceiveTimeReordered,
    #[error("HLAE bridge exceeded {maximum} messages in {window_ms} ms")]
    RateLimitExceeded { maximum: usize, window_ms: u64 },
    #[error("HLAE bridge session token mismatch")]
    TokenMismatch,
    #[error("expected bridge sequence {expected}, got {actual}")]
    SequenceMismatch { expected: u64, actual: u64 },
    #[error("host event is not valid in the current HLAE session state")]
    InvalidHostTransition,
    #[error("bridge event is not valid in the current HLAE session state")]
    InvalidBridgeTransition,
    #[error("server-to-bridge control envelope is invalid")]
    InvalidControlEnvelope,
    #[error("process identifier must be non-zero")]
    InvalidProcessId,
    #[error("game hook identity was not bound exactly once")]
    InvalidHandshake,
    #[error("capture tick contract is invalid")]
    InvalidTickContract,
    #[error("demo or observed capture tick is outside the host-bound range")]
    InvalidTick,
    #[error("observed player POV does not match the parser-bound Steam identity")]
    InvalidObserverEvidence,
    #[error("failure reason is empty or exceeds protocol limits")]
    InvalidFailureReason,
    #[error("HLAE session is already terminal in state {0:?}")]
    TerminalState(HlaeSessionState),
}
