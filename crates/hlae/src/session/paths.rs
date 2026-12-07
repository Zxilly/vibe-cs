use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{
    HLAE_SESSION_MAX_FAILURE_REASON_BYTES, HLAE_SESSION_MAX_PATH_BYTES, HlaeSessionProtocolError,
    ValidatedCapturePaths,
};

pub(super) fn canonical_file(
    path: &Path,
    label: &str,
) -> Result<PathBuf, HlaeSessionProtocolError> {
    let canonical = fs::canonicalize(path)
        .map_err(|error| HlaeSessionProtocolError::InvalidPath(format!("{label} path: {error}")))?;
    if !canonical.is_file() {
        return Err(HlaeSessionProtocolError::InvalidPath(format!(
            "{label} path is not a file"
        )));
    }
    Ok(canonical)
}

pub(super) fn canonical_directory(
    path: &Path,
    label: &str,
) -> Result<PathBuf, HlaeSessionProtocolError> {
    let canonical = fs::canonicalize(path)
        .map_err(|error| HlaeSessionProtocolError::InvalidPath(format!("{label} path: {error}")))?;
    if !canonical.is_dir() {
        return Err(HlaeSessionProtocolError::InvalidPath(format!(
            "{label} path is not a directory"
        )));
    }
    Ok(canonical)
}

pub(super) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

pub(super) fn validate_failure_reason(reason: &str) -> Result<(), HlaeSessionProtocolError> {
    if reason.trim().is_empty()
        || reason.len() > HLAE_SESSION_MAX_FAILURE_REASON_BYTES
        || reason.chars().any(char::is_control)
    {
        return Err(HlaeSessionProtocolError::InvalidFailureReason);
    }
    Ok(())
}

pub(super) fn revalidate_capture_paths(
    paths: &ValidatedCapturePaths,
) -> Result<(), HlaeSessionProtocolError> {
    let demo = canonical_file(&paths.demo, "bound demo")?;
    let managed_output_root =
        canonical_directory(&paths.managed_output_root, "bound managed output root")?;
    let output_directory = canonical_directory(&paths.output_directory, "bound output directory")?;
    if demo != paths.demo
        || managed_output_root != paths.managed_output_root
        || output_directory != paths.output_directory
        || output_directory == managed_output_root
        || !output_directory.starts_with(&managed_output_root)
    {
        return Err(HlaeSessionProtocolError::InvalidPath(
            "capture paths changed after session verification".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_reported_path(
    reported: &str,
    expected: &Path,
) -> Result<(), HlaeSessionProtocolError> {
    if reported.is_empty()
        || reported.len() > HLAE_SESSION_MAX_PATH_BYTES
        || reported.chars().any(char::is_control)
    {
        return Err(HlaeSessionProtocolError::InvalidPath(
            "reported path is empty or exceeds protocol limits".into(),
        ));
    }
    let canonical = fs::canonicalize(reported).map_err(|error| {
        HlaeSessionProtocolError::InvalidPath(format!("reported path: {error}"))
    })?;
    if canonical != expected {
        return Err(HlaeSessionProtocolError::InvalidPath(
            "reported path does not match the verified session path".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_reported_take_directory(
    reported: &str,
    expected_capture_directory: &Path,
) -> Result<PathBuf, HlaeSessionProtocolError> {
    if reported.is_empty()
        || reported.len() > HLAE_SESSION_MAX_PATH_BYTES
        || reported.chars().any(char::is_control)
    {
        return Err(HlaeSessionProtocolError::InvalidPath(
            "reported take path is empty or exceeds protocol limits".into(),
        ));
    }
    let reported_path = Path::new(reported);
    let metadata = fs::symlink_metadata(reported_path).map_err(|error| {
        HlaeSessionProtocolError::InvalidPath(format!("reported take path: {error}"))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(HlaeSessionProtocolError::InvalidPath(
            "reported HLAE take must be a regular directory".into(),
        ));
    }
    let canonical = fs::canonicalize(reported_path).map_err(|error| {
        HlaeSessionProtocolError::InvalidPath(format!("reported take path: {error}"))
    })?;
    let valid_name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("take"))
        .is_some_and(|digits| {
            digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
        });
    if canonical.parent() != Some(expected_capture_directory) || !valid_name {
        return Err(HlaeSessionProtocolError::InvalidPath(
            "reported take must be a direct takeNNNN child of the verified capture directory"
                .into(),
        ));
    }
    Ok(canonical)
}

pub(super) fn revalidate_capture_take(take: Option<&Path>) -> Result<(), HlaeSessionProtocolError> {
    let expected = take.ok_or_else(|| {
        HlaeSessionProtocolError::InvalidPath("capture take was not bound".into())
    })?;
    let canonical = canonical_directory(expected, "bound HLAE take")?;
    if canonical != expected {
        return Err(HlaeSessionProtocolError::InvalidPath(
            "HLAE take path changed while recording".into(),
        ));
    }
    Ok(())
}
