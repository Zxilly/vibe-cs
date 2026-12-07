use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read as _,
    path::Path,
};

use cap_std::fs::Dir;
use sha2::{Digest as _, Sha256};

use crate::{GeneratedArtifact, HLAE_BUNDLE_MANIFEST_FILE, HlaeError};

use super::io_error;

pub(super) fn validate_resumable_bundle(
    bundle: &Dir,
    destination: &Path,
    artifacts: &[&GeneratedArtifact],
    require_all: bool,
) -> Result<(), HlaeError> {
    match bundle.symlink_metadata(HLAE_BUNDLE_MANIFEST_FILE) {
        Ok(_) => return Err(HlaeError::ArtifactBundleExists(destination.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error("inspect HLAE bundle manifest", &error)),
    }

    let mut expected = BTreeMap::new();
    for artifact in artifacts {
        let name = artifact
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| bundle_conflict(destination, "expected artifact name is invalid"))?;
        if expected.insert(name, *artifact).is_some() {
            return Err(bundle_conflict(
                destination,
                "expected artifact allowlist contains a duplicate",
            ));
        }
    }

    let mut seen = BTreeSet::new();
    let entries = bundle
        .entries()
        .map_err(|error| io_error("enumerate resumable HLAE bundle", &error))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error("inspect resumable HLAE artifact", &error))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| bundle_conflict(destination, "bundle contains a non-Unicode file"))?;
        if name == HLAE_BUNDLE_MANIFEST_FILE {
            return Err(HlaeError::ArtifactBundleExists(destination.to_path_buf()));
        }
        let Some(artifact) = expected.get(name.as_str()) else {
            return Err(bundle_conflict(
                destination,
                "bundle contains an unknown file outside the fixed allowlist",
            ));
        };
        let metadata = bundle
            .symlink_metadata(&name)
            .map_err(|error| io_error("inspect resumable HLAE artifact metadata", &error))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(bundle_conflict(
                destination,
                "bundle contains a non-regular or linked artifact",
            ));
        }
        let expected_size =
            u64::try_from(artifact.contents.len()).map_err(|error| HlaeError::ArtifactIo {
                operation: "measure resumable HLAE artifact",
                message: error.to_string(),
            })?;
        if metadata.len() != expected_size {
            return Err(bundle_conflict(
                destination,
                "existing artifact size differs from the confirmed plan",
            ));
        }
        let maximum_bytes = artifact.contents.len().checked_add(1).ok_or_else(|| {
            bundle_conflict(destination, "resumable artifact size limit overflow")
        })?;
        let mut contents = Vec::with_capacity(artifact.contents.len());
        bundle
            .open(&name)
            .map_err(|error| io_error("open resumable HLAE artifact", &error))?
            .take(
                u64::try_from(maximum_bytes).map_err(|error| HlaeError::ArtifactIo {
                    operation: "bound resumable HLAE artifact read",
                    message: error.to_string(),
                })?,
            )
            .read_to_end(&mut contents)
            .map_err(|error| io_error("read resumable HLAE artifact", &error))?;
        let actual_hash = Sha256::digest(&contents);
        let expected_hash = Sha256::digest(artifact.contents.as_bytes());
        if contents.len() != artifact.contents.len() || actual_hash != expected_hash {
            return Err(bundle_conflict(
                destination,
                "existing artifact hash differs from the confirmed plan",
            ));
        }
        seen.insert(name);
    }
    if require_all && seen.len() != expected.len() {
        return Err(bundle_conflict(
            destination,
            "bundle is still missing a required artifact",
        ));
    }
    Ok(())
}

pub(super) fn bundle_conflict(path: &Path, reason: &str) -> HlaeError {
    HlaeError::ArtifactBundleConflict {
        path: path.to_path_buf(),
        reason: reason.to_owned(),
    }
}
