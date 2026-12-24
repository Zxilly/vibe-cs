use std::{path::Path, time::Duration};

use vibe_cs_hlae::{
    HlaeCaptureArtifactError, HlaeTakeExpectation, HlaeTakeInventory, inspect_hlae_take,
    snapshot_hlae_take,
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
