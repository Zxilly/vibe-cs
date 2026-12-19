use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::HlaeScenePresentation;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeInstallation {
    pub root: PathBuf,
    pub executable: PathBuf,
    pub source2_hook: PathBuf,
    pub source: HlaeDiscoverySource,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HlaeDiscoverySource {
    Managed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeDiscovery {
    pub installation: Option<HlaeInstallation>,
    pub checked_locations: Vec<PathBuf>,
    pub messages: Vec<String>,
}

/// Whether a compiled plan only draws its camera paths or records frames.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HlaePlanMode {
    /// Loads and draws camera paths without starting a recording.
    Preview,
    /// Records lossless image sequences and optional WAV audio.
    Capture,
}

/// How camera positions are interpolated between two keyframes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum PositionInterpolation {
    Linear,
    LinearWithFov,
    Cubic,
}

/// How camera orientations are interpolated between two keyframes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RotationInterpolation {
    SphericalLinear,
    SphericalCubic,
}

/// A camera location in CS2 world coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CameraPosition {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// A camera orientation in degrees.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CameraRotation {
    pub pitch: f64,
    pub yaw: f64,
    pub roll: f64,
}

/// One sampled camera state, anchored to a demo tick.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CameraKeyframe {
    pub tick: u64,
    pub position: CameraPosition,
    pub rotation: CameraRotation,
    /// Horizontal field of view at this keyframe, in degrees.
    pub fov: f64,
}

/// One camera path covering a closed tick window.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CameraShot {
    /// Stable ASCII identifier used only to derive artifact file names.
    pub id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub position_interpolation: PositionInterpolation,
    pub rotation_interpolation: RotationInterpolation,
    pub keyframes: Vec<CameraKeyframe>,
}

/// The image streams HLAE writes for a capture.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct CaptureLayers {
    /// Final game presentation, including Panorama UI when visible.
    pub screen: bool,
    /// A normal stream captured before Panorama UI.
    pub world: bool,
    /// A floating-point, grayscale linear depth stream.
    pub depth: bool,
}

impl Default for CaptureLayers {
    fn default() -> Self {
        Self {
            screen: true,
            world: false,
            depth: false,
        }
    }
}

/// Resolution, frame rate and streams for one capture.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct CaptureSettings {
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub record_wav: bool,
    pub layers: CaptureLayers,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            fps: 60,
            width: 1920,
            height: 1080,
            record_wav: true,
            layers: CaptureLayers::default(),
        }
    }
}

/// The closed camera-plan contract. This is exactly what an HLAE proposal
/// preview carries in `typed_plan`, and exactly what an export compiles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct HlaePlan {
    pub mode: HlaePlanMode,
    /// Tick rate parsed from the selected demo. Camera times are derived from
    /// this evidence instead of assuming a 64 tick demo.
    pub tick_rate: f64,
    /// Existing local `.dem` file selected by the user.
    pub demo_path: PathBuf,
    /// Absolute output directory consumed by HLAE's recording system.
    pub output_directory: PathBuf,
    /// Number of demo ticks to seek before the first scheduled command.
    pub pre_roll_ticks: u64,
    pub capture: CaptureSettings,
    /// Radar, HUD, flash and voice for the whole capture. These four controls
    /// describe the recorded scene rather than the camera, so an observer take
    /// honours them exactly as a first-person take does.
    ///
    /// `#[serde(default)]` keeps every plan document written before the field
    /// existed readable, and the default is the neutral, unchanged scene.
    #[serde(default)]
    pub presentation: HlaeScenePresentation,
    pub shots: Vec<CameraShot>,
}

/// The closed set of non-blocking review notices a plan can raise.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HlaeNoticeCode {
    ShortKeyframeGap,
    ShotGap,
    PreviewDoesNotRecord,
    CaptureProducesImageSequences,
    CameraRequiresInGameReview,
}

/// One review notice. The English `message` is the free half; `code` is what a
/// client looks up.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeNotice {
    pub code: HlaeNoticeCode,
    pub message: String,
    /// The shot this notice speaks about, when it speaks about only one.
    pub shot_id: Option<String>,
}

/// One file a compiled plan would write, with its full contents.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GeneratedArtifact {
    pub path: PathBuf,
    pub media_type: String,
    pub contents: String,
}

/// A dry-run bundle: every artifact a plan would produce, before anything is
/// written. This is what an HLAE proposal preview carries in `compiled_preview`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompiledHlaePlan {
    pub mode: HlaePlanMode,
    pub first_tick: u64,
    pub last_tick: u64,
    pub bootstrap_config: GeneratedArtifact,
    pub command_system: GeneratedArtifact,
    pub camera_paths: Vec<GeneratedArtifact>,
    pub notices: Vec<HlaeNotice>,
}

/// Trusted local inputs used to build a typed HLAE launch profile.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeLaunchInputs {
    pub installation: HlaeInstallation,
    pub game_executable: PathBuf,
    /// Existing Steam client executable used to reproduce HLAE's official
    /// Source 2 launch environment without relying on inherited variables.
    pub steam_executable: PathBuf,
    /// Existing active Steam user's CS2 configuration directory. Managed
    /// launches snapshot this directory into their disposable HLAE root and
    /// never write through to the source.
    #[serde(default)]
    pub user_config_directory: Option<PathBuf>,
    pub resolution: LaunchResolution,
}

/// Values to enter into HLAE's official CS2 launcher / custom loader UI.
///
/// Arguments remain separate values so downstream callers do not need a shell.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeLaunchProfile {
    pub hlae_executable: PathBuf,
    pub hook_library: PathBuf,
    pub game_executable: PathBuf,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub safety: HlaeSafetyPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeSafetyPolicy {
    pub insecure_mode_required: bool,
    pub vac_servers_prohibited: bool,
    pub demo_playback_only: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LaunchResolution {
    pub width: u32,
    pub height: u32,
}
