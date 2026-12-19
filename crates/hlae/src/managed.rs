mod archive;
#[cfg(test)]
mod tests;

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::{HlaeError, HlaeInstallation};

use self::archive::verify_release_directory;

pub const HLAE_MANAGED_RELEASE_VERSION: &str = "v2.193.2";
pub const HLAE_MANAGED_ARCHIVE_URL: &str =
    "https://github.com/advancedfx/advancedfx/releases/download/v2.193.2/hlae_2_193_2.zip";
pub const HLAE_MANAGED_ARCHIVE_SIZE: u64 = 9_137_061;
pub const HLAE_MANAGED_ARCHIVE_SHA256: &str =
    "44eec643c4abbe2965b17a0b5e0a9afce5cb77f437b1907a5dd359c021e0dd86";
/// Full fingerprint of the release signing key independently reviewed for this release.
pub const HLAE_MANAGED_SIGNING_FINGERPRINT: &str = "7707F41879766E341A2499D360C1592755AE313F";

const MAXIMUM_ENTRY_NAME_BYTES: usize = 200;
const MANAGED_ARCHIVE_FILE: &str = "vibe_cs_hlae_source.zip";

/// Immutable metadata for the HLAE release reviewed by Vibe CS.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedHlaeRelease {
    pub version: String,
    pub archive_url: String,
    pub archive_size: u64,
    pub archive_sha256: String,
    pub signing_fingerprint: String,
}

impl ManagedHlaeRelease {
    #[must_use]
    pub fn current() -> Self {
        Self {
            version: HLAE_MANAGED_RELEASE_VERSION.to_owned(),
            archive_url: HLAE_MANAGED_ARCHIVE_URL.to_owned(),
            archive_size: HLAE_MANAGED_ARCHIVE_SIZE,
            archive_sha256: HLAE_MANAGED_ARCHIVE_SHA256.to_owned(),
            signing_fingerprint: HLAE_MANAGED_SIGNING_FINGERPRINT.to_owned(),
        }
    }
}

/// Returns the immutable directory reserved for the reviewed managed release.
#[must_use]
pub fn managed_hlae_release_directory(managed_root: &Path) -> PathBuf {
    managed_root.join(HLAE_MANAGED_RELEASE_VERSION)
}

/// Revalidates the pinned archive and every extracted regular file before a
/// managed HLAE installation may be used.
///
/// # Errors
///
/// Returns [`HlaeError`] when the immutable archive, an extracted artifact or
/// the directory shape has drifted since preparation.
pub fn verify_managed_hlae_installation(
    managed_root: &Path,
) -> Result<HlaeInstallation, HlaeError> {
    verify_release_directory(
        &managed_hlae_release_directory(managed_root),
        &ManagedHlaeRelease::current(),
    )
}

fn validate_release_archive(
    archive_bytes: &[u8],
    release: &ManagedHlaeRelease,
) -> Result<(), HlaeError> {
    let actual_size = u64::try_from(archive_bytes.len()).unwrap_or(u64::MAX);
    if actual_size != release.archive_size {
        return Err(HlaeError::InvalidInstallation(format!(
            "managed HLAE archive size mismatch: expected {}, received {actual_size}",
            release.archive_size
        )));
    }
    let actual_hash = hex::encode(Sha256::digest(archive_bytes));
    if actual_hash != release.archive_sha256 {
        return Err(HlaeError::InvalidInstallation(
            "managed HLAE archive SHA-256 mismatch".to_owned(),
        ));
    }
    Ok(())
}

fn artifact_io(operation: &'static str, error: &std::io::Error) -> HlaeError {
    HlaeError::ArtifactIo {
        operation,
        message: error.to_string(),
    }
}

fn archive_error(operation: &'static str, error: &zip::result::ZipError) -> HlaeError {
    HlaeError::ArtifactIo {
        operation,
        message: error.to_string(),
    }
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
const fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}
