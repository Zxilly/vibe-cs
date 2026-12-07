use std::{
    path::{Path, PathBuf},
    sync::Mutex as StdMutex,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;
use vibe_cs_demo::{ParseCancellation, ValidationLimits, validate_demo};
use vibe_cs_domain::{DemoRecord, DemoStatus, DomainError, MatchDownloadJob, MatchDownloadStatus};
use vibe_cs_integrations::{DemoDownloadObserver, DemoDownloadProgress, IntegrationError};
use vibe_cs_storage::{
    DemoCatalogIdentity, DemoContentIdentity, DemoContentRecovery, Storage, StorageError,
};

use super::{RuntimeIntegrationPort, io_error, storage_error};

impl RuntimeIntegrationPort {
    pub(super) async fn persist_match_download_terminal(
        &self,
        mut desired: MatchDownloadJob,
        mut expected_demo: Option<DemoContentIdentity>,
    ) -> Result<MatchDownloadJob, DomainError> {
        const INITIAL_RETRY_DELAY: Duration = Duration::from_millis(100);
        const MAX_RETRY_DELAY: Duration = Duration::from_secs(5);
        let mut attempt = 0_u64;
        let mut retry_delay = INITIAL_RETRY_DELAY;
        loop {
            attempt = attempt.saturating_add(1);
            let current = match self.storage.get_match_download_job(desired.id).await {
                Ok(Some(current)) => current,
                Ok(None) => return Err(DomainError::NotFound("Steam download job".to_owned())),
                Err(error) => {
                    tracing::warn!(
                        %error,
                        job_id = %desired.id,
                        attempt,
                        retry_delay_ms = retry_delay.as_millis(),
                        "unable to inspect Steam download before terminal reconciliation"
                    );
                    tokio::time::sleep(retry_delay).await;
                    retry_delay = retry_delay.saturating_mul(2).min(MAX_RETRY_DELAY);
                    continue;
                }
            };
            if current.status.is_terminal() {
                return Ok(current);
            }
            desired.downloaded_bytes = desired.downloaded_bytes.max(current.downloaded_bytes);
            desired.total_bytes = desired.total_bytes.or(current.total_bytes);
            desired.progress = desired.progress.max(current.progress);
            if current.status == MatchDownloadStatus::Cancelling {
                desired.status = MatchDownloadStatus::Cancelled;
                desired.demo_id = None;
                desired.error = None;
                expected_demo = None;
            }
            desired.updated_at = Utc::now();
            #[cfg(test)]
            if self
                .steam_terminal_failure_budget
                .try_update(
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                    |remaining| remaining.checked_sub(1),
                )
                .is_ok()
            {
                tracing::warn!(
                    job_id = %desired.id,
                    attempt,
                    retry_delay_ms = retry_delay.as_millis(),
                    "retrying injected Steam terminal persistence failure"
                );
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay.saturating_mul(2).min(MAX_RETRY_DELAY);
                continue;
            }
            match self
                .storage
                .finalize_match_download(desired.clone(), expected_demo.clone())
                .await
            {
                Ok(Some(job)) => return Ok(job),
                Ok(None) => return Err(DomainError::NotFound("Steam download job".to_owned())),
                Err(StorageError::Domain(error)) => return Err(error),
                Err(error) => {
                    tracing::warn!(
                        %error,
                        job_id = %desired.id,
                        attempt,
                        retry_delay_ms = retry_delay.as_millis(),
                        "retrying Steam download terminal persistence"
                    );
                }
            }
            tokio::time::sleep(retry_delay).await;
            retry_delay = retry_delay.saturating_mul(2).min(MAX_RETRY_DELAY);
        }
    }

    pub(super) async fn advance_steam_download(
        &self,
        job: &mut MatchDownloadJob,
    ) -> Result<(), DomainError> {
        let requested_status = job.status;
        let current = self
            .storage
            .advance_match_download(job.clone())
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::NotFound("Steam download job".to_owned()))?;
        let advanced = current.status == requested_status;
        *job = current;
        if advanced {
            Ok(())
        } else if matches!(
            job.status,
            MatchDownloadStatus::Cancelling | MatchDownloadStatus::Cancelled
        ) {
            Err(DomainError::Conflict("download cancelled".to_owned()))
        } else {
            Err(DomainError::Conflict(
                "Steam download job is no longer owned by this worker".to_owned(),
            ))
        }
    }
}

#[derive(Debug)]
pub(super) struct JobDownloadObserver {
    storage: Storage,
    job_id: Uuid,
    last: StdMutex<(Instant, u64)>,
}

impl JobDownloadObserver {
    pub(super) fn new(storage: Storage, job_id: Uuid) -> Self {
        Self {
            storage,
            job_id,
            last: StdMutex::new((
                Instant::now()
                    .checked_sub(Duration::from_secs(1))
                    .unwrap_or_else(Instant::now),
                0,
            )),
        }
    }
}

#[async_trait]
impl DemoDownloadObserver for JobDownloadObserver {
    async fn update(&self, progress: DemoDownloadProgress) -> Result<(), IntegrationError> {
        let should_persist = {
            let mut last = self.last.lock().map_err(|_| {
                IntegrationError::Protocol("download progress lock was poisoned".to_owned())
            })?;
            let complete = progress
                .total_bytes
                .is_some_and(|total| progress.downloaded_bytes >= total);
            if !complete
                && progress.downloaded_bytes.saturating_sub(last.1) < 1024 * 1024
                && last.0.elapsed() < Duration::from_millis(500)
            {
                false
            } else {
                *last = (Instant::now(), progress.downloaded_bytes);
                true
            }
        };
        if !should_persist {
            return Ok(());
        }
        let Some(mut job) = self
            .storage
            .get_match_download_job(self.job_id)
            .await
            .map_err(|error| IntegrationError::Protocol(error.to_string()))?
        else {
            return Err(IntegrationError::Protocol(
                "download job disappeared while reporting progress".to_owned(),
            ));
        };
        if job.status != MatchDownloadStatus::Downloading {
            return Ok(());
        }
        job.downloaded_bytes = progress.downloaded_bytes;
        job.total_bytes = progress.total_bytes;
        job.progress = progress.total_bytes.map_or(job.progress, |total| {
            if total == 0 {
                0.0
            } else {
                let bounded = progress.downloaded_bytes.min(total);
                let downloaded = u32::try_from(bounded).unwrap_or(u32::MAX);
                let total = u32::try_from(total).unwrap_or(u32::MAX);
                (f64::from(downloaded) / f64::from(total) * 0.9).clamp(0.0, 0.9)
            }
        });
        job.updated_at = Utc::now();
        self.storage
            .advance_match_download(job)
            .await
            .map_err(|error| IntegrationError::Protocol(error.to_string()))?
            .ok_or_else(|| {
                IntegrationError::Protocol(
                    "download job disappeared while reporting progress".to_owned(),
                )
            })?;
        Ok(())
    }
}

#[cfg(test)]
pub(super) async fn import_downloaded_demo(
    storage: &Storage,
    path: &Path,
    played_at: Option<DateTime<Utc>>,
) -> Result<DemoRecord, DomainError> {
    import_downloaded_demo_replacing(storage, path, played_at, None).await
}

pub(super) async fn import_downloaded_demo_replacing(
    storage: &Storage,
    path: &Path,
    played_at: Option<DateTime<Utc>>,
    replace_demo: Option<DemoCatalogIdentity>,
) -> Result<DemoRecord, DomainError> {
    let canonical = tokio::fs::canonicalize(path)
        .await
        .map(|resolved| dunce::simplified(&resolved).to_path_buf())
        .map_err(|error| io_error("resolve downloaded demo", &error))?;
    let validation_path = canonical.clone();
    let validated = tokio::task::spawn_blocking(move || {
        validate_demo(
            &validation_path,
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
    })
    .await
    .map_err(|error| DomainError::Internal(format!("demo validation task failed: {error}")))?
    .map_err(|error| DomainError::InvalidInput(error.to_string()))?;
    let file_name = validated
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            DomainError::InvalidInput("downloaded demo file name is invalid".to_owned())
        })?
        .to_owned();
    let display_name = validated
        .path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or(&file_name)
        .to_owned();
    let now = Utc::now();
    let validated_path = validated.path.clone();
    let validated_sha256 = validated.sha256.clone();
    let validated_size = validated.size;
    let result = storage
        .put_content_addressed_demo_observed(
            DemoRecord {
                id: replace_demo
                    .as_ref()
                    .map_or_else(Uuid::new_v4, |identity| identity.id),
                path: validated.path.to_string_lossy().into_owned(),
                file_name,
                display_name,
                source: "download".to_owned(),
                status: DemoStatus::Discovered,
                map_name: None,
                match_date: played_at,
                duration_seconds: None,
                total_rounds: None,
                team_a_name: None,
                team_b_name: None,
                team_a_score: None,
                team_b_score: None,
                player_names: Vec::new(),
                remark: "Steam 比赛历史下载".to_owned(),
                content_sha256: Some(validated_sha256.clone()),
                file_size: validated_size,
                created_at: now,
                updated_at: now,
            },
            replace_demo,
        )
        .await
        .map_err(|error| storage_error(&error))?;
    let mut demo = result.into_demo();
    if Path::new(&demo.path) != validated_path {
        if reusable_downloaded_demo(&demo).await {
            tokio::fs::remove_file(&validated_path)
                .await
                .map_err(|error| io_error("remove duplicate downloaded demo", &error))?;
        } else {
            let expected = DemoContentIdentity {
                id: demo.id,
                path: demo.path.clone(),
                status: demo.status,
                content_sha256: demo.content_sha256.clone().ok_or_else(|| {
                    DomainError::Conflict(
                        "content-addressed Demo lost its fingerprint before recovery".to_owned(),
                    )
                })?,
                file_size: demo.file_size,
            };
            demo = storage
                .recover_content_addressed_demo(DemoContentRecovery {
                    expected,
                    verified_path: validated_path.to_string_lossy().into_owned(),
                    verified_file_name: validated_path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .ok_or_else(|| {
                            DomainError::InvalidInput(
                                "downloaded demo file name is invalid".to_owned(),
                            )
                        })?
                        .to_owned(),
                    verified_size: validated_size,
                    verified_sha256: validated_sha256,
                })
                .await
                .map_err(|error| storage_error(&error))?
                .ok_or_else(|| DomainError::NotFound("cataloged Demo".to_owned()))?;
        }
    }
    Ok(demo)
}

pub(super) async fn reusable_downloaded_demo(demo: &DemoRecord) -> bool {
    if demo.status == DemoStatus::Missing {
        return false;
    }
    let Some(expected_hash) = demo.content_sha256.clone() else {
        return false;
    };
    let expected_size = demo.file_size;
    let path = PathBuf::from(&demo.path);
    tokio::task::spawn_blocking(move || {
        validate_demo(
            &path,
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .is_ok_and(|validated| validated.size == expected_size && validated.sha256 == expected_hash)
    })
    .await
    .unwrap_or(false)
}

pub(super) fn demo_content_identity(demo: &DemoRecord) -> Result<DemoContentIdentity, DomainError> {
    Ok(DemoContentIdentity {
        id: demo.id,
        path: demo.path.clone(),
        status: demo.status,
        content_sha256: demo.content_sha256.clone().ok_or_else(|| {
            DomainError::Conflict("downloaded Demo lost its content fingerprint".to_owned())
        })?,
        file_size: demo.file_size,
    })
}
