use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use vibe_cs_hlae::{
    HlaeCaptureArtifactError, HlaeTakeExpectation, HlaeTakeInventory, inspect_hlae_take,
};
use vibe_cs_platform_windows::ProcessCancellation;

/// Bounded polling policy used after HLAE reports `recordEnd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HlaeTakeStabilityPolicy {
    /// Delay between direct-directory observations.
    pub poll_interval: Duration,
    /// Number of post-baseline polls that must remain unchanged.
    pub required_unchanged_polls: usize,
    /// Absolute limit for the complete stabilization attempt.
    pub timeout: Duration,
}

impl Default for HlaeTakeStabilityPolicy {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_millis(250),
            required_unchanged_polls: 4,
            timeout: Duration::from_secs(30),
        }
    }
}

/// Fail-closed outcomes from waiting for HLAE's files to finish flushing.
#[derive(Debug, thiserror::Error)]
pub enum HlaeTakeStabilityError {
    #[error("invalid HLAE take stability policy: {0}")]
    InvalidPolicy(String),
    #[error("HLAE take stabilization was cancelled")]
    Cancelled,
    #[error("HLAE take did not stabilize within {timeout:?}")]
    TimedOut { timeout: Duration },
    #[error(transparent)]
    Capture(#[from] HlaeCaptureArtifactError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum HlaeTakeSnapshotKind {
    Frame(usize),
    Audio,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct HlaeTakeSnapshotEntry {
    name: String,
    kind: HlaeTakeSnapshotKind,
    byte_length: u64,
    modified_at: SystemTime,
}

/// Waits until an HLAE take and all of its image streams have stopped changing on disk.
///
/// HLAE emits `recordEnd` before its final `endmovie`/capture flush completes,
/// so callers must cross this boundary before opening frames for encoding.
/// Root audio and frames plus each named stream directory are observed. Once
/// stable, the existing strict take inspector supplies the returned inventory.
///
/// # Errors
///
/// Returns an error for an invalid policy, cancellation, timeout, unsafe path
/// or entry type, unexpected artifact, or a stable but invalid take.
pub async fn wait_for_stable_hlae_take(
    managed_output_root: &Path,
    take_directory: &Path,
    expectation: HlaeTakeExpectation,
    policy: HlaeTakeStabilityPolicy,
    cancellation: &ProcessCancellation,
) -> Result<HlaeTakeInventory, HlaeTakeStabilityError> {
    validate_hlae_take_stability_policy(policy)?;
    if cancellation.is_cancelled() {
        return Err(HlaeTakeStabilityError::Cancelled);
    }

    let deadline = tokio::time::Instant::now() + policy.timeout;
    let mut previous = snapshot_hlae_take(managed_output_root, take_directory, expectation)?;
    let mut unchanged_polls = 0_usize;
    loop {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(HlaeTakeStabilityError::Cancelled),
            () = tokio::time::sleep_until(deadline) => {
                return Err(HlaeTakeStabilityError::TimedOut { timeout: policy.timeout });
            }
            () = tokio::time::sleep(policy.poll_interval) => {}
        }
        if cancellation.is_cancelled() {
            return Err(HlaeTakeStabilityError::Cancelled);
        }
        let current = snapshot_hlae_take(managed_output_root, take_directory, expectation)?;
        if current == previous {
            unchanged_polls = unchanged_polls.saturating_add(1);
        } else {
            unchanged_polls = 0;
            previous = current;
        }
        if unchanged_polls >= policy.required_unchanged_polls {
            if cancellation.is_cancelled() {
                return Err(HlaeTakeStabilityError::Cancelled);
            }
            return inspect_hlae_take(managed_output_root, take_directory, expectation)
                .map_err(Into::into);
        }
    }
}

fn validate_hlae_take_stability_policy(
    policy: HlaeTakeStabilityPolicy,
) -> Result<(), HlaeTakeStabilityError> {
    const MAXIMUM_TIMEOUT: Duration = Duration::from_mins(5);
    const MAXIMUM_UNCHANGED_POLLS: usize = 1_024;
    if policy.poll_interval.is_zero() {
        return Err(HlaeTakeStabilityError::InvalidPolicy(
            "poll interval must be positive".to_owned(),
        ));
    }
    if policy.required_unchanged_polls == 0
        || policy.required_unchanged_polls > MAXIMUM_UNCHANGED_POLLS
    {
        return Err(HlaeTakeStabilityError::InvalidPolicy(format!(
            "unchanged poll count must be between 1 and {MAXIMUM_UNCHANGED_POLLS}"
        )));
    }
    if policy.timeout.is_zero() || policy.timeout > MAXIMUM_TIMEOUT {
        return Err(HlaeTakeStabilityError::InvalidPolicy(
            "timeout must be positive and no greater than five minutes".to_owned(),
        ));
    }
    let minimum_timeout = policy
        .poll_interval
        .checked_mul(u32::try_from(policy.required_unchanged_polls).map_err(|_| {
            HlaeTakeStabilityError::InvalidPolicy("unchanged poll count is unsupported".to_owned())
        })?)
        .ok_or_else(|| {
            HlaeTakeStabilityError::InvalidPolicy("stability window overflow".to_owned())
        })?;
    if policy.timeout < minimum_timeout {
        return Err(HlaeTakeStabilityError::InvalidPolicy(
            "timeout is shorter than the required stability window".to_owned(),
        ));
    }
    Ok(())
}

fn snapshot_hlae_take(
    managed_output_root: &Path,
    take_directory: &Path,
    expectation: HlaeTakeExpectation,
) -> Result<Vec<HlaeTakeSnapshotEntry>, HlaeTakeStabilityError> {
    let managed_metadata = fs::symlink_metadata(managed_output_root).map_err(capture_io)?;
    if managed_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&managed_metadata)
        || !managed_metadata.is_dir()
    {
        return capture_invalid("managed output root must be a regular non-link directory");
    }
    let take_metadata = fs::symlink_metadata(take_directory).map_err(capture_io)?;
    if take_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&take_metadata)
        || !take_metadata.is_dir()
    {
        return capture_invalid("HLAE take must be a regular non-link directory");
    }
    let managed_output_root = dunce::canonicalize(managed_output_root).map_err(capture_io)?;
    let take_directory = dunce::canonicalize(take_directory).map_err(capture_io)?;
    if take_directory == managed_output_root || !take_directory.starts_with(&managed_output_root) {
        return capture_invalid("take directory must be a strict descendant of the managed root");
    }

    let mut entries = Vec::new();
    let mut stream_count = 0_usize;
    for entry in fs::read_dir(&take_directory).map_err(capture_io)? {
        let entry = entry.map_err(capture_io)?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(capture_io)?;
        if metadata.file_type().is_symlink() || metadata_is_reparse_point(&metadata) {
            return capture_invalid(format!(
                "unexpected symlink take artifact: {}",
                entry.path().display()
            ));
        }
        let name = entry.file_name().into_string().map_err(|_| {
            HlaeTakeStabilityError::Capture(HlaeCaptureArtifactError::Invalid(
                "take artifact names must be UTF-8".to_owned(),
            ))
        })?;
        if metadata.is_dir() {
            stream_count += 1;
            if stream_count > 16 {
                return capture_invalid("HLAE take contains too many streams");
            }
            snapshot_hlae_stream(&entry.path(), &name, expectation, &mut entries)?;
            continue;
        }
        if !metadata.is_file() {
            return capture_invalid(format!(
                "unexpected non-file take artifact: {}",
                entry.path().display()
            ));
        }
        let kind = if name == "audio.wav" {
            HlaeTakeSnapshotKind::Audio
        } else {
            HlaeTakeSnapshotKind::Frame(parse_hlae_frame_name(&name)?)
        };
        entries.push(HlaeTakeSnapshotEntry {
            name,
            kind,
            byte_length: metadata.len(),
            modified_at: metadata.modified().map_err(capture_io)?,
        });
        if entries.len()
            > expectation
                .maximum_frames
                .saturating_mul(17)
                .saturating_add(1)
        {
            return capture_invalid("HLAE take exceeds its bounded direct-entry budget");
        }
    }
    entries.sort_unstable();
    Ok(entries)
}

fn snapshot_hlae_stream(
    directory: &Path,
    stream_name: &str,
    expectation: HlaeTakeExpectation,
    entries: &mut Vec<HlaeTakeSnapshotEntry>,
) -> Result<(), HlaeTakeStabilityError> {
    if stream_name.is_empty() || stream_name == "." || stream_name == ".." || stream_name.len() > 64
    {
        return capture_invalid(format!("invalid HLAE stream name: {stream_name:?}"));
    }
    let mut frame_count = 0_usize;
    for entry in fs::read_dir(directory).map_err(capture_io)? {
        let entry = entry.map_err(capture_io)?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(capture_io)?;
        if metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&metadata)
            || !metadata.is_file()
        {
            return capture_invalid(format!(
                "unexpected {stream_name} stream artifact: {}",
                entry.path().display()
            ));
        }
        let frame_name = entry.file_name().into_string().map_err(|_| {
            HlaeTakeStabilityError::Capture(HlaeCaptureArtifactError::Invalid(format!(
                "{stream_name} stream artifact names must be UTF-8"
            )))
        })?;
        let index = parse_hlae_frame_name(&frame_name)?;
        frame_count += 1;
        if frame_count > expectation.maximum_frames {
            return capture_invalid(format!("HLAE {stream_name} stream exceeds its frame limit"));
        }
        entries.push(HlaeTakeSnapshotEntry {
            name: format!("{stream_name}/{frame_name}"),
            kind: HlaeTakeSnapshotKind::Frame(index),
            byte_length: metadata.len(),
            modified_at: metadata.modified().map_err(capture_io)?,
        });
    }
    Ok(())
}

fn parse_hlae_frame_name(name: &str) -> Result<usize, HlaeTakeStabilityError> {
    let Some(stem) = name.strip_suffix(".tga") else {
        return capture_invalid(format!("unexpected take artifact: {name}"));
    };
    if stem.len() < 5 || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
        return capture_invalid(format!("invalid HLAE frame name: {name}"));
    }
    let index = stem.parse::<usize>().map_err(|_| {
        HlaeTakeStabilityError::Capture(HlaeCaptureArtifactError::Invalid(format!(
            "invalid HLAE frame index: {name}"
        )))
    })?;
    if format!("{index:05}") != stem {
        return capture_invalid(format!("non-canonical HLAE frame name: {name}"));
    }
    Ok(index)
}

fn capture_io(error: std::io::Error) -> HlaeTakeStabilityError {
    HlaeCaptureArtifactError::Io(error).into()
}

#[cfg(windows)]
fn metadata_is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn metadata_is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

fn capture_invalid<T>(message: impl Into<String>) -> Result<T, HlaeTakeStabilityError> {
    Err(HlaeTakeStabilityError::Capture(
        HlaeCaptureArtifactError::Invalid(message.into()),
    ))
}
