use std::{fs, path::Path, time::Duration};

use vibe_cs_hlae::HlaeError;
use vibe_cs_platform_windows::{PlatformError, ProcessCancellation};

use crate::{HlaeTakeMp4EncodeError, HlaeTakeMp4EncodeEvidence};

use super::{
    HLAE_ENCODED_OUTPUT_FILE,
    types::{RuntimeHlaeSessionError, RuntimeHlaeSessionRequest},
    user_config::metadata_is_reparse_point,
};

const FAILED_JOB_CLEANUP_ATTEMPTS: usize = 20;
const FAILED_JOB_CLEANUP_RETRY_INTERVAL: Duration = Duration::from_millis(100);

pub(super) async fn cleanup_failed_session(
    request: &RuntimeHlaeSessionRequest,
) -> Result<(), RuntimeHlaeSessionError> {
    if request.managed_job_root.exists() {
        let metadata = fs::symlink_metadata(&request.managed_job_root).map_err(|source| {
            RuntimeHlaeSessionError::Io {
                operation: "revalidating failed managed job at",
                path: request.managed_job_root.clone(),
                source,
            }
        })?;
        if metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&metadata)
            || !metadata.is_dir()
        {
            return Err(HlaeError::InvalidPlan(
                "failed managed job changed to a linked or non-directory path".to_owned(),
            )
            .into());
        }
        let parent = request
            .managed_job_root
            .parent()
            .ok_or_else(|| HlaeError::InvalidPlan("managed job root lost its parent".to_owned()))?;
        let canonical_parent =
            dunce::canonicalize(parent).map_err(|source| RuntimeHlaeSessionError::Io {
                operation: "canonicalizing managed job parent at",
                path: parent.to_path_buf(),
                source,
            })?;
        let canonical_job = dunce::canonicalize(&request.managed_job_root).map_err(|source| {
            RuntimeHlaeSessionError::Io {
                operation: "canonicalizing failed managed job at",
                path: request.managed_job_root.clone(),
                source,
            }
        })?;
        if canonical_job.parent() != Some(canonical_parent.as_path()) {
            return Err(HlaeError::InvalidPlan(
                "failed managed job is no longer the claimed direct child".to_owned(),
            )
            .into());
        }
        for attempt in 0..=FAILED_JOB_CLEANUP_ATTEMPTS {
            match fs::remove_dir_all(&canonical_job) {
                Ok(()) => return Ok(()),
                Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(source) if attempt < FAILED_JOB_CLEANUP_ATTEMPTS => {
                    tokio::time::sleep(FAILED_JOB_CLEANUP_RETRY_INTERVAL).await;
                    if !canonical_job.exists() {
                        return Ok(());
                    }
                    drop(source);
                }
                Err(source) => {
                    return Err(RuntimeHlaeSessionError::Io {
                        operation: "removing failed managed job at",
                        path: canonical_job,
                        source,
                    });
                }
            }
        }
    }
    Ok(())
}

pub(super) fn remove_owned_output(path: &Path) -> Result<(), RuntimeHlaeSessionError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(RuntimeHlaeSessionError::Io {
            operation: "removing unpublished failed session output at",
            path: path.to_path_buf(),
            source,
        }),
    }
}

pub(super) async fn remove_completed_encode_output(
    encode_task: &mut tokio::task::JoinHandle<
        Result<HlaeTakeMp4EncodeEvidence, HlaeTakeMp4EncodeError>,
    >,
    cancellation_grace: Duration,
    expected_output: &Path,
    expected_partial_output: &Path,
) -> Result<(), RuntimeHlaeSessionError> {
    let Ok(joined) = tokio::time::timeout(cancellation_grace, &mut *encode_task).await else {
        // `spawn_blocking` work already in flight cannot be synchronously
        // killed by Tokio. Abort detaches the join handle; the cancelled
        // encoder can only touch its job-local staging path, which the
        // session cleanup lease owns. It can never publish the final MP4.
        encode_task.abort();
        let _ = remove_owned_output(expected_output);
        let _ = remove_owned_output(expected_partial_output);
        return Err(RuntimeHlaeSessionError::CancellationTimedOut {
            phase: "finishing the native encoder",
            timeout: cancellation_grace,
        });
    };
    joined.map_err(|error| RuntimeHlaeSessionError::EncoderTask(error.to_string()))??;
    remove_owned_output(expected_output)?;
    remove_owned_output(expected_partial_output)
}

pub(super) fn publish_staged_output(
    job_root: &Path,
    staged_output: &Path,
    final_output: &Path,
    cancellation: &ProcessCancellation,
) -> Result<(), RuntimeHlaeSessionError> {
    if staged_output != job_root.join(HLAE_ENCODED_OUTPUT_FILE) {
        return Err(HlaeError::InvalidPlan(
            "native encoder returned an output outside its fixed job-local staging path".to_owned(),
        )
        .into());
    }
    let job_metadata =
        fs::symlink_metadata(job_root).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "revalidating managed job before MP4 publication at",
            path: job_root.to_path_buf(),
            source,
        })?;
    let staged_metadata =
        fs::symlink_metadata(staged_output).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "revalidating staged MP4 before publication at",
            path: staged_output.to_path_buf(),
            source,
        })?;
    if job_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&job_metadata)
        || !job_metadata.is_dir()
        || staged_metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&staged_metadata)
        || !staged_metadata.is_file()
    {
        return Err(HlaeError::InvalidPlan(
            "managed job and staged MP4 must remain regular non-link paths before publication"
                .to_owned(),
        )
        .into());
    }
    let canonical_job =
        dunce::canonicalize(job_root).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing managed job before MP4 publication at",
            path: job_root.to_path_buf(),
            source,
        })?;
    let canonical_staged =
        dunce::canonicalize(staged_output).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing staged MP4 before publication at",
            path: staged_output.to_path_buf(),
            source,
        })?;
    if canonical_staged.parent() != Some(canonical_job.as_path()) {
        return Err(HlaeError::InvalidPlan(
            "staged MP4 escaped the fixed managed job directory".to_owned(),
        )
        .into());
    }
    if cancellation.is_cancelled() {
        return Err(PlatformError::Cancelled { process_id: None }.into());
    }
    fs::hard_link(&canonical_staged, final_output).map_err(|source| {
        RuntimeHlaeSessionError::Io {
            operation: "publishing verified MP4 without clobber at",
            path: final_output.to_path_buf(),
            source,
        }
    })?;
    if cancellation.is_cancelled() {
        remove_owned_output(final_output)?;
        return Err(PlatformError::Cancelled { process_id: None }.into());
    }
    if let Err(source) = fs::remove_file(&canonical_staged) {
        let primary = RuntimeHlaeSessionError::Io {
            operation: "removing job-local MP4 after publication at",
            path: canonical_staged,
            source,
        };
        return match remove_owned_output(final_output) {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(RuntimeHlaeSessionError::Cleanup {
                primary: primary.to_string(),
                cleanup: cleanup.to_string(),
            }),
        };
    }
    Ok(())
}

pub(super) fn remove_successful_capture_tree(
    job_root: &Path,
    take_directory: &Path,
    published_output: &Path,
) -> Result<(), RuntimeHlaeSessionError> {
    let capture_directory = job_root.join("capture");
    for (path, label) in [
        (job_root, "managed job"),
        (capture_directory.as_path(), "capture directory"),
        (take_directory, "bound take"),
    ] {
        let metadata =
            fs::symlink_metadata(path).map_err(|source| RuntimeHlaeSessionError::Io {
                operation: "revalidating successful capture tree at",
                path: path.to_path_buf(),
                source,
            })?;
        if metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&metadata)
            || !metadata.is_dir()
        {
            return Err(HlaeError::InvalidPlan(format!(
                "{label} changed to a linked or non-directory path before cleanup"
            ))
            .into());
        }
    }
    let canonical_job =
        dunce::canonicalize(job_root).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing successful managed job at",
            path: job_root.to_path_buf(),
            source,
        })?;
    let canonical_capture =
        dunce::canonicalize(&capture_directory).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing successful capture directory at",
            path: capture_directory.clone(),
            source,
        })?;
    let canonical_take =
        dunce::canonicalize(take_directory).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing successful HLAE take at",
            path: take_directory.to_path_buf(),
            source,
        })?;
    let canonical_output =
        dunce::canonicalize(published_output).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "canonicalizing published MP4 at",
            path: published_output.to_path_buf(),
            source,
        })?;
    if canonical_capture.parent() != Some(canonical_job.as_path())
        || canonical_take.parent() != Some(canonical_capture.as_path())
        || canonical_output.starts_with(&canonical_capture)
    {
        return Err(HlaeError::InvalidPlan(
            "successful capture cleanup escaped its fixed job/capture/take hierarchy".to_owned(),
        )
        .into());
    }

    let mut found_bound_take = false;
    for take_entry in
        fs::read_dir(&canonical_capture).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "enumerating successful capture directory at",
            path: canonical_capture.clone(),
            source,
        })?
    {
        let take_entry = take_entry.map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "reading successful capture entry at",
            path: canonical_capture.clone(),
            source,
        })?;
        let take_metadata = fs::symlink_metadata(take_entry.path()).map_err(|source| {
            RuntimeHlaeSessionError::Io {
                operation: "revalidating successful capture entry at",
                path: take_entry.path(),
                source,
            }
        })?;
        if take_metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&take_metadata)
            || !take_metadata.is_dir()
        {
            return Err(HlaeError::InvalidPlan(
                "successful capture contains a linked or non-directory take".to_owned(),
            )
            .into());
        }
        let canonical_entry = dunce::canonicalize(take_entry.path()).map_err(|source| {
            RuntimeHlaeSessionError::Io {
                operation: "canonicalizing successful capture entry at",
                path: take_entry.path(),
                source,
            }
        })?;
        if canonical_entry.parent() != Some(canonical_capture.as_path()) {
            return Err(HlaeError::InvalidPlan(
                "successful capture take escaped its managed directory".to_owned(),
            )
            .into());
        }
        found_bound_take |= canonical_entry == canonical_take;
        validate_successful_take_entries(&canonical_entry)?;
    }
    if !found_bound_take {
        return Err(HlaeError::InvalidPlan(
            "successful capture directory lost its bound take".to_owned(),
        )
        .into());
    }
    fs::remove_dir_all(&canonical_capture).map_err(|source| RuntimeHlaeSessionError::Io {
        operation: "removing encoded HLAE capture tree at",
        path: canonical_capture,
        source,
    })
}

/// Revalidates the disposable HLAE take immediately before removing it.
///
/// HLAE's classic screen stream may be written directly in the take root,
/// while named render passes are written one directory below it. Both forms
/// are owned by the capture session. Nested directories deeper than one stream
/// level remain rejected so cleanup cannot follow an unexpected tree.
fn validate_successful_take_entries(take_directory: &Path) -> Result<(), RuntimeHlaeSessionError> {
    for entry in fs::read_dir(take_directory).map_err(|source| RuntimeHlaeSessionError::Io {
        operation: "enumerating successful HLAE take at",
        path: take_directory.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "reading successful HLAE take entry at",
            path: take_directory.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).map_err(|source| RuntimeHlaeSessionError::Io {
                operation: "revalidating successful HLAE take entry at",
                path: path.clone(),
                source,
            })?;
        if metadata.file_type().is_symlink() || metadata_is_reparse_point(&metadata) {
            return Err(HlaeError::InvalidPlan(
                "successful HLAE take contains a linked entry".to_owned(),
            )
            .into());
        }
        if metadata.is_dir() {
            validate_successful_hlae_stream(&path)?;
        } else if !metadata.is_file() {
            return Err(HlaeError::InvalidPlan(
                "successful HLAE take contains a non-file entry".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}

fn validate_successful_hlae_stream(stream_directory: &Path) -> Result<(), RuntimeHlaeSessionError> {
    for entry in fs::read_dir(stream_directory).map_err(|source| RuntimeHlaeSessionError::Io {
        operation: "enumerating successful HLAE render pass at",
        path: stream_directory.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "reading successful HLAE render pass entry at",
            path: stream_directory.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).map_err(|source| RuntimeHlaeSessionError::Io {
                operation: "revalidating successful HLAE render pass entry at",
                path: path.clone(),
                source,
            })?;
        if metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&metadata)
            || !metadata.is_file()
        {
            return Err(HlaeError::InvalidPlan(
                "successful HLAE render pass contains a linked or non-file entry".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}
