use std::{
    fs,
    path::{Path, PathBuf},
};

use uuid::Uuid;
use vibe_cs_domain::DomainError;

use super::{MANAGED_HLAE_JOB_DIRECTORY, RECORDED_CLIP_DIRECTORY};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedRecordingRoots {
    pub(super) data: PathBuf,
    pub(super) jobs: PathBuf,
    pub(super) recordings: PathBuf,
}

impl ManagedRecordingRoots {
    pub(super) fn from_created(data_dir: &Path) -> Result<Self, DomainError> {
        let data = canonical_plain_directory(data_dir, "recording data directory")?;
        let jobs = canonical_direct_child_directory(
            &data,
            &data_dir.join(MANAGED_HLAE_JOB_DIRECTORY),
            MANAGED_HLAE_JOB_DIRECTORY,
        )?;
        let recordings = canonical_direct_child_directory(
            &data,
            &data_dir.join(RECORDED_CLIP_DIRECTORY),
            RECORDED_CLIP_DIRECTORY,
        )?;
        Ok(Self {
            data,
            jobs,
            recordings,
        })
    }

    pub(super) fn cleanup_job_staging(&self, job_id: Uuid) -> Result<(), DomainError> {
        let prefix = format!("job-{job_id}-");
        let entries = match fs::read_dir(&self.jobs) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(managed_path_error(format!(
                    "unable to inspect HLAE job staging directory {}: {error}",
                    self.jobs.display()
                )));
            }
        };
        for entry in entries {
            let entry = entry.map_err(|error| {
                managed_path_error(format!(
                    "unable to read HLAE job staging entry in {}: {error}",
                    self.jobs.display()
                ))
            })?;
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !name_str.starts_with(&prefix) {
                continue;
            }
            let path = entry.path();
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(managed_path_error(format!(
                        "unable to inspect HLAE staging path {}: {error}",
                        path.display()
                    )));
                }
            };
            if metadata.file_type().is_symlink() || metadata_is_reparse_point(&metadata) {
                return Err(managed_path_error(format!(
                    "refusing to remove linked HLAE staging path {}",
                    path.display()
                )));
            }
            if metadata.is_dir() {
                fs::remove_dir_all(&path).map_err(|error| {
                    managed_path_error(format!(
                        "unable to remove HLAE staging directory {}: {error}",
                        path.display()
                    ))
                })?;
            }
        }
        Ok(())
    }

    pub(super) fn expected_output(&self, file_name: &str) -> Result<PathBuf, DomainError> {
        let file_name = validated_mp4_name(file_name)?;
        let path = self.recordings.join(file_name);
        validate_expected_output_location(self, &path)?;
        Ok(path)
    }

    pub(super) fn validate_published_output(
        &self,
        expected: &Path,
        reported: &Path,
    ) -> Result<PathBuf, DomainError> {
        validate_expected_output_location(self, expected)?;
        if !reported.is_absolute() {
            return Err(managed_path_error(
                "HLAE session returned a relative recording output path",
            ));
        }

        let expected_metadata = fs::symlink_metadata(expected).map_err(|error| {
            managed_path_error(format!(
                "managed recording output is unavailable at {}: {error}",
                expected.display()
            ))
        })?;
        if !expected_metadata.is_file()
            || expected_metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&expected_metadata)
        {
            return Err(managed_path_error(
                "managed recording output must be a regular non-link file",
            ));
        }
        let reported_metadata = fs::symlink_metadata(reported).map_err(|error| {
            managed_path_error(format!(
                "HLAE session reported an unavailable recording output {}: {error}",
                reported.display()
            ))
        })?;
        if !reported_metadata.is_file()
            || reported_metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&reported_metadata)
        {
            return Err(managed_path_error(
                "HLAE session output must be a regular non-link file",
            ));
        }

        let expected_identity = dunce::canonicalize(expected).map_err(|error| {
            managed_path_error(format!(
                "unable to resolve managed recording output {}: {error}",
                expected.display()
            ))
        })?;
        let reported_identity = dunce::canonicalize(reported).map_err(|error| {
            managed_path_error(format!(
                "unable to resolve HLAE session output {}: {error}",
                reported.display()
            ))
        })?;
        if expected_identity.parent() != Some(self.recordings.as_path())
            || !expected_identity.starts_with(&self.recordings)
            || reported_identity != expected_identity
        {
            return Err(managed_path_error(
                "HLAE session output identity escaped the managed recordings directory",
            ));
        }
        Ok(expected_identity)
    }
}

pub(super) fn managed_job_path(
    roots: &ManagedRecordingRoots,
    job_id: Uuid,
    item_index: usize,
) -> PathBuf {
    roots.jobs.join(format!("job-{job_id}-{item_index}"))
}

pub(super) fn canonical_plain_directory(path: &Path, label: &str) -> Result<PathBuf, DomainError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        managed_path_error(format!(
            "unable to inspect {label} {}: {error}",
            path.display()
        ))
    })?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
    {
        return Err(managed_path_error(format!(
            "{label} must be a regular non-link directory"
        )));
    }
    let canonical = dunce::canonicalize(path).map_err(|error| {
        managed_path_error(format!(
            "unable to resolve {label} {}: {error}",
            path.display()
        ))
    })?;
    if !canonical.is_absolute() {
        return Err(managed_path_error(format!(
            "{label} must resolve to an absolute directory"
        )));
    }
    Ok(canonical)
}

pub(super) fn canonical_direct_child_directory(
    canonical_parent: &Path,
    child: &Path,
    expected_name: &str,
) -> Result<PathBuf, DomainError> {
    if child.file_name().and_then(|name| name.to_str()) != Some(expected_name) {
        return Err(managed_path_error(
            "managed recording directory has an unexpected name",
        ));
    }
    let canonical_child = canonical_plain_directory(child, "managed recording directory")?;
    if canonical_child.parent() != Some(canonical_parent)
        || !canonical_child.starts_with(canonical_parent)
    {
        return Err(managed_path_error(
            "managed recording directory must be a direct child of the data directory",
        ));
    }
    Ok(canonical_child)
}

pub(super) fn validate_expected_output_location(
    roots: &ManagedRecordingRoots,
    expected: &Path,
) -> Result<(), DomainError> {
    if !expected.is_absolute()
        || expected.parent() != Some(roots.recordings.as_path())
        || !expected.starts_with(&roots.recordings)
        || expected
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| validated_mp4_name(name).ok())
            .is_none()
    {
        return Err(managed_path_error(
            "recording output must be an absolute direct-child MP4 in the managed recordings directory",
        ));
    }
    Ok(())
}

pub(super) fn validated_mp4_name(value: &str) -> Result<&str, DomainError> {
    let path = Path::new(value);
    if value.is_empty()
        || path.file_name().and_then(|name| name.to_str()) != Some(value)
        || path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("mp4"))
    {
        return Err(DomainError::InvalidInput(
            "recording output must be a direct-child .mp4 filename".to_owned(),
        ));
    }
    Ok(value)
}

#[cfg(windows)]
pub(super) fn metadata_is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(super) fn metadata_is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

pub(super) fn managed_path_error(message: impl Into<String>) -> DomainError {
    DomainError::Internal(message.into())
}
