use std::{
    fs,
    path::{Path, PathBuf},
};

use uuid::Uuid;

use super::{
    timing::plan_hlae_sequence_timing,
    types::{
        HlaeSequenceTimingPlan, HlaeSequenceTimingRequest, MAX_NATIVE_MP4_BITRATE_BPS,
        MAX_NATIVE_MP4_HEIGHT, MAX_NATIVE_MP4_WIDTH, MIN_NATIVE_MP4_BITRATE_BPS,
        MIN_NATIVE_MP4_DIMENSION, NativeMp4VideoConfig,
    },
};
use crate::{PlatformError, PlatformResult};

pub(super) fn validate_native_mp4_config(
    config: NativeMp4VideoConfig,
) -> PlatformResult<(HlaeSequenceTimingPlan, usize)> {
    let timing_plan = plan_hlae_sequence_timing(HlaeSequenceTimingRequest {
        frame_count: config.frame_count,
        frame_rate: config.frame_rate,
        audio: None,
    })?;
    if config.width < MIN_NATIVE_MP4_DIMENSION
        || config.width > MAX_NATIVE_MP4_WIDTH
        || config.height < MIN_NATIVE_MP4_DIMENSION
        || config.height > MAX_NATIVE_MP4_HEIGHT
        || !config.width.is_multiple_of(2)
        || !config.height.is_multiple_of(2)
    {
        return Err(PlatformError::InvalidInput(format!(
            "native MP4 dimensions must be even and within {MIN_NATIVE_MP4_DIMENSION}x{MIN_NATIVE_MP4_DIMENSION} to {MAX_NATIVE_MP4_WIDTH}x{MAX_NATIVE_MP4_HEIGHT}"
        )));
    }
    if !(MIN_NATIVE_MP4_BITRATE_BPS..=MAX_NATIVE_MP4_BITRATE_BPS)
        .contains(&config.target_bitrate_bps)
    {
        return Err(PlatformError::InvalidInput(format!(
            "native MP4 target bitrate must be between {MIN_NATIVE_MP4_BITRATE_BPS} and {MAX_NATIVE_MP4_BITRATE_BPS} bits per second"
        )));
    }
    let expected_frame_bytes = u64::from(config.width)
        .checked_mul(u64::from(config.height))
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(|| {
            PlatformError::InvalidInput("BGRA frame byte length overflowed".to_owned())
        })?;
    u32::try_from(expected_frame_bytes).map_err(|_| {
        PlatformError::InvalidInput("BGRA frame is too large for Media Foundation".to_owned())
    })?;
    Ok((timing_plan, expected_frame_bytes))
}

pub(super) fn validate_new_mp4_paths(
    output_path: &Path,
    temporary_path: &Path,
) -> PlatformResult<(PathBuf, PathBuf)> {
    if !output_path.is_absolute() || output_path.file_name().is_none() {
        return Err(PlatformError::InvalidInput(
            "native MP4 output must be an absolute file path".to_owned(),
        ));
    }
    if !output_path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
    {
        return Err(PlatformError::InvalidInput(
            "native Media Foundation output must use the .mp4 extension".to_owned(),
        ));
    }
    if !temporary_path.is_absolute() || temporary_path.file_name().is_none() {
        return Err(PlatformError::InvalidInput(
            "native MP4 temporary output must be an absolute file path".to_owned(),
        ));
    }
    let temporary_name = temporary_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            PlatformError::InvalidInput(
                "native MP4 temporary output must have a Unicode file name".to_owned(),
            )
        })?;
    if !temporary_name.ends_with(".partial.mp4") {
        return Err(PlatformError::InvalidInput(
            "native MP4 temporary output must end with .partial.mp4".to_owned(),
        ));
    }

    let output_parent = output_path.parent().ok_or_else(|| {
        PlatformError::InvalidInput("native MP4 output has no parent directory".to_owned())
    })?;
    let temporary_parent = temporary_path.parent().ok_or_else(|| {
        PlatformError::InvalidInput(
            "native MP4 temporary output has no parent directory".to_owned(),
        )
    })?;
    let canonical_output_parent =
        canonical_non_reparse_directory(output_parent, "native MP4 output parent")?;
    let canonical_temporary_parent =
        canonical_non_reparse_directory(temporary_parent, "native MP4 temporary output parent")?;
    if canonical_output_parent != canonical_temporary_parent {
        return Err(PlatformError::InvalidInput(
            "native MP4 output and temporary output must share one canonical parent".to_owned(),
        ));
    }

    let output_path = canonical_output_parent.join(
        output_path
            .file_name()
            .expect("validated native MP4 output file name"),
    );
    let temporary_path = canonical_output_parent.join(
        temporary_path
            .file_name()
            .expect("validated native MP4 temporary file name"),
    );
    if paths_match_for_native_output(&output_path, &temporary_path) {
        return Err(PlatformError::InvalidInput(
            "native MP4 output and temporary output must be different files".to_owned(),
        ));
    }
    ensure_new_native_mp4_path(&output_path)?;
    ensure_new_native_mp4_path(&temporary_path)?;
    Ok((output_path, temporary_path))
}

fn canonical_non_reparse_directory(path: &Path, label: &str) -> PlatformResult<PathBuf> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(PlatformError::InvalidInput(format!(
                "{label} must be an existing non-reparse directory"
            )));
        }
        Err(error) => {
            return Err(crate::io_error("reading native MP4 parent", path, error));
        }
    };
    if !metadata.is_dir() || metadata_is_reparse_point(&metadata) {
        return Err(PlatformError::InvalidInput(format!(
            "{label} must be an existing non-reparse directory"
        )));
    }
    let canonical = fs::canonicalize(path)
        .map_err(|error| crate::io_error("canonicalizing native MP4 parent", path, error))?;
    let canonical_metadata = fs::symlink_metadata(&canonical).map_err(|error| {
        crate::io_error("reading canonical native MP4 parent", &canonical, error)
    })?;
    if !canonical_metadata.is_dir() || metadata_is_reparse_point(&canonical_metadata) {
        return Err(PlatformError::InvalidInput(format!(
            "{label} resolved to a reparse point or non-directory"
        )));
    }
    Ok(canonical)
}

fn metadata_is_reparse_point(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;

        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn paths_match_for_native_output(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn ensure_new_native_mp4_path(path: &Path) -> PlatformResult<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(PlatformError::InvalidInput(format!(
            "native MP4 destination already exists: {}",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(crate::io_error(
            "checking native MP4 destination",
            path,
            error,
        )),
    }
}

pub(super) fn native_mp4_temporary_path(output_path: &Path) -> PlatformResult<PathBuf> {
    let file_name = output_path.file_name().ok_or_else(|| {
        PlatformError::InvalidInput("native MP4 output has no file name".to_owned())
    })?;
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(file_name);
    temporary_name.push(format!(".{}.partial.mp4", Uuid::new_v4()));
    Ok(output_path.with_file_name(temporary_name))
}
