use std::{
    fs::OpenOptions,
    io::{BufReader, Read, Write},
    path::Path,
};

use super::{DownloadCancellation, usize_limit};
use crate::{IntegrationError, IntegrationResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoDecompressionLimits {
    pub maximum_archive_bytes: u64,
    pub maximum_demo_bytes: u64,
}

impl Default for DemoDecompressionLimits {
    fn default() -> Self {
        Self {
            maximum_archive_bytes: 1024 * 1024 * 1024,
            maximum_demo_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

/// Decompresses a demo archive using conservative default limits.
///
/// # Errors
///
/// Returns an error for invalid paths, limits, compression, magic, or atomic publication.
pub fn decompress_bz2_archive(archive: &Path, output: &Path) -> IntegrationResult<()> {
    decompress_bz2_archive_with_limits(archive, output, DemoDecompressionLimits::default())
}

/// Streams a `BZip2` demo archive into a synchronized same-directory temporary file.
///
/// # Errors
///
/// Returns an error when compressed/expanded limits are exceeded, the decoded
/// magic is invalid, output exists, or any I/O/publication step fails.
pub fn decompress_bz2_archive_with_limits(
    archive: &Path,
    output: &Path,
    limits: DemoDecompressionLimits,
) -> IntegrationResult<()> {
    decompress_bz2_archive_cancellable(archive, output, limits, &DownloadCancellation::default())
}

/// Decompresses a replay while observing a cooperative cancellation token.
///
/// # Errors
///
/// Returns the same failures as [`decompress_bz2_archive_with_limits`] plus cancellation.
pub fn decompress_bz2_archive_cancellable(
    archive: &Path,
    output: &Path,
    limits: DemoDecompressionLimits,
    cancellation: &DownloadCancellation,
) -> IntegrationResult<()> {
    if limits.maximum_archive_bytes == 0 || limits.maximum_demo_bytes < 16 {
        return Err(IntegrationError::InvalidConfiguration(
            "demo decompression limits are invalid".to_owned(),
        ));
    }
    let archive_metadata = std::fs::metadata(archive).map_err(|source| IntegrationError::Io {
        path: archive.to_path_buf(),
        source,
    })?;
    if !archive_metadata.is_file()
        || archive_metadata.len() > limits.maximum_archive_bytes
        || archive
            .extension()
            .and_then(|value| value.to_str())
            .is_none_or(|value| !value.eq_ignore_ascii_case("bz2"))
    {
        return Err(IntegrationError::InvalidInput(
            "archive must be a bounded .bz2 file".to_owned(),
        ));
    }
    if output.exists()
        || output
            .extension()
            .and_then(|value| value.to_str())
            .is_none_or(|value| !value.eq_ignore_ascii_case("dem"))
    {
        return Err(IntegrationError::InvalidInput(
            "demo output must be a new .dem path".to_owned(),
        ));
    }
    let parent = output
        .parent()
        .filter(|path| path.is_dir())
        .ok_or_else(|| {
            IntegrationError::InvalidInput("demo output directory does not exist".to_owned())
        })?;
    let name = output
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            IntegrationError::InvalidInput("demo output has no valid file name".to_owned())
        })?;
    let temporary = parent.join(format!(".{name}.partial.{}", uuid::Uuid::new_v4()));
    if temporary.exists() {
        return Err(IntegrationError::InvalidInput(
            "temporary decompression path already exists".to_owned(),
        ));
    }

    let result =
        decompress_to_temporary(archive, &temporary, limits.maximum_demo_bytes, cancellation)
            .and_then(|()| {
                if output.exists() {
                    return Err(IntegrationError::InvalidInput(
                        "demo output appeared during decompression".to_owned(),
                    ));
                }
                std::fs::rename(&temporary, output).map_err(|source| IntegrationError::Io {
                    path: output.to_path_buf(),
                    source,
                })
            });
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn decompress_to_temporary(
    archive: &Path,
    temporary: &Path,
    maximum_demo_bytes: u64,
    cancellation: &DownloadCancellation,
) -> IntegrationResult<()> {
    if cancellation.is_cancelled() {
        return Err(IntegrationError::Cancelled);
    }
    let archive_file = std::fs::File::open(archive).map_err(|source| IntegrationError::Io {
        path: archive.to_path_buf(),
        source,
    })?;
    let mut decoder = bzip2::read::BzDecoder::new(BufReader::new(archive_file));
    let mut magic = [0_u8; 8];
    decoder
        .read_exact(&mut magic)
        .map_err(|source| IntegrationError::Io {
            path: archive.to_path_buf(),
            source,
        })?;
    if &magic != b"PBDEMS2\0" {
        return Err(IntegrationError::InvalidInput(
            "decompressed file is not a Source 2 demo".to_owned(),
        ));
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary)
        .map_err(|source| IntegrationError::Io {
            path: temporary.to_path_buf(),
            source,
        })?;
    output
        .write_all(&magic)
        .map_err(|source| IntegrationError::Io {
            path: temporary.to_path_buf(),
            source,
        })?;
    let mut written = u64::try_from(magic.len()).unwrap_or(u64::MAX);
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        if cancellation.is_cancelled() {
            return Err(IntegrationError::Cancelled);
        }
        let count = decoder
            .read(&mut buffer)
            .map_err(|source| IntegrationError::Io {
                path: archive.to_path_buf(),
                source,
            })?;
        if count == 0 {
            break;
        }
        written = written
            .checked_add(u64::try_from(count).unwrap_or(u64::MAX))
            .ok_or(IntegrationError::ResponseLimit(usize_limit(
                maximum_demo_bytes,
            )))?;
        if written > maximum_demo_bytes {
            return Err(IntegrationError::ResponseLimit(usize_limit(
                maximum_demo_bytes,
            )));
        }
        output
            .write_all(&buffer[..count])
            .map_err(|source| IntegrationError::Io {
                path: temporary.to_path_buf(),
                source,
            })?;
    }
    output.flush().map_err(|source| IntegrationError::Io {
        path: temporary.to_path_buf(),
        source,
    })?;
    output.sync_all().map_err(|source| IntegrationError::Io {
        path: temporary.to_path_buf(),
        source,
    })
}
