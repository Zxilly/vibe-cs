//! End-to-end orchestration for one application-managed offline HLAE session.

mod artifacts;
mod backends;
mod cleanup;
mod drive;
mod orchestrator;
mod prepare;
mod types;
mod user_config;
mod validation;

#[cfg(test)]
mod tests;

pub use orchestrator::RuntimeHlaeSessionOrchestrator;
pub(crate) use types::RuntimeHlaePersistentSession;
pub use types::{
    RuntimeHlaeCaptureProgram, RuntimeHlaeSessionError, RuntimeHlaeSessionEvidence,
    RuntimeHlaeSessionRequest, RuntimeHlaeSessionTimeouts,
};
pub(crate) use user_config::{read_display_gamma, snapshot_cs2_user_config};

pub(super) const RUNTIME_HLAE_SESSION_MANIFEST_FILE: &str = "vibe_cs_session_manifest.json";
pub(super) const HLAE_ENCODED_OUTPUT_FILE: &str = "encoded-output.mp4";
pub(super) const HLAE_PARTIAL_OUTPUT_FILE: &str = ".encoded-output.partial.mp4";
