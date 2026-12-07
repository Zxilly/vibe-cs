use std::{
    collections::HashMap,
    fmt, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use uuid::Uuid;
use vibe_cs_domain::DomainError;
#[cfg(test)]
use vibe_cs_domain::{AppConfig, RecordedClip};

use crate::RuntimeHlaeSessionTimeouts;
#[cfg(test)]
use crate::{PreparedRecording, RecordingBackend, RecordingCancellation, RecordingProgressSink};

use super::prepare::HlaeRecordingJobContext;
use super::roots::{
    ManagedRecordingRoots, canonical_plain_directory, managed_path_error,
    metadata_is_reparse_point, validate_expected_output_location,
};
#[cfg(test)]
use super::runner::AvailableHlaeEncoderCapabilityProbe;
use super::runner::{
    HlaeEncoderCapabilityProbe, HlaeLaunchEnvironment, HlaeSessionRunner,
    PersistentRuntimeHlaeSessionRunner, SystemHlaeEncoderCapabilityProbe,
    SystemHlaeLaunchEnvironment,
};
use super::{MANAGED_HLAE_JOB_DIRECTORY, MANAGED_HLAE_LEASE_DIRECTORY, RECORDED_CLIP_DIRECTORY};

/// Public recording queue backend using app-managed HLAE and native Windows
/// Media Foundation. It never probes or launches OBS or an external encoder.
#[derive(Clone)]
pub struct HlaeRecordingBackend {
    pub(super) source_assets: Option<Arc<crate::RuntimeSourceAssetPort>>,
    pub(super) data_dir: PathBuf,
    pub(super) session_runner: Arc<dyn HlaeSessionRunner>,
    pub(super) launch_environment: Arc<dyn HlaeLaunchEnvironment>,
    pub(super) encoder_capability_probe: Arc<dyn HlaeEncoderCapabilityProbe>,
    pub(super) job_contexts: Arc<Mutex<HashMap<Uuid, Arc<HlaeRecordingJobContext>>>>,
    pub(super) session_timeouts: RuntimeHlaeSessionTimeouts,
}

impl fmt::Debug for HlaeRecordingBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HlaeRecordingBackend")
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

impl HlaeRecordingBackend {
    #[must_use]
    pub fn new(
        data_dir: PathBuf,
        hlae_root: PathBuf,
        source_assets: Arc<crate::RuntimeSourceAssetPort>,
    ) -> Self {
        Self {
            source_assets: Some(source_assets),
            launch_environment: Arc::new(SystemHlaeLaunchEnvironment { hlae_root }),
            data_dir,
            session_runner: Arc::new(PersistentRuntimeHlaeSessionRunner::default()),
            encoder_capability_probe: Arc::new(SystemHlaeEncoderCapabilityProbe),
            job_contexts: Arc::new(Mutex::new(HashMap::new())),
            session_timeouts: RuntimeHlaeSessionTimeouts::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn with_dependencies(
        data_dir: PathBuf,
        session_runner: Arc<dyn HlaeSessionRunner>,
        launch_environment: Arc<dyn HlaeLaunchEnvironment>,
    ) -> Self {
        Self {
            source_assets: None,
            data_dir,
            session_runner,
            launch_environment,
            encoder_capability_probe: Arc::new(AvailableHlaeEncoderCapabilityProbe),
            job_contexts: Arc::new(Mutex::new(HashMap::new())),
            session_timeouts: RuntimeHlaeSessionTimeouts::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn with_cancellation_grace(
        mut self,
        cancellation_grace: std::time::Duration,
    ) -> Self {
        self.session_timeouts.cancellation_grace = cancellation_grace;
        self
    }

    pub(super) async fn ensure_managed_roots(&self) -> Result<ManagedRecordingRoots, DomainError> {
        if !self.data_dir.is_absolute() {
            return Err(DomainError::InvalidInput(
                "recording data directory must be absolute".to_owned(),
            ));
        }
        tokio::fs::create_dir_all(&self.data_dir)
            .await
            .map_err(|error| {
                DomainError::Internal(format!(
                    "unable to create recording data directory {}: {error}",
                    self.data_dir.display()
                ))
            })?;
        canonical_plain_directory(&self.data_dir, "recording data directory")?;
        let jobs = self.data_dir.join(MANAGED_HLAE_JOB_DIRECTORY);
        let leases = self.data_dir.join(MANAGED_HLAE_LEASE_DIRECTORY);
        let outputs = self.data_dir.join(RECORDED_CLIP_DIRECTORY);
        for path in [&jobs, &leases, &outputs] {
            match tokio::fs::create_dir(path).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(DomainError::Internal(format!(
                        "unable to create managed recording directory {}: {error}",
                        path.display()
                    )));
                }
            }
        }
        ManagedRecordingRoots::from_created(&self.data_dir)
    }

    pub(super) async fn remove_unpublished_output(
        roots: &ManagedRecordingRoots,
        expected: &Path,
    ) -> Result<(), DomainError> {
        roots.revalidate()?;
        validate_expected_output_location(roots, expected)?;
        let metadata = match fs::symlink_metadata(expected) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(managed_path_error(format!(
                    "unable to inspect unpublished recording output {}: {error}",
                    expected.display()
                )));
            }
        };
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata_is_reparse_point(&metadata)
        {
            return Err(managed_path_error(
                "refusing to remove an unpublished output that is not a regular non-link file",
            ));
        }
        let identity = dunce::canonicalize(expected).map_err(|error| {
            managed_path_error(format!(
                "unable to resolve unpublished recording output {}: {error}",
                expected.display()
            ))
        })?;
        if identity.parent() != Some(roots.recordings.as_path())
            || !identity.starts_with(&roots.recordings)
        {
            return Err(managed_path_error(
                "refusing to remove an unpublished output outside the managed recordings directory",
            ));
        }
        match tokio::fs::remove_file(expected).await {
            Ok(()) => {
                tracing::info!(path = %expected.display(), "removed unpublished native recording output");
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(managed_path_error(format!(
                "unable to remove unpublished native recording output {}: {error}",
                expected.display()
            ))),
        }
    }

    pub(super) async fn error_after_output_cleanup(
        roots: &ManagedRecordingRoots,
        expected: &Path,
        primary: DomainError,
    ) -> DomainError {
        match Self::remove_unpublished_output(roots, expected).await {
            Ok(()) => primary,
            Err(cleanup) => DomainError::CleanupFailed(format!(
                "{primary}; managed output cleanup also failed: {cleanup}"
            )),
        }
    }

    pub(super) fn job_context(
        &self,
        job_id: Uuid,
    ) -> Result<Arc<HlaeRecordingJobContext>, DomainError> {
        self.job_contexts
            .lock()
            .map_err(|_| DomainError::Internal("HLAE job context lock was poisoned".to_owned()))?
            .get(&job_id)
            .cloned()
            .ok_or_else(|| {
                DomainError::Conflict(
                    "recording job has no active immutable HLAE preflight context".to_owned(),
                )
            })
    }

    #[cfg(test)]
    pub(super) async fn record_for_test(
        &self,
        config: &AppConfig,
        item: &PreparedRecording,
        cancellation: &RecordingCancellation,
        progress: &RecordingProgressSink,
    ) -> Result<RecordedClip, DomainError> {
        let owns_context = self.job_context(item.job_id).is_err();
        if owns_context {
            self.begin_job(config, std::slice::from_ref(item)).await?;
        }
        let result = self.record(config, item, cancellation, progress).await;
        if owns_context {
            let cleanup = self.finish_job(item.job_id).await;
            return match (result, cleanup) {
                (Ok(clip), Ok(())) => Ok(clip),
                (Err(error), Ok(())) => Err(error),
                (Ok(_), Err(cleanup)) => Err(cleanup),
                (Err(primary), Err(cleanup)) => Err(DomainError::CleanupFailed(format!(
                    "{primary}; additionally failed to clean test job context: {cleanup}"
                ))),
            };
        }
        result
    }
}
