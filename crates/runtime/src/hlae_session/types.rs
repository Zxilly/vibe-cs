use std::{fmt, path::PathBuf, time::Duration};

use vibe_cs_hlae::{
    CaptureObserverContract, CaptureSettings, GeneratedArtifact, HlaeBundleLaunchInputs,
    HlaeCustomLoaderInvocation, HlaeError, HlaeFrameCountBounds, HlaePersistentPovCommands,
    HlaePlan, HlaePlayerPovCapturePlan, HlaeSessionMachine, HlaeSessionProtocolError,
    ObservedCaptureSpan, ObservedPlayerPov, SessionToken,
};
use vibe_cs_platform_windows::{
    HlaeDiskSpaceEvidence, HlaeDiskSpacePreflightError, NativeMp4VideoInspection,
    NativeMp4VideoSummary, PlatformError, ProcessCancellation,
};

use crate::{
    HlaeTakeMp4EncodeError, HlaeTakeStabilityError, HlaeTakeStabilityPolicy,
    RuntimeHlaeBridgeConnection, RuntimeHlaeBridgeError, RuntimeHlaeBridgeListener,
};

use super::backends::HlaeSessionProcess;

/// Bounded deadlines for one managed HLAE session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeHlaeSessionTimeouts {
    pub game_discovery: Duration,
    pub bridge_accept: Duration,
    pub bridge_receive: Duration,
    pub protocol: Duration,
    /// Maximum time granted to an in-process encoder after cancellation.
    pub cancellation_grace: Duration,
}

impl Default for RuntimeHlaeSessionTimeouts {
    fn default() -> Self {
        Self {
            game_discovery: Duration::from_secs(60),
            bridge_accept: Duration::from_secs(60),
            bridge_receive: Duration::from_secs(15),
            protocol: Duration::from_mins(10),
            cancellation_grace: Duration::from_secs(5),
        }
    }
}

/// Closed capture programs accepted by the managed runtime.
///
/// Player POV remains a distinct compiler product; it is never represented by
/// invented cinematic camera coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeHlaeCaptureProgram {
    Camera(HlaePlan),
    PlayerPov(HlaePlayerPovCapturePlan),
}

/// Complete request for one no-clobber, managed HLAE capture.
#[derive(Debug, Clone)]
pub struct RuntimeHlaeSessionRequest {
    pub job_id: uuid::Uuid,
    pub take_index: usize,
    pub capture_program: RuntimeHlaeCaptureProgram,
    pub launch_inputs: HlaeBundleLaunchInputs,
    pub verified_total_ticks: u32,
    /// A new, absent job directory whose existing parent is app-managed.
    pub managed_job_root: PathBuf,
    pub output_mp4: PathBuf,
    pub target_bitrate_bps: u32,
    pub max_start_overshoot_ticks: u32,
    pub max_end_overshoot_ticks: u32,
    pub take_stability: HlaeTakeStabilityPolicy,
    pub timeouts: RuntimeHlaeSessionTimeouts,
    pub cancellation: ProcessCancellation,
}

/// Durable evidence returned only after MP4 verification and process-tree
/// shutdown both succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeHlaeSessionEvidence {
    pub managed_job_root: PathBuf,
    pub artifact_manifest: PathBuf,
    pub loader_process_id: u32,
    pub game_process_id: u32,
    pub observed_capture_span: ObservedCaptureSpan,
    pub observer_evidence: Option<ObservedPlayerPov>,
    pub frame_count_bounds: HlaeFrameCountBounds,
    pub disk_space: HlaeDiskSpaceEvidence,
    pub mp4_summary: NativeMp4VideoSummary,
    pub mp4_inspection: NativeMp4VideoInspection,
}

/// Fail-closed outcomes from a managed HLAE session.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeHlaeSessionError {
    #[error(transparent)]
    Hlae(#[from] HlaeError),
    #[error(transparent)]
    Protocol(#[from] HlaeSessionProtocolError),
    #[error(transparent)]
    Bridge(#[from] RuntimeHlaeBridgeError),
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Stability(#[from] HlaeTakeStabilityError),
    #[error(transparent)]
    Encode(#[from] HlaeTakeMp4EncodeError),
    #[error(transparent)]
    DiskSpace(#[from] HlaeDiskSpacePreflightError),
    #[error("managed HLAE session I/O failed while {operation} {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("managed HLAE protocol did not finalize before its absolute deadline")]
    ProtocolTimedOut,
    #[error("managed HLAE session entered terminal state {0:?} before finalization")]
    UnexpectedTerminal(vibe_cs_hlae::HlaeSessionState),
    #[error("managed HLAE bridge reported failure: {0}")]
    BridgeReported(String),
    #[error("managed HLAE custom loader exited unsuccessfully with code {exit_code}")]
    LoaderExited { exit_code: i32 },
    #[error("managed HLAE encoder task failed: {0}")]
    EncoderTask(String),
    #[error("managed HLAE cancellation timed out while {phase} after {timeout:?}")]
    CancellationTimedOut {
        phase: &'static str,
        timeout: Duration,
    },
    #[error("managed HLAE session reached finalization without {0}")]
    MissingEvidence(&'static str),
    #[error("managed HLAE cleanup failed after {primary}: {cleanup}")]
    Cleanup { primary: String, cleanup: String },
}

#[derive(Debug)]
pub(super) struct CaptureProgramView {
    pub(super) kind: &'static str,
    pub(super) demo_path: PathBuf,
    pub(super) output_directory: PathBuf,
    pub(super) seek_tick: u32,
    pub(super) first_tick: u32,
    pub(super) last_tick: u32,
    pub(super) tick_rate: f64,
    pub(super) capture: CaptureSettings,
    pub(super) command_system: GeneratedArtifact,
    pub(super) auxiliary_artifacts: Vec<GeneratedArtifact>,
    pub(super) observer: Option<CaptureObserverContract>,
    pub(super) persistent_pov_commands: Option<HlaePersistentPovCommands>,
    pub(super) maximum_staging_bytes: u64,
}

#[derive(Debug)]
pub(super) struct PreparedHlaeSession {
    pub(super) listener: RuntimeHlaeBridgeListener,
    pub(super) invocation: HlaeCustomLoaderInvocation,
    pub(super) machine: HlaeSessionMachine,
    pub(super) bridge_context: HlaeBridgeLaunchContext,
    pub(super) manifest_path: PathBuf,
    pub(super) disk_space: HlaeDiskSpaceEvidence,
    pub(super) capture: CaptureSettings,
    pub(super) tick_rate: f64,
    pub(super) demo_path: PathBuf,
    pub(super) verified_total_ticks: u32,
    pub(super) persistent_commands: Option<HlaePersistentPovCommands>,
    pub(super) managed_config_contents: Vec<u8>,
}

#[derive(Debug)]
pub(super) struct ConnectedHlaeSession {
    pub(super) session_root: PathBuf,
    pub(super) machine: HlaeSessionMachine,
    pub(super) connection: RuntimeHlaeBridgeConnection,
    pub(super) token: SessionToken,
    pub(super) manifest_path: PathBuf,
    pub(super) disk_space: HlaeDiskSpaceEvidence,
    pub(super) capture: CaptureSettings,
    pub(super) tick_rate: f64,
    pub(super) protocol_origin: tokio::time::Instant,
    pub(super) loader_exit_seen: bool,
}

#[derive(Debug)]
pub(super) struct CompletedHlaeSession {
    pub(super) evidence: RuntimeHlaeSessionEvidence,
    pub(super) take_directory: PathBuf,
    pub(super) managed_config_contents: Vec<u8>,
    pub(super) machine: HlaeSessionMachine,
    pub(super) connection: RuntimeHlaeBridgeConnection,
    pub(super) token: SessionToken,
    pub(super) manifest_path: PathBuf,
    pub(super) disk_space: HlaeDiskSpaceEvidence,
    pub(super) capture: CaptureSettings,
    pub(super) tick_rate: f64,
    pub(super) demo_path: PathBuf,
    pub(super) verified_total_ticks: u32,
    pub(super) persistent_commands: Option<HlaePersistentPovCommands>,
    pub(super) protocol_origin: tokio::time::Instant,
    pub(super) loader_exit_seen: bool,
}

/// One authenticated process/socket/state machine retained between typed
/// takes. Construction is possible only through the orchestrator after the
/// first Take reached Finalizing and its MP4 was verified.
pub struct RuntimeHlaePersistentSession {
    pub(super) job_id: uuid::Uuid,
    pub(super) session_root: PathBuf,
    pub(super) connected: ConnectedHlaeSession,
    pub(super) process: Option<Box<dyn HlaeSessionProcess>>,
    pub(super) loader_process_id: u32,
    pub(super) game_process_id: u32,
    pub(super) demo_path: PathBuf,
    pub(super) verified_total_ticks: u32,
    pub(super) persistent_commands: HlaePersistentPovCommands,
    pub(super) launch_inputs: HlaeBundleLaunchInputs,
    pub(super) managed_config_contents: Vec<u8>,
    pub(super) timeouts: RuntimeHlaeSessionTimeouts,
    pub(super) cancellation: ProcessCancellation,
    pub(super) control_sequence: u64,
    pub(super) next_take_index: usize,
    pub(super) last_take_directory: PathBuf,
    pub(super) last_published_output: PathBuf,
}

impl fmt::Debug for RuntimeHlaePersistentSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeHlaePersistentSession")
            .field("job_id", &self.job_id)
            .field("session_root", &self.session_root)
            .field("loader_process_id", &self.loader_process_id)
            .field("game_process_id", &self.game_process_id)
            .field("next_take_index", &self.next_take_index)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct HlaeBridgeLaunchContext {
    pub(super) endpoint: String,
    pub(super) token: SessionToken,
    pub(super) demo_path: PathBuf,
    pub(super) capture_directory: PathBuf,
    pub(super) capture_start_tick: u32,
    pub(super) capture_end_tick: u32,
    pub(super) seek_target_tick: u32,
    pub(super) verified_total_ticks: u32,
    pub(super) expected_observer_steam_id64: Option<String>,
}
