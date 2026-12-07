use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use vibe_cs_domain::{DomainError, RecordedClip, RecordingJob};
use vibe_cs_platform_windows::atomic_write;

use crate::OrphanedRecordingRecovery;

use super::clip_paths::validate_managed_hlae_clip_path;
use super::lease_validation::{
    read_trusted_lease, remove_exact_partial_file, remove_managed_job_artifacts,
    validate_absent_managed_job_path, validate_lease_document, validate_lease_path,
};
use super::roots::{
    ManagedRecordingRoots, managed_job_path, managed_path_error, metadata_is_reparse_point,
    remove_plain_file, validate_expected_output_location, write_new_synced,
};
use super::{
    MANAGED_HLAE_LEASE_MAX_BYTES, MANAGED_HLAE_LEASE_PRODUCER, MANAGED_HLAE_PARTIAL_OUTPUT_FILE,
    MANAGED_HLAE_STAGED_OUTPUT_FILE,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum ManagedHlaeArtifactLeaseState {
    Capturing,
    PublishedAwaitingCommit,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ManagedHlaeArtifactLeaseDocument {
    pub(super) producer: String,
    pub(super) job_id: Uuid,
    pub(super) item_index: usize,
    pub(super) jobs_root: PathBuf,
    pub(super) recordings_root: PathBuf,
    pub(super) job_root: PathBuf,
    pub(super) capture_root: PathBuf,
    pub(super) staged_output_mp4: PathBuf,
    pub(super) partial_output_mp4: PathBuf,
    pub(super) final_output_mp4: PathBuf,
    pub(super) state: ManagedHlaeArtifactLeaseState,
    pub(super) recorded_clip: Option<RecordedClip>,
    pub(super) final_output_bytes: Option<u64>,
    pub(super) final_output_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedHlaeArtifactLease {
    pub(super) job_id: Uuid,
    pub(super) item_index: usize,
    pub(super) lease_path: PathBuf,
    pub(super) job_root: PathBuf,
    pub(super) capture_root: PathBuf,
    pub(super) staged_output_mp4: PathBuf,
    pub(super) partial_output_mp4: PathBuf,
    pub(super) final_output_mp4: PathBuf,
}

pub(super) fn create_managed_hlae_artifact_lease(
    roots: &ManagedRecordingRoots,
    job_id: Uuid,
    item_index: usize,
    final_output_mp4: &Path,
) -> Result<ManagedHlaeArtifactLease, DomainError> {
    roots.revalidate()?;
    validate_expected_output_location(roots, final_output_mp4)?;
    let job_root = managed_job_path(roots, job_id, item_index);
    let capture_root = job_root.join("capture");
    let staged_output_mp4 = job_root.join(MANAGED_HLAE_STAGED_OUTPUT_FILE);
    let partial_output_mp4 = job_root.join(MANAGED_HLAE_PARTIAL_OUTPUT_FILE);
    let lease_path = roots.leases.join(format!("{job_id}.json"));
    validate_absent_managed_job_path(roots, &job_root, job_id, item_index)?;
    validate_lease_path(roots, &lease_path, job_id)?;
    if lease_path.exists() {
        return Err(DomainError::Conflict(format!(
            "recording job {job_id} has an unresolved HLAE artifact lease"
        )));
    }
    let document = ManagedHlaeArtifactLeaseDocument {
        producer: MANAGED_HLAE_LEASE_PRODUCER.to_owned(),
        job_id,
        item_index,
        jobs_root: roots.jobs.clone(),
        recordings_root: roots.recordings.clone(),
        job_root: job_root.clone(),
        capture_root: capture_root.clone(),
        staged_output_mp4: staged_output_mp4.clone(),
        partial_output_mp4: partial_output_mp4.clone(),
        final_output_mp4: final_output_mp4.to_path_buf(),
        state: ManagedHlaeArtifactLeaseState::Capturing,
        recorded_clip: None,
        final_output_bytes: None,
        final_output_sha256: None,
    };
    let bytes = serialize_lease_document(&document)?;
    write_new_synced(&lease_path, &bytes)?;
    Ok(ManagedHlaeArtifactLease {
        job_id,
        item_index,
        lease_path,
        job_root,
        capture_root,
        staged_output_mp4,
        partial_output_mp4,
        final_output_mp4: final_output_mp4.to_path_buf(),
    })
}

fn serialize_lease_document(
    document: &ManagedHlaeArtifactLeaseDocument,
) -> Result<Vec<u8>, DomainError> {
    let mut bytes = serde_json::to_vec_pretty(document).map_err(|error| {
        managed_path_error(format!(
            "unable to serialize managed HLAE artifact lease: {error}"
        ))
    })?;
    bytes.push(b'\n');
    if u64::try_from(bytes.len()).map_or(true, |length| length > MANAGED_HLAE_LEASE_MAX_BYTES) {
        return Err(managed_path_error(
            "managed HLAE artifact lease exceeds its durable size limit",
        ));
    }
    Ok(bytes)
}

fn published_output_digest(path: &Path) -> Result<(u64, String), DomainError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        managed_path_error(format!(
            "unable to inspect published HLAE output {}: {error}",
            path.display()
        ))
    })?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
    {
        return Err(managed_path_error(
            "published HLAE output must be a regular non-link file",
        ));
    }
    let mut file = fs::File::open(path).map_err(|error| {
        managed_path_error(format!(
            "unable to open published HLAE output {}: {error}",
            path.display()
        ))
    })?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1_024].into_boxed_slice();
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer).map_err(|error| {
            managed_path_error(format!(
                "unable to hash published HLAE output {}: {error}",
                path.display()
            ))
        })?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok((metadata.len(), hex::encode(digest.finalize())))
}

pub(super) fn mark_lease_published(
    roots: &ManagedRecordingRoots,
    lease: &ManagedHlaeArtifactLease,
    clip: &RecordedClip,
    expected_output_bytes: u64,
) -> Result<(), DomainError> {
    roots.revalidate()?;
    validate_lease_path(roots, &lease.lease_path, lease.job_id)?;
    let mut document = read_trusted_lease(&lease.lease_path, lease.job_id)?.ok_or_else(|| {
        managed_path_error("managed HLAE artifact lease disappeared before commit")
    })?;
    validate_lease_document(
        roots,
        &document,
        lease.job_id,
        Some(lease.item_index),
        Some(&lease.final_output_mp4),
    )?;
    if document.state != ManagedHlaeArtifactLeaseState::Capturing
        || document.recorded_clip.is_some()
        || document.final_output_bytes.is_some()
        || document.final_output_sha256.is_some()
    {
        return Err(managed_path_error(
            "managed HLAE artifact lease is not in its pre-publication state",
        ));
    }
    validate_managed_hlae_clip_path(clip)?;
    if Path::new(&clip.path) != lease.final_output_mp4 {
        return Err(managed_path_error(
            "published RecordedClip does not match its exact leased output",
        ));
    }
    let (output_bytes, output_sha256) = published_output_digest(&lease.final_output_mp4)?;
    if output_bytes == 0 || output_bytes != expected_output_bytes {
        return Err(managed_path_error(
            "published HLAE output size does not match verified encoder evidence",
        ));
    }
    document.state = ManagedHlaeArtifactLeaseState::PublishedAwaitingCommit;
    document.recorded_clip = Some(clip.clone());
    document.final_output_bytes = Some(output_bytes);
    document.final_output_sha256 = Some(output_sha256);
    atomic_write(&lease.lease_path, &serialize_lease_document(&document)?).map_err(|error| {
        managed_path_error(format!("unable to commit published HLAE lease: {error}"))
    })
}

pub(super) fn recover_managed_hlae_artifacts(
    roots: &ManagedRecordingRoots,
    job_id: Uuid,
    expected_item_index: Option<usize>,
    expected_final_output: Option<&Path>,
) -> Result<bool, DomainError> {
    roots.revalidate()?;
    let lease_path = roots.leases.join(format!("{job_id}.json"));
    validate_lease_path(roots, &lease_path, job_id)?;
    let Some(document) = read_trusted_lease(&lease_path, job_id)? else {
        return Ok(false);
    };
    validate_lease_document(
        roots,
        &document,
        job_id,
        expected_item_index,
        expected_final_output,
    )?;
    if document.state != ManagedHlaeArtifactLeaseState::Capturing {
        return Err(managed_path_error(
            "a published HLAE artifact lease cannot be retired before RecordedClip storage commit",
        ));
    }
    remove_exact_partial_file(&document.partial_output_mp4, &document.job_root)?;
    remove_exact_partial_file(&document.staged_output_mp4, &document.job_root)?;
    remove_managed_job_artifacts(&document)?;
    remove_plain_file(&lease_path, "managed HLAE artifact lease")?;
    Ok(true)
}

pub(super) fn recover_managed_hlae_job(
    roots: &ManagedRecordingRoots,
    job: &RecordingJob,
) -> Result<OrphanedRecordingRecovery, DomainError> {
    roots.revalidate()?;
    let lease_path = roots.leases.join(format!("{}.json", job.id));
    validate_lease_path(roots, &lease_path, job.id)?;
    let Some(document) = read_trusted_lease(&lease_path, job.id)? else {
        return Ok(OrphanedRecordingRecovery::NoPublishedClip);
    };
    let validation =
        validate_lease_document(roots, &document, job.id, Some(job.current_index), None);
    if document.state == ManagedHlaeArtifactLeaseState::Capturing {
        validation?;
        recover_managed_hlae_artifacts(
            roots,
            job.id,
            Some(job.current_index),
            Some(&document.final_output_mp4),
        )?;
        return Ok(OrphanedRecordingRecovery::NoPublishedClip);
    }
    let recovered = (|| {
        validation?;
        let request = job.items.get(document.item_index).ok_or_else(|| {
            managed_path_error("published HLAE lease references an unavailable recording item")
        })?;
        let clip = document.recorded_clip.as_ref().ok_or_else(|| {
            managed_path_error("published HLAE lease is missing its exact RecordedClip payload")
        })?;
        if clip.demo_id != Some(request.demo_id) {
            return Err(managed_path_error(
                "published HLAE lease RecordedClip belongs to another Demo",
            ));
        }
        validate_managed_hlae_clip_path(clip)?;
        let (actual_bytes, actual_sha256) = published_output_digest(&document.final_output_mp4)?;
        if document.final_output_bytes != Some(actual_bytes)
            || document.final_output_sha256.as_deref() != Some(actual_sha256.as_str())
        {
            return Err(managed_path_error(
                "published HLAE output no longer matches its verified durable evidence",
            ));
        }
        Ok(OrphanedRecordingRecovery::PublishedClip {
            item_index: document.item_index,
            clip: Box::new(clip.clone()),
        })
    })();
    recovered.map_err(|error: DomainError| {
        DomainError::CleanupFailed(format!(
            "[HLAE_PUBLISHED_CLIP_RECOVERY_FAILED] {error}; exact recovery evidence was retained at {}",
            lease_path.display()
        ))
    })
}

pub(super) fn commit_managed_hlae_clip(
    roots: &ManagedRecordingRoots,
    job_id: Uuid,
    item_index: usize,
    clip: &RecordedClip,
) -> Result<(), DomainError> {
    roots.revalidate()?;
    let lease_path = roots.leases.join(format!("{job_id}.json"));
    validate_lease_path(roots, &lease_path, job_id)?;
    let document = read_trusted_lease(&lease_path, job_id)?.ok_or_else(|| {
        DomainError::CleanupFailed(
            "[HLAE_PUBLISHED_CLIP_COMMIT_FAILED] exact publication lease is missing".to_owned(),
        )
    })?;
    let commit = (|| {
        validate_lease_document(
            roots,
            &document,
            job_id,
            Some(item_index),
            Some(Path::new(&clip.path)),
        )?;
        if document.state != ManagedHlaeArtifactLeaseState::PublishedAwaitingCommit
            || document.recorded_clip.as_ref() != Some(clip)
        {
            return Err(managed_path_error(
                "exact publication lease does not contain this RecordedClip",
            ));
        }
        validate_managed_hlae_clip_path(clip)?;
        let (output_bytes, output_sha256) = published_output_digest(&document.final_output_mp4)?;
        if document.final_output_bytes != Some(output_bytes)
            || document.final_output_sha256.as_deref() != Some(output_sha256.as_str())
        {
            return Err(managed_path_error(
                "published HLAE output content changed before storage commit",
            ));
        }
        let lease = ManagedHlaeArtifactLease {
            job_id: document.job_id,
            item_index: document.item_index,
            lease_path: lease_path.clone(),
            job_root: document.job_root.clone(),
            capture_root: document.capture_root.clone(),
            staged_output_mp4: document.staged_output_mp4.clone(),
            partial_output_mp4: document.partial_output_mp4.clone(),
            final_output_mp4: document.final_output_mp4.clone(),
        };
        remove_completed_lease(roots, &lease)
    })();
    commit.map_err(|error: DomainError| {
        DomainError::CleanupFailed(format!(
            "[HLAE_PUBLISHED_CLIP_COMMIT_FAILED] {error}; exact lease was retained at {}",
            lease_path.display()
        ))
    })
}

pub(super) fn cleanup_lease_after_attempt(
    roots: &ManagedRecordingRoots,
    lease: &ManagedHlaeArtifactLease,
    primary: DomainError,
) -> DomainError {
    match recover_managed_hlae_artifacts(
        roots,
        lease.job_id,
        Some(lease.item_index),
        Some(&lease.final_output_mp4),
    ) {
        Ok(_) => primary,
        Err(cleanup) => DomainError::CleanupFailed(format!(
            "{primary}; managed HLAE artifact lease cleanup also failed: {cleanup}"
        )),
    }
}

fn remove_completed_lease(
    roots: &ManagedRecordingRoots,
    lease: &ManagedHlaeArtifactLease,
) -> Result<(), DomainError> {
    roots.revalidate()?;
    let metadata = fs::symlink_metadata(&lease.lease_path).map_err(|error| {
        managed_path_error(format!(
            "unable to inspect completed HLAE artifact lease: {error}"
        ))
    })?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata_is_reparse_point(&metadata)
    {
        return Err(managed_path_error(
            "completed HLAE artifact lease must remain a regular non-link file",
        ));
    }
    remove_plain_file(&lease.lease_path, "completed HLAE artifact lease")
}
