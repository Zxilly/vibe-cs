use std::{
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use sha2::{Digest, Sha256};

use crate::{DemoError, DemoResult, io_error};

pub const SOURCE2_DEMO_MAGIC: &[u8; 8] = b"PBDEMS2\0";

#[derive(Debug, Clone, Copy)]
pub struct ValidationLimits {
    pub minimum_bytes: u64,
    pub maximum_bytes: u64,
}

impl Default for ValidationLimits {
    fn default() -> Self {
        Self {
            minimum_bytes: 16,
            maximum_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedDemo {
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Default)]
pub struct ParseCancellation(Arc<AtomicBool>);

impl ParseCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn check(&self) -> DemoResult<()> {
        if self.is_cancelled() {
            Err(DemoError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Validates extension, file type, size, magic, and content hash.
///
/// # Errors
///
/// Returns an error when the file is invalid, outside the configured limits,
/// unreadable, or the operation is cancelled.
pub fn validate_demo(
    path: impl AsRef<Path>,
    limits: ValidationLimits,
    cancellation: &ParseCancellation,
) -> DemoResult<ValidatedDemo> {
    validate_contents(path.as_ref(), limits, cancellation, None)
}

/// Returns the same bounded, validated bytes whose hash the caller receives.
pub(crate) fn read_validated_demo(
    path: impl AsRef<Path>,
    limits: ValidationLimits,
    cancellation: &ParseCancellation,
) -> DemoResult<(ValidatedDemo, Vec<u8>)> {
    let mut bytes = Vec::new();
    let validated = validate_contents(path.as_ref(), limits, cancellation, Some(&mut bytes))?;
    Ok((validated, bytes))
}

fn validate_contents(
    path: &Path,
    limits: ValidationLimits,
    cancellation: &ParseCancellation,
    mut retained: Option<&mut Vec<u8>>,
) -> DemoResult<ValidatedDemo> {
    cancellation.check()?;
    let simplified = dunce::simplified(path);
    if simplified
        .extension()
        .and_then(|value| value.to_str())
        .is_none_or(|value| !value.eq_ignore_ascii_case("dem"))
    {
        return Err(DemoError::UnsupportedExtension(simplified.to_path_buf()));
    }
    let file = File::open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            DemoError::NotFound(simplified.to_path_buf())
        } else {
            io_error(simplified, error)
        }
    })?;
    let metadata = file
        .metadata()
        .map_err(|error| io_error(simplified, error))?;
    if !metadata.is_file() {
        return Err(DemoError::NotAFile(simplified.to_path_buf()));
    }
    if metadata.len() < limits.minimum_bytes {
        return Err(DemoError::TooSmall {
            actual: metadata.len(),
            minimum: limits.minimum_bytes,
        });
    }
    if metadata.len() > limits.maximum_bytes {
        return Err(DemoError::TooLarge {
            actual: metadata.len(),
            maximum: limits.maximum_bytes,
        });
    }

    let initial_size = metadata.len();
    let initial_modified = metadata.modified().ok();
    let mut reader = BufReader::new(file);
    let mut magic = [0_u8; 8];
    reader
        .read_exact(&mut magic)
        .map_err(|error| io_error(path, error))?;
    if &magic != SOURCE2_DEMO_MAGIC {
        return Err(DemoError::InvalidMagic);
    }

    if let Some(bytes) = retained.as_deref_mut() {
        let capacity = usize::try_from(initial_size)
            .map_err(|_| DemoError::MetadataUnavailable("demo length exceeds address space"))?;
        bytes
            .try_reserve_exact(capacity)
            .map_err(|error| io_error(path, std::io::Error::other(error)))?;
        bytes.extend_from_slice(&magic);
    }
    let mut hasher = Sha256::new();
    hasher.update(magic);
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut bytes_read = u64::try_from(magic.len()).unwrap_or(u64::MAX);
    loop {
        cancellation.check()?;
        let remaining = limits
            .maximum_bytes
            .saturating_sub(bytes_read)
            .saturating_add(1);
        let read_limit = usize::try_from(remaining)
            .unwrap_or(usize::MAX)
            .min(buffer.len());
        let count = reader
            .read(&mut buffer[..read_limit])
            .map_err(|error| io_error(path, error))?;
        if count == 0 {
            break;
        }
        bytes_read = bytes_read
            .checked_add(u64::try_from(count).unwrap_or(u64::MAX))
            .ok_or(DemoError::MetadataUnavailable(
                "demo byte count overflowed while hashing",
            ))?;
        if bytes_read > limits.maximum_bytes {
            return Err(DemoError::TooLarge {
                actual: bytes_read,
                maximum: limits.maximum_bytes,
            });
        }
        let chunk = &buffer[..count];
        hasher.update(chunk);
        if let Some(bytes) = retained.as_deref_mut() {
            bytes.extend_from_slice(chunk);
        }
    }
    cancellation.check()?;
    let final_metadata = reader
        .get_ref()
        .metadata()
        .map_err(|error| io_error(path, error))?;
    let modified_changed = initial_modified
        .zip(final_metadata.modified().ok())
        .is_some_and(|(initial, final_value)| initial != final_value);
    if bytes_read != initial_size || final_metadata.len() != initial_size || modified_changed {
        return Err(DemoError::MetadataUnavailable(
            "demo changed while it was being hashed",
        ));
    }

    Ok(ValidatedDemo {
        path: path.to_path_buf(),
        size: bytes_read,
        sha256: hex::encode(hasher.finalize()),
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::NamedTempFile;

    use super::*;

    #[test]
    fn validates_magic_and_hash() {
        let mut file = tempfile::Builder::new().suffix(".dem").tempfile().unwrap();
        file.write_all(b"PBDEMS2\0abcdefgh").unwrap();
        let result = validate_demo(
            file.path(),
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .unwrap();
        assert_eq!(result.size, 16);
        assert_eq!(result.sha256.len(), 64);
    }

    #[test]
    fn retains_the_bytes_covered_by_streaming_validation() {
        let mut file = tempfile::Builder::new().suffix(".dem").tempfile().unwrap();
        let mut source = SOURCE2_DEMO_MAGIC.to_vec();
        source.extend(std::iter::repeat_n(42, 100_000));
        file.write_all(&source).unwrap();
        let limits = ValidationLimits::default();
        let cancellation = ParseCancellation::default();
        let (validated, snapshot) =
            read_validated_demo(file.path(), limits, &cancellation).unwrap();
        assert_eq!(snapshot, source);
        assert_eq!(
            validated,
            validate_demo(file.path(), limits, &cancellation).unwrap()
        );
    }

    #[test]
    fn rejects_wrong_magic() {
        let mut file = tempfile::Builder::new().suffix(".dem").tempfile().unwrap();
        file.write_all(b"NOTADEMOabcdefgh").unwrap();
        assert!(matches!(
            validate_demo(
                file.path(),
                ValidationLimits::default(),
                &ParseCancellation::default()
            ),
            Err(DemoError::InvalidMagic)
        ));
    }

    #[test]
    fn cancellation_stops_validation() {
        let file = NamedTempFile::new().unwrap();
        let cancellation = ParseCancellation::default();
        cancellation.cancel();
        assert!(matches!(
            validate_demo(file.path(), ValidationLimits::default(), &cancellation),
            Err(DemoError::Cancelled)
        ));
    }
}
