use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use vibe_cs_domain::DomainError;

/* ── typed responses ──────────────────────────────────────────────────────────
 *
 * This port answers `request(name, Value) -> Value`, so for a long time every
 * document below was built inline with `json!` and the only written-down record
 * of its shape was a hand-maintained type in `apps/web/src/shared/desktop/
 * dto.ts`. Nothing connected the two: renaming a key here left the TypeScript
 * saying the old name, and no diff went red.
 *
 * These structs are that record. The port still returns `Value` — the string
 * dispatch is a separate design question — but a `Value` may now only be built
 * by serialising one of these, so `cargo test` regenerates the bindings and CI
 * fails on drift, which is the property the hand-written types never had.
 */

/// Whether a managed CS2 playback can be launched, and what is missing if not.
///
/// Six booleans, and clippy is right that a struct of flags usually wants a
/// state machine — but this one describes a wire document the client already
/// reads field by field, and each flag is an independent probe (an executable
/// can be present while GSI is stale, and the reverse). Folding them into
/// variants would change the JSON, not the design.
#[expect(
    clippy::struct_excessive_bools,
    reason = "wire shape: independent probe results, not a state machine"
)]
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct DemoPlaybackStatus {
    pub(super) executable_available: bool,
    pub(super) executable: Option<String>,
    pub(super) gsi_installed: bool,
    pub(super) gsi_fresh: bool,
    pub(super) gsi_sequence: u64,
    pub(super) gsi_received_at: Option<DateTime<Utc>>,
    pub(super) map_name: Option<String>,
    pub(super) map_phase: Option<String>,
    pub(super) player_name: Option<String>,
    pub(super) player_activity: Option<String>,
    /// Mirrors `executable_available`: playback needs the executable, nothing
    /// else. GSI freshness gates the recording controls, not the launch.
    pub(super) ready_to_launch: bool,
    pub(super) gsi_ready: bool,
    pub(super) warnings: Vec<String>,
}

/// The launch a preflight would perform, with everything it verified first.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct DemoPlaybackPreflight {
    /// Always `true`: a preflight that is not ready is an error, not a body.
    pub(super) ready: bool,
    pub(super) executable: String,
    pub(super) demo_path: String,
    /// Equals `demo_path` until the launch stages a managed copy.
    pub(super) launch_path: String,
    pub(super) demo_size: u64,
    pub(super) demo_sha256: String,
    pub(super) arguments: Vec<String>,
    pub(super) managed_copy: bool,
    pub(super) status: DemoPlaybackStatus,
    pub(super) warnings: Vec<String>,
}

/// A started playback process.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct DemoPlaybackLaunch {
    /// Always `true`, for the same reason as `DemoPlaybackPreflight::ready`.
    pub(super) started: bool,
    pub(super) process_id: u32,
    /// Echoed from the request. Optional because the request is a free-form
    /// `Value` that is not required to carry one — the launch identifies the
    /// demo by path, not by id.
    #[ts(optional)]
    pub(super) demo_id: Option<String>,
    pub(super) preflight: DemoPlaybackPreflight,
}

/// The result of stopping playback, including stopping one already stopped.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct DemoPlaybackStop {
    /// Always `true`: after this call nothing managed is playing, whether or
    /// not this call is what ended it.
    pub(super) stopped: bool,
    pub(super) process_id: Option<u32>,
    pub(super) already_stopped: bool,
    /// The process ignored the graceful stop and was terminated.
    pub(super) forced_process_stop: bool,
}

/// What one share-code sync pass wrote.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct MatchHistorySyncResult {
    /// How many share codes this pass walked. A `usize` because it counts a
    /// vector this process built; the two below come from storage as `u64`.
    pub(super) synced: usize,
    pub(super) created: u64,
    /// Every match now stored for this Steam id, not just this pass's.
    pub(super) total: u64,
    pub(super) cursor_advanced: bool,
}

/// The reachability probe for the configured LLM.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct LlmTestResult {
    /// Always `true`: an unreachable provider answers with an error.
    pub(super) ok: bool,
    pub(super) provider: String,
    pub(super) model: String,
    pub(super) capabilities: LlmCapabilities,
}

/// What the provider's API supports, as probed.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct LlmCapabilities {
    pub(super) protocol: LlmProtocol,
    pub(super) chat: bool,
    pub(super) stream: bool,
    pub(super) tools: bool,
}

/// The wire protocol spoken to the provider. One variant today; it is an enum
/// rather than a string so adding a second one is a contract change the
/// TypeScript sees.
#[derive(Debug, Clone, Copy, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub(super) enum LlmProtocol {
    OpenaiChatCompletions,
}

/// Whether a crashed run left managed configuration behind.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub(super) struct RecoveryStatus {
    pub(super) recovery_required: bool,
    /// Present only when recovery is required.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(super) reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(super) backup_created_at: Option<DateTime<Utc>>,
    pub(super) affected_files: Vec<String>,
}

/// Serialise one of the typed responses above into the `Value` the port hands
/// back. None of them can actually fail — no non-string map keys, no NaN — but
/// the error is mapped rather than unwrapped so a future field cannot turn a
/// serialisation problem into a panic inside a request handler.
pub(super) fn typed_response<T: Serialize>(response: T) -> Result<Value, DomainError> {
    serde_json::to_value(response).map_err(|error| {
        DomainError::Internal(format!("integration response failed to serialise: {error}"))
    })
}

pub(super) fn playback_stopped_response(
    process_id: Option<u32>,
    already_stopped: bool,
    forced_process_stop: bool,
) -> Value {
    // Infallible for this shape, and the callers return it directly rather than
    // through `Result`, so a null here would be a bug that shows up as a body of
    // `null` — which is exactly how it would read: nothing was stopped.
    serde_json::to_value(DemoPlaybackStop {
        stopped: true,
        process_id,
        already_stopped,
        forced_process_stop,
    })
    .unwrap_or(Value::Null)
}
