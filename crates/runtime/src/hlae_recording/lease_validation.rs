use std::{fs, path::Path};

use uuid::Uuid;
use vibe_cs_domain::DomainError;
use vibe_cs_hlae::HLAE_TAKE_MAX_FRAMES;

use super::clip_paths::managed_hlae_clip_paths;
use super::lease::{ManagedHlaeArtifactLeaseDocument, ManagedHlaeArtifactLeaseState};
use super::roots::{
    ManagedRecordingRoots, canonical_plain_directory, managed_path_error,
    metadata_is_reparse_point, remove_plain_file, validate_expected_output_location,
};
use super::{
    MANAGED_HLAE_LEASE_MAX_BYTES, MANAGED_HLAE_LEASE_PRODUCER, MANAGED_HLAE_PARTIAL_OUTPUT_FILE,
    MANAGED_HLAE_STAGED_OUTPUT_FILE,
};

pub(super) fn read_trusted_lease(
    lease_path: &Path,
    job_id: Uuid,
) -> Result<Option<ManagedHlaeArtifactLeaseDocument>, DomainError> {
    let metadata = match fs::symlink_metadata(lease_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(managed_path_error(format!(
                "unable to inspect HLAE artifact lease for job {job_id}: {error}"
            )));
        }
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
        || metadata.len() > MANAGED_HLAE_LEASE_MAX_BYTES
    {
        return Err(managed_path_error(
            "managed HLAE artifact lease must be a bounded regular non-link file",
        ));
    }
    let bytes = fs::read(lease_path).map_err(|error| {
        managed_path_error(format!(
            "unable to read HLAE artifact lease for job {job_id}: {error}"
        ))
    })?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| managed_path_error(format!("invalid HLAE artifact lease: {error}")))
}

pub(super) fn validate_lease_document(
    roots: &ManagedRecordingRoots,
    document: &ManagedHlaeArtifactLeaseDocument,
    job_id: Uuid,
    expected_item_index: Option<usize>,
    expected_final_output: Option<&Path>,
) -> Result<(), DomainError> {
    if document.producer != MANAGED_HLAE_LEASE_PRODUCER
        || document.job_id != job_id
        || expected_item_index.is_some_and(|index| document.item_index != index)
        || document.jobs_root != roots.jobs
        || document.recordings_root != roots.recordings
        || expected_final_output.is_some_and(|path| document.final_output_mp4 != path)
    {
        return Err(managed_path_error(
            "managed HLAE artifact lease does not match the orphaned recording job",
        ));
    }
    validate_absent_or_existing_managed_job_path(
        roots,
        &document.job_root,
        job_id,
        document.item_index,
    )?;
    if document.capture_root != document.job_root.join("capture")
        || document.staged_output_mp4 != document.job_root.join(MANAGED_HLAE_STAGED_OUTPUT_FILE)
        || document.partial_output_mp4 != document.job_root.join(MANAGED_HLAE_PARTIAL_OUTPUT_FILE)
    {
        return Err(managed_path_error(
            "managed HLAE artifact lease contains a non-canonical artifact path",
        ));
    }
    validate_expected_output_location(roots, &document.final_output_mp4)?;
    match document.state {
        ManagedHlaeArtifactLeaseState::Capturing => {
            if document.recorded_clip.is_some()
                || document.final_output_bytes.is_some()
                || document.final_output_sha256.is_some()
            {
                return Err(managed_path_error(
                    "capturing HLAE lease contains premature publication evidence",
                ));
            }
        }
        ManagedHlaeArtifactLeaseState::PublishedAwaitingCommit => {
            let clip = document.recorded_clip.as_ref().ok_or_else(|| {
                managed_path_error("published HLAE lease is missing its RecordedClip")
            })?;
            let output_bytes = document.final_output_bytes.ok_or_else(|| {
                managed_path_error("published HLAE lease is missing its output length")
            })?;
            let output_sha256 = document.final_output_sha256.as_deref().ok_or_else(|| {
                managed_path_error("published HLAE lease is missing its output digest")
            })?;
            let valid_digest = output_sha256.len() == 64
                && output_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
            let Some((managed_root, managed_output)) = managed_hlae_clip_paths(clip)? else {
                return Err(managed_path_error(
                    "published HLAE lease RecordedClip lacks managed backend evidence",
                ));
            };
            if output_bytes == 0
                || !valid_digest
                || managed_root != roots.recordings
                || managed_output != document.final_output_mp4
                || !clip.duration_seconds.is_finite()
                || clip.duration_seconds <= 0.0
            {
                return Err(managed_path_error(
                    "published HLAE lease contains invalid or mismatched output evidence",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_lease_path(
    roots: &ManagedRecordingRoots,
    lease_path: &Path,
    job_id: Uuid,
) -> Result<(), DomainError> {
    if !lease_path.is_absolute()
        || lease_path.parent() != Some(roots.leases.as_path())
        || lease_path.file_name().and_then(|name| name.to_str())
            != Some(format!("{job_id}.json").as_str())
    {
        return Err(managed_path_error(
            "managed HLAE lease must be the job's exact direct-child lease path",
        ));
    }
    Ok(())
}

pub(super) fn validate_absent_managed_job_path(
    roots: &ManagedRecordingRoots,
    job_root: &Path,
    job_id: Uuid,
    item_index: usize,
) -> Result<(), DomainError> {
    validate_managed_job_identity(roots, job_root, job_id, item_index)?;
    if job_root.exists() {
        return Err(DomainError::Conflict(
            "managed HLAE job path already exists".to_owned(),
        ));
    }
    Ok(())
}

fn validate_absent_or_existing_managed_job_path(
    roots: &ManagedRecordingRoots,
    job_root: &Path,
    job_id: Uuid,
    item_index: usize,
) -> Result<(), DomainError> {
    validate_managed_job_identity(roots, job_root, job_id, item_index)?;
    if job_root.exists() {
        let canonical = canonical_plain_directory(job_root, "leased managed HLAE job")?;
        if canonical != job_root || canonical.parent() != Some(roots.jobs.as_path()) {
            return Err(managed_path_error(
                "leased managed HLAE job identity changed before recovery",
            ));
        }
    }
    Ok(())
}

fn validate_managed_job_identity(
    roots: &ManagedRecordingRoots,
    job_root: &Path,
    job_id: Uuid,
    item_index: usize,
) -> Result<(), DomainError> {
    let expected_name = format!("job-{job_id}-{item_index}");
    if !job_root.is_absolute()
        || job_root.parent() != Some(roots.jobs.as_path())
        || job_root.file_name().and_then(|name| name.to_str()) != Some(expected_name.as_str())
    {
        return Err(managed_path_error(
            "managed HLAE job must be the lease-bound direct child of the jobs root",
        ));
    }
    Ok(())
}

pub(super) fn remove_exact_partial_file(path: &Path, job_root: &Path) -> Result<(), DomainError> {
    if path.parent() != Some(job_root) {
        return Err(managed_path_error(
            "leased partial artifact is outside its exact managed job",
        ));
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(managed_path_error(format!(
                "unable to inspect leased partial artifact {}: {error}",
                path.display()
            )));
        }
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
    {
        return Err(managed_path_error(
            "leased partial artifact must be a regular non-link file",
        ));
    }
    remove_plain_file(path, "leased partial artifact")
}

pub(super) fn remove_managed_job_artifacts(
    document: &ManagedHlaeArtifactLeaseDocument,
) -> Result<(), DomainError> {
    if !document.job_root.exists() {
        return Ok(());
    }
    let capture_root = &document.capture_root;
    if capture_root.exists() {
        let canonical_capture =
            canonical_plain_directory(capture_root, "leased HLAE capture root")?;
        if canonical_capture != *capture_root
            || canonical_capture.parent() != Some(document.job_root.as_path())
        {
            return Err(managed_path_error(
                "leased HLAE capture root identity changed before recovery",
            ));
        }
        let mut entries = fs::read_dir(capture_root).map_err(|error| {
            managed_path_error(format!(
                "unable to enumerate leased HLAE capture root: {error}"
            ))
        })?;
        let take = entries
            .next()
            .transpose()
            .map_err(|error| managed_path_error(format!("unable to read leased take: {error}")))?;
        if entries.next().is_some() {
            return Err(managed_path_error(
                "leased HLAE capture root contains more than one take",
            ));
        }
        if let Some(take) = take {
            let take_path = take.path();
            let name = take
                .file_name()
                .into_string()
                .map_err(|_| managed_path_error("leased HLAE take name must be valid Unicode"))?;
            let valid_name = name.strip_prefix("take").is_some_and(|digits| {
                digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
            });
            let canonical_take = canonical_plain_directory(&take_path, "leased HLAE take")?;
            if !valid_name || canonical_take.parent() != Some(capture_root.as_path()) {
                return Err(managed_path_error(
                    "leased HLAE take is not a canonical direct child",
                ));
            }
            let mut count = 0_usize;
            let mut raw_artifacts = Vec::new();
            for entry in fs::read_dir(&canonical_take).map_err(|error| {
                managed_path_error(format!("unable to enumerate leased HLAE take: {error}"))
            })? {
                count = count
                    .checked_add(1)
                    .ok_or_else(|| managed_path_error("leased HLAE artifact count overflowed"))?;
                if count > HLAE_TAKE_MAX_FRAMES.saturating_add(1) {
                    return Err(managed_path_error(
                        "leased HLAE take exceeds the bounded artifact count",
                    ));
                }
                let entry = entry.map_err(|error| {
                    managed_path_error(format!("unable to read leased HLAE artifact: {error}"))
                })?;
                validate_raw_take_artifact(&entry)?;
                raw_artifacts.push(entry.path());
            }
            for artifact in raw_artifacts {
                let metadata = fs::symlink_metadata(&artifact).map_err(|error| {
                    managed_path_error(format!(
                        "unable to revalidate leased HLAE artifact before cleanup: {error}"
                    ))
                })?;
                if !metadata.is_file()
                    || metadata.file_type().is_symlink()
                    || metadata_is_reparse_point(&metadata)
                {
                    return Err(managed_path_error(
                        "leased HLAE artifact identity changed before cleanup",
                    ));
                }
                remove_plain_file(&artifact, "leased HLAE raw artifact")?;
            }
            fs::remove_dir(&canonical_take).map_err(|error| {
                managed_path_error(format!("unable to remove empty leased HLAE take: {error}"))
            })?;
        }
        fs::remove_dir(capture_root).map_err(|error| {
            managed_path_error(format!(
                "unable to remove leased HLAE capture root: {error}"
            ))
        })?;
    }
    Ok(())
}

fn validate_raw_take_artifact(entry: &fs::DirEntry) -> Result<(), DomainError> {
    let path = entry.path();
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        managed_path_error(format!("unable to inspect leased HLAE artifact: {error}"))
    })?;
    let name = entry
        .file_name()
        .into_string()
        .map_err(|_| managed_path_error("leased HLAE artifact name must be valid Unicode"))?;
    let is_frame = name.strip_suffix(".tga").is_some_and(|digits| {
        digits.len() >= 5 && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
        || (!is_frame && name != "audio.wav")
    {
        return Err(managed_path_error(
            "leased HLAE take contains an unexpected or linked artifact",
        ));
    }
    Ok(())
}
