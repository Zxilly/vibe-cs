//! Production recording backend backed by one managed HLAE session and the
//! native Windows Media Foundation MP4 encoder.

mod backend;
mod clip_paths;
mod errors;
mod execution;
mod planning;
mod prepare;
mod roots;
mod runner;
#[cfg(test)]
mod tests;

pub use backend::HlaeRecordingBackend;
pub(crate) use clip_paths::{
    remove_managed_hlae_unpublished_clip, validate_managed_hlae_clip_path,
};
pub(crate) use planning::take_presentation;

const MANAGED_HLAE_JOB_DIRECTORY: &str = "hlae-jobs";
const RECORDED_CLIP_DIRECTORY: &str = "recordings";
const MANAGED_CAPTURE_BACKEND: &str = "managed_hlae_windows_mf";
const CAPTURE_SCHEDULER_OVERSHOOT_TICKS: u32 = 8;
const MINIMUM_NATIVE_BITRATE_BPS: u64 = 4_000_000;
const MAXIMUM_NATIVE_BITRATE_BPS: u64 = 80_000_000;
const SESSION_RUNNER_SHUTDOWN_MARGIN: std::time::Duration = std::time::Duration::from_millis(250);
