mod handoff;
mod resume;
#[cfg(test)]
mod tests;

use std::{
    io::Write as _,
    path::{Component, Path, PathBuf},
};

use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use sha2::{Digest as _, Sha256};

use crate::validate::validate_safe_path;
use crate::{
    ExportedHlaePlan, GeneratedArtifact, HLAE_BUNDLE_MANIFEST_FILE, HLAE_BUNDLE_MANIFEST_PRODUCER,
    HlaeBundleArtifactManifest, HlaeBundleLaunchInputs, HlaeBundleManifest, HlaeError, HlaePlan,
    compile_hlae_plan,
};

use self::handoff::compile_handoff;
use self::resume::{bundle_conflict, validate_resumable_bundle};

/// Exports a validated plan below an application-managed directory.
///
/// The managed root is opened as a directory capability. The bundle name is a
/// restricted direct child, reserving that child uses no-clobber directory
/// creation, and every fixed planner-owned file uses `create_new`. A completion
/// marker is synchronized last and is the only signal that a consumer may use
/// the bundle. Existing or incomplete bundle names are never replaced.
///
/// This is intentionally a recoverable transaction rather than an atomic
/// directory publication: a storage failure can leave a clearly incomplete
/// directory without a completion marker. No generated file is executed.
///
/// # Errors
///
/// Returns [`HlaeError`] for an invalid plan, unsafe managed path or bundle
/// name, existing destination, or file-system failure.
pub fn export_hlae_plan(
    plan: &HlaePlan,
    managed_root: &Path,
    bundle_name: &str,
    launch_inputs: &HlaeBundleLaunchInputs,
) -> Result<ExportedHlaePlan, HlaeError> {
    validate_safe_path(managed_root, "managedRoot", true)?;
    validate_bundle_name(bundle_name)?;
    if plan.capture.width != launch_inputs.resolution.width
        || plan.capture.height != launch_inputs.resolution.height
    {
        return Err(HlaeError::InvalidPlan(
            "capture dimensions must match the managed CS2 launch resolution".to_owned(),
        ));
    }
    let destination = managed_root.join(bundle_name);
    let compiled = compile_hlae_plan(plan, &destination)?;
    let handoff = compile_handoff(plan, &destination, launch_inputs)?;
    let artifacts = std::iter::once(&compiled.bootstrap_config)
        .chain(std::iter::once(&compiled.command_system))
        .chain(compiled.camera_paths.iter())
        .chain(handoff.iter())
        .collect::<Vec<_>>();
    let manifest = HlaeBundleManifest {
        state: "complete".to_owned(),
        producer: HLAE_BUNDLE_MANIFEST_PRODUCER.to_owned(),
        artifacts: artifacts
            .iter()
            .map(|artifact| artifact_manifest(artifact, &destination))
            .collect::<Result<Vec<_>, _>>()?,
    };
    let manifest_contents =
        serde_json::to_string_pretty(&manifest).map_err(|error| HlaeError::ArtifactIo {
            operation: "serialize HLAE bundle manifest",
            message: error.to_string(),
        })? + "\n";
    let root = Dir::open_ambient_dir(managed_root, ambient_authority())
        .map_err(|error| io_error("open managed HLAE directory", &error))?;
    let resuming = match root.create_dir(bundle_name) {
        Ok(()) => false,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => true,
        Err(error) => return Err(io_error("reserve HLAE artifact bundle", &error)),
    };
    let directory_metadata = root
        .symlink_metadata(bundle_name)
        .map_err(|error| io_error("inspect reserved HLAE artifact bundle", &error))?;
    if !directory_metadata.is_dir() || directory_metadata.file_type().is_symlink() {
        return Err(bundle_conflict(
            &destination,
            "existing bundle is not a regular direct-child directory",
        ));
    }
    let bundle = root
        .open_dir(bundle_name)
        .map_err(|error| io_error("open reserved HLAE artifact bundle", &error))?;
    if resuming {
        validate_resumable_bundle(&bundle, &destination, &artifacts, false)?;
    }
    let mut files = write_bundle_files(&bundle, &artifacts, &destination, resuming)?;
    validate_resumable_bundle(&bundle, &destination, &artifacts, true)?;
    write_manifest_file(
        &bundle,
        Path::new(HLAE_BUNDLE_MANIFEST_FILE),
        &manifest_contents,
        &destination,
    )?;
    let completion_marker = destination.join(HLAE_BUNDLE_MANIFEST_FILE);
    files.push(completion_marker.clone());

    Ok(ExportedHlaePlan {
        directory: destination,
        files,
        completion_marker,
        compiled,
    })
}

fn validate_bundle_name(value: &str) -> Result<(), HlaeError> {
    if value.is_empty()
        || value.len() > 80
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(HlaeError::UnsafePath {
            field: "bundleName",
            reason: "use 1-80 ASCII letters, digits, '-' or '_'",
        });
    }
    Ok(())
}

fn write_bundle_files(
    bundle: &Dir,
    artifacts: &[&GeneratedArtifact],
    destination: &Path,
    resuming: bool,
) -> Result<Vec<PathBuf>, HlaeError> {
    let mut files = Vec::new();
    for artifact in artifacts {
        let relative = safe_artifact_relative_path(artifact, destination)?;
        let missing = if resuming {
            match bundle.symlink_metadata(relative) {
                Ok(_) => false,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                Err(error) => {
                    return Err(io_error("inspect resumable HLAE artifact", &error));
                }
            }
        } else {
            true
        };
        if missing {
            write_new_file(bundle, relative, &artifact.contents).map_err(|error| match error {
                HlaeError::ArtifactIo { .. } if resuming => {
                    HlaeError::ArtifactBundleExists(destination.to_path_buf())
                }
                other => other,
            })?;
        }
        files.push(artifact.path.clone());
    }
    Ok(files)
}

fn artifact_manifest(
    artifact: &GeneratedArtifact,
    destination: &Path,
) -> Result<HlaeBundleArtifactManifest, HlaeError> {
    let relative = safe_artifact_relative_path(artifact, destination)?;
    Ok(HlaeBundleArtifactManifest {
        path: relative.to_string_lossy().into_owned(),
        size: u64::try_from(artifact.contents.len()).map_err(|error| HlaeError::ArtifactIo {
            operation: "measure HLAE artifact",
            message: error.to_string(),
        })?,
        sha256: hex::encode(Sha256::digest(artifact.contents.as_bytes())),
    })
}

fn write_manifest_file(
    bundle: &Dir,
    relative: &Path,
    contents: &str,
    destination: &Path,
) -> Result<(), HlaeError> {
    write_new_file(bundle, relative, contents).map_err(|error| match error {
        HlaeError::ArtifactIo { .. } => HlaeError::ArtifactBundleExists(destination.to_path_buf()),
        other => other,
    })
}

fn write_new_file(bundle: &Dir, relative: &Path, contents: &str) -> Result<(), HlaeError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = bundle
        .open_with(relative, &options)
        .map_err(|error| io_error("create HLAE artifact", &error))?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| io_error("write HLAE artifact", &error))
}

fn safe_artifact_relative_path<'a>(
    artifact: &'a GeneratedArtifact,
    destination: &Path,
) -> Result<&'a Path, HlaeError> {
    let relative = artifact
        .path
        .strip_prefix(destination)
        .map_err(|_| HlaeError::UnsafePath {
            field: "artifactPath",
            reason: "artifact escaped its bundle directory",
        })?;
    let mut components = relative.components();
    let is_one_normal_component =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    if !is_one_normal_component {
        return Err(HlaeError::UnsafePath {
            field: "artifactPath",
            reason: "artifact must be a direct child of its bundle directory",
        });
    }
    Ok(relative)
}

fn io_error(operation: &'static str, error: &std::io::Error) -> HlaeError {
    HlaeError::ArtifactIo {
        operation,
        message: error.to_string(),
    }
}
