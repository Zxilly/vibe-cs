mod archive;
#[cfg(test)]
mod tests;

use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tempfile::Builder;

use crate::{HlaeError, HlaeInstallation};

use self::archive::{extract_archive, verify_release_directory};

pub const HLAE_MANAGED_RELEASE_VERSION: &str = "v2.192.8";
pub const HLAE_MANAGED_ARCHIVE_URL: &str =
    "https://github.com/advancedfx/advancedfx/releases/download/v2.192.8/hlae_2_192_8.zip";
pub const HLAE_MANAGED_ARCHIVE_SIZE: u64 = 9_000_995;
pub const HLAE_MANAGED_ARCHIVE_SHA256: &str =
    "f28a2d7cbd4accb236e114975044bedbe3d3b6d44d4eecfc099bf2dd7e9f69b1";
/// Full fingerprint of the release signing key independently reviewed for this release.
pub const HLAE_MANAGED_SIGNING_FINGERPRINT: &str = "7707F41879766E341A2499D360C1592755AE313F";

const MAXIMUM_ARCHIVE_ENTRIES: usize = 512;
const MAXIMUM_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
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

/// Validates and atomically publishes the reviewed portable HLAE archive.
///
/// The archive bytes must exactly match the pinned size and SHA-256. Extraction
/// rejects links, absolute/traversal/ADS-style paths, duplicate Windows paths,
/// excessive entries and decompressed-size expansion. The completed version is
/// immutable and is never overwritten.
///
/// # Errors
///
/// Returns [`HlaeError`] when integrity, archive shape, required files or the
/// no-clobber publication contract cannot be proven.
pub fn install_managed_hlae_archive(
    archive_bytes: &[u8],
    managed_root: &Path,
) -> Result<HlaeInstallation, HlaeError> {
    install_release_archive(archive_bytes, managed_root, &ManagedHlaeRelease::current())
}

fn install_release_archive(
    archive_bytes: &[u8],
    managed_root: &Path,
    release: &ManagedHlaeRelease,
) -> Result<HlaeInstallation, HlaeError> {
    validate_release_archive(archive_bytes, release)?;
    fs::create_dir_all(managed_root)
        .map_err(|error| artifact_io("create managed HLAE root", &error))?;
    let root_metadata = fs::symlink_metadata(managed_root)
        .map_err(|error| artifact_io("inspect managed HLAE root", &error))?;
    if !root_metadata.is_dir()
        || root_metadata.file_type().is_symlink()
        || is_reparse_point(&root_metadata)
    {
        return Err(HlaeError::InvalidInstallation(
            "managed HLAE root must be a regular directory".to_owned(),
        ));
    }

    let destination = managed_root.join(&release.version);
    if destination
        .try_exists()
        .map_err(|error| artifact_io("check managed HLAE destination", &error))?
    {
        return Err(HlaeError::ArtifactBundleExists(destination));
    }

    let staging = Builder::new()
        .prefix(".hlae-staging-")
        .tempdir_in(managed_root)
        .map_err(|error| artifact_io("create managed HLAE staging directory", &error))?;
    extract_archive(archive_bytes, staging.path())?;
    write_cached_archive(archive_bytes, staging.path())?;
    verify_release_directory(staging.path(), release)?;

    fs::rename(staging.path(), &destination)
        .map_err(|error| artifact_io("publish managed HLAE release", &error))?;
    verify_release_directory(&destination, release)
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

fn write_cached_archive(archive_bytes: &[u8], staging: &Path) -> Result<(), HlaeError> {
    let path = staging.join(MANAGED_ARCHIVE_FILE);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| artifact_io("create managed HLAE source archive", &error))?;
    file.write_all(archive_bytes)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
        .map_err(|error| artifact_io("write managed HLAE source archive", &error))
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
