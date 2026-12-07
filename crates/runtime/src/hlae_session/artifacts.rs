use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use vibe_cs_hlae::HlaeError;
use vibe_cs_platform_windows::atomic_write_new;

use super::{RUNTIME_HLAE_SESSION_MANIFEST_FILE, types::RuntimeHlaeSessionError};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RuntimeHlaeArtifactManifest {
    pub(super) state: String,
    pub(super) producer: String,
    pub(super) capture_program: String,
    pub(super) artifacts: Vec<RuntimeHlaeArtifactManifestEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RuntimeHlaeArtifactManifestEntry {
    pub(super) path: String,
    pub(super) size: u64,
    pub(super) sha256: String,
}

#[derive(Debug)]
pub(super) struct ArtifactToPublish {
    pub(super) relative_path: PathBuf,
    pub(super) bytes: Vec<u8>,
}

pub(super) fn publish_artifacts(
    job_root: &Path,
    artifacts: &[ArtifactToPublish],
) -> Result<(), RuntimeHlaeSessionError> {
    for artifact in artifacts {
        let destination = checked_artifact_path(job_root, &artifact.relative_path)?;
        atomic_write_new(&destination, &artifact.bytes)?;
    }
    Ok(())
}

pub(super) fn publish_manifest(
    job_root: &Path,
    capture_program: &'static str,
    artifacts: &[ArtifactToPublish],
) -> Result<PathBuf, RuntimeHlaeSessionError> {
    let entries = artifacts
        .iter()
        .map(|artifact| {
            Ok(RuntimeHlaeArtifactManifestEntry {
                path: artifact
                    .relative_path
                    .to_str()
                    .ok_or_else(|| {
                        HlaeError::InvalidPlan("artifact path is not Unicode".to_owned())
                    })?
                    .replace('\\', "/"),
                size: u64::try_from(artifact.bytes.len()).map_err(|_| {
                    HlaeError::InvalidPlan("artifact byte length is unsupported".to_owned())
                })?,
                sha256: hex::encode(Sha256::digest(&artifact.bytes)),
            })
        })
        .collect::<Result<Vec<_>, HlaeError>>()?;
    let manifest = RuntimeHlaeArtifactManifest {
        state: "complete".to_owned(),
        producer: "vibe-cs-runtime".to_owned(),
        capture_program: capture_program.to_owned(),
        artifacts: entries,
    };
    let mut bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|error| HlaeError::ArtifactIo {
            operation: "serialize managed HLAE session manifest",
            message: error.to_string(),
        })?;
    bytes.push(b'\n');
    let path = job_root.join(RUNTIME_HLAE_SESSION_MANIFEST_FILE);
    atomic_write_new(&path, &bytes)?;
    Ok(path)
}

pub(super) fn validate_published_artifacts(
    job_root: &Path,
    artifacts: &[ArtifactToPublish],
) -> Result<(), RuntimeHlaeSessionError> {
    for artifact in artifacts {
        let path = checked_artifact_path(job_root, &artifact.relative_path)?;
        let metadata =
            fs::symlink_metadata(&path).map_err(|source| RuntimeHlaeSessionError::Io {
                operation: "revalidating managed artifact at",
                path: path.clone(),
                source,
            })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(HlaeError::InvalidPlan(
                "managed artifact changed to a non-regular path".to_owned(),
            )
            .into());
        }
        let actual = fs::read(&path).map_err(|source| RuntimeHlaeSessionError::Io {
            operation: "reading managed artifact at",
            path: path.clone(),
            source,
        })?;
        if actual.len() != artifact.bytes.len()
            || Sha256::digest(&actual) != Sha256::digest(&artifact.bytes)
        {
            return Err(HlaeError::InvalidPlan(
                "managed artifact changed after no-clobber publication".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}

fn checked_artifact_path(
    job_root: &Path,
    relative: &Path,
) -> Result<PathBuf, RuntimeHlaeSessionError> {
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(HlaeError::InvalidPlan(
            "managed artifact path must contain only relative normal components".to_owned(),
        )
        .into());
    }
    Ok(job_root.join(relative))
}
