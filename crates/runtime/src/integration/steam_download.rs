use std::{path::Path, sync::Arc};

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{
    AppConfig, DomainError, JobFailureCode, MatchDownloadJob, MatchDownloadStatus, SteamMatchRecord,
};
use vibe_cs_integrations::{
    DemoDecompressionLimits, DemoDownloadObserver, DemoDownloadRequest, DownloadCancellation,
    SecretString, SteamMatchReference, decompress_bz2_archive_cancellable, is_steam_id,
};
use vibe_cs_storage::{DemoCatalogIdentity, DemoContentIdentity, MatchDownloadClaim};

use super::{
    RuntimeIntegrationPort, integration_error, io_error, json_error, parse_request_uuid,
    steam_import::{
        JobDownloadObserver, demo_content_identity, import_downloaded_demo_replacing,
        reusable_downloaded_demo,
    },
    storage_error,
};

const MAXIMUM_STEAM_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;
const MAXIMUM_STEAM_DEMO_BYTES: u64 = 2 * 1024 * 1024 * 1024;

impl RuntimeIntegrationPort {
    pub(super) async fn start_steam_download(
        &self,
        config: &AppConfig,
        request: &Value,
    ) -> Result<Value, DomainError> {
        let runtime = self.clone();
        let config = config.clone();
        let request = request.clone();
        let (response, receiver) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            runtime
                .start_steam_download_owned(&config, &request, response)
                .await;
        });
        receiver.await.map_err(|_| {
            DomainError::Internal(
                "Steam download owner stopped before reporting its claim".to_owned(),
            )
        })?
    }

    async fn start_steam_download_owned(
        &self,
        config: &AppConfig,
        request: &Value,
        response: tokio::sync::oneshot::Sender<Result<Value, DomainError>>,
    ) {
        let result = self.start_steam_download_inner(config, request).await;
        if response.send(result).is_err() {
            tracing::debug!("Steam download requester left after detached owner started");
        }
    }

    async fn start_steam_download_inner(
        &self,
        config: &AppConfig,
        request: &Value,
    ) -> Result<Value, DomainError> {
        let steam_id = config.steam.steam_id.as_str();
        if !is_steam_id(steam_id) {
            return Err(DomainError::DependencyUnavailable(
                "Steam match downloads are not configured; connect a Steam account in Settings"
                    .to_owned(),
            ));
        }
        let web_api_key = config.steam.web_api_key.as_str();
        if web_api_key.len() != 32
            || !web_api_key
                .bytes()
                .all(|character| character.is_ascii_hexdigit())
        {
            return Err(DomainError::DependencyUnavailable(
                "Steam match downloads are not configured; add a valid Web API key in Settings"
                    .to_owned(),
            ));
        }
        let match_record_id = request
            .get("match_id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| DomainError::InvalidInput("match_id is required".to_owned()))?;
        let record = self
            .storage
            .get_steam_match(match_record_id)
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::NotFound("Steam match".to_owned()))?;
        if record.steam_id != steam_id {
            return Err(DomainError::NotFound("Steam match".to_owned()));
        }
        if let Some(demo_id) = record.demo_id
            && let Some(demo) = self
                .storage
                .get_demo(demo_id)
                .await
                .map_err(|error| storage_error(&error))?
            && reusable_downloaded_demo(&demo).await
        {
            let Some(content_sha256) = demo.content_sha256.clone() else {
                return Err(DomainError::Conflict(
                    "reusable downloaded Demo lost its content identity".to_owned(),
                ));
            };
            let completed = self
                .storage
                .complete_existing_match_download(
                    record.id.clone(),
                    record.demo_id,
                    demo_id,
                    DemoContentIdentity {
                        id: demo.id,
                        path: demo.path.clone(),
                        status: demo.status,
                        content_sha256,
                        file_size: demo.file_size,
                    },
                    Uuid::new_v4(),
                )
                .await
                .map_err(|error| storage_error(&error))?
                .ok_or_else(|| {
                    DomainError::NotFound("Steam match or downloaded Demo".to_owned())
                })?;
            let job = match completed {
                MatchDownloadClaim::Claimed { job, .. } | MatchDownloadClaim::Existing(job) => job,
            };
            return serde_json::to_value(job).map_err(|error| json_error(&error));
        }

        let claim = self
            .storage
            .claim_match_download(record.id.clone(), record.demo_id, Uuid::new_v4())
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::NotFound("Steam match".to_owned()))?;
        let (job, record, linked_demo) = match claim {
            MatchDownloadClaim::Existing(job) => {
                return serde_json::to_value(job).map_err(|error| json_error(&error));
            }
            MatchDownloadClaim::Claimed {
                job,
                record,
                linked_demo,
            } => (job, *record, linked_demo),
        };

        let cancellation = DownloadCancellation::default();
        self.steam_downloads
            .lock()
            .await
            .insert(job.id, cancellation.clone());
        let response_job = job.clone();
        let runtime = self.clone();
        let api_key = web_api_key.to_owned();
        tokio::spawn(async move {
            let job_id = job.id;
            let panic_job = job.clone();
            let worker_runtime = runtime.clone();
            let worker = tokio::spawn(async move {
                worker_runtime
                    .run_steam_download(job, record, linked_demo, api_key, cancellation)
                    .await;
            });
            if let Err(error) = worker.await {
                let mut terminal = panic_job;
                terminal.status = MatchDownloadStatus::Failed;
                // The worker task itself died — a panic or a cancelled join, not
                // a download that failed on its own terms. Retrying is the right
                // offer, which `Interrupted` makes and `Unknown` would not.
                terminal.error_code = Some(JobFailureCode::Interrupted);
                terminal.error = Some(format!(
                    "Steam download worker stopped unexpectedly: {error}"
                ));
                terminal.updated_at = Utc::now();
                if let Err(reconcile_error) = runtime
                    .persist_match_download_terminal(terminal, None)
                    .await
                {
                    tracing::error!(%reconcile_error, %job_id, "unable to reconcile panicked Steam download");
                }
            }
            runtime.steam_downloads.lock().await.remove(&job_id);
        });
        serde_json::to_value(response_job).map_err(|error| json_error(&error))
    }

    async fn run_steam_download(
        &self,
        mut job: MatchDownloadJob,
        mut record: SteamMatchRecord,
        linked_demo: Option<DemoCatalogIdentity>,
        api_key: String,
        cancellation: DownloadCancellation,
    ) {
        let result = self
            .run_steam_download_inner(
                &mut job,
                &mut record,
                linked_demo,
                &api_key,
                cancellation.clone(),
            )
            .await;
        if let Err(error) = result {
            let cancelled = cancellation.is_cancelled()
                || matches!(error, DomainError::Conflict(ref message) if message == "download cancelled");
            job.status = if cancelled {
                MatchDownloadStatus::Cancelled
            } else {
                MatchDownloadStatus::Failed
            };
            job.error = (!cancelled).then(|| error.to_string());
            job.error_code = if cancelled {
                Some(JobFailureCode::Cancelled)
            } else {
                Some(JobFailureCode::from(&error))
            };
            job.updated_at = Utc::now();
            if let Err(storage_error) = self
                .persist_match_download_terminal(job.clone(), None)
                .await
            {
                tracing::error!(%storage_error, job_id = %job.id, "unable to atomically persist failed Steam download");
            }
        }
    }

    async fn run_steam_download_inner(
        &self,
        job: &mut MatchDownloadJob,
        record: &mut SteamMatchRecord,
        linked_demo: Option<DemoCatalogIdentity>,
        api_key: &str,
        cancellation: DownloadCancellation,
    ) -> Result<(), DomainError> {
        let match_id = record.match_id.parse::<u64>().map_err(|_| {
            DomainError::InvalidInput("stored match identifier is invalid".to_owned())
        })?;
        let outcome_id = record.outcome_id.parse::<u64>().map_err(|_| {
            DomainError::InvalidInput("stored outcome identifier is invalid".to_owned())
        })?;
        let reference = SteamMatchReference {
            sharing_code: String::new(),
            match_id,
            outcome_id,
            token: record.token,
        };
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict("download cancelled".to_owned()));
        }
        let directory = self.data_dir.join("downloads/steam");
        tokio::fs::create_dir_all(&directory)
            .await
            .map_err(|error| io_error("create Steam download directory", &error))?;
        let archive = directory.join(format!("{match_id}_{outcome_id}.dem.bz2"));
        let demo_path = directory.join(format!("{match_id}_{outcome_id}.dem"));
        if demo_path.is_file() {
            match self
                .complete_steam_import(job, record, linked_demo.clone(), &demo_path, &cancellation)
                .await
            {
                Ok(()) => return Ok(()),
                Err(DomainError::InvalidInput(error)) => {
                    tracing::warn!(%error, path = %demo_path.display(), "discarding invalid recovered Steam demo");
                    tokio::fs::remove_file(&demo_path)
                        .await
                        .map_err(|error| io_error("remove invalid recovered Steam demo", &error))?;
                }
                Err(error) => return Err(error),
            }
        }
        if archive.exists() {
            tokio::fs::remove_file(&archive)
                .await
                .map_err(|error| io_error("remove stale Steam archive", &error))?;
        }

        job.status = MatchDownloadStatus::Downloading;
        job.updated_at = Utc::now();
        self.advance_steam_download(job).await?;
        let observer: Arc<dyn DemoDownloadObserver> =
            Arc::new(JobDownloadObserver::new(self.storage.clone(), job.id));
        self.steam_backend
            .download(
                SecretString::new(api_key),
                DemoDownloadRequest {
                    url: reference.replay_url().map_err(integration_error)?,
                    destination: archive.clone(),
                    maximum_bytes: MAXIMUM_STEAM_ARCHIVE_BYTES,
                },
                cancellation.clone(),
                observer,
            )
            .await
            .map_err(integration_error)?;

        if let Some(progress_job) = self
            .storage
            .get_match_download_job(job.id)
            .await
            .map_err(|error| storage_error(&error))?
        {
            job.downloaded_bytes = progress_job.downloaded_bytes;
            job.total_bytes = progress_job.total_bytes;
            job.progress = progress_job.progress;
        }
        job.status = MatchDownloadStatus::Decompressing;
        job.progress = job.progress.max(0.9);
        job.updated_at = Utc::now();
        self.advance_steam_download(job).await?;
        let archive_for_worker = archive.clone();
        let demo_for_worker = demo_path.clone();
        let cancellation_for_worker = cancellation.clone();
        let decompression_task = tokio::task::spawn_blocking(move || {
            decompress_bz2_archive_cancellable(
                &archive_for_worker,
                &demo_for_worker,
                DemoDecompressionLimits {
                    maximum_archive_bytes: MAXIMUM_STEAM_ARCHIVE_BYTES,
                    maximum_demo_bytes: MAXIMUM_STEAM_DEMO_BYTES,
                },
                &cancellation_for_worker,
            )
        })
        .await;
        let _ = tokio::fs::remove_file(&archive).await;
        let decompression = decompression_task.map_err(|error| {
            DomainError::Internal(format!("demo decompression task failed: {error}"))
        })?;
        decompression.map_err(integration_error)?;
        if cancellation.is_cancelled() {
            let _ = tokio::fs::remove_file(&demo_path).await;
            return Err(DomainError::Conflict("download cancelled".to_owned()));
        }

        self.complete_steam_import(job, record, linked_demo, &demo_path, &cancellation)
            .await
    }

    async fn complete_steam_import(
        &self,
        job: &mut MatchDownloadJob,
        record: &mut SteamMatchRecord,
        linked_demo: Option<DemoCatalogIdentity>,
        demo_path: &Path,
        cancellation: &DownloadCancellation,
    ) -> Result<(), DomainError> {
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict("download cancelled".to_owned()));
        }
        job.status = MatchDownloadStatus::Importing;
        job.progress = 0.97;
        job.updated_at = Utc::now();
        self.advance_steam_download(job).await?;
        let demo = import_downloaded_demo_replacing(
            &self.storage,
            demo_path,
            record.played_at,
            linked_demo,
        )
        .await?;
        let demo_identity = demo_content_identity(&demo)?;
        if cancellation.is_cancelled() {
            return Err(DomainError::Conflict("download cancelled".to_owned()));
        }
        job.status = MatchDownloadStatus::Completed;
        job.progress = 1.0;
        job.demo_id = Some(demo.id);
        job.error = None;
        job.updated_at = Utc::now();
        let finalized = self
            .persist_match_download_terminal(job.clone(), Some(demo_identity))
            .await?;
        let completed = finalized.status == MatchDownloadStatus::Completed;
        *job = finalized;
        if !completed {
            return Err(DomainError::Conflict("download cancelled".to_owned()));
        }
        Ok(())
    }

    pub(super) async fn steam_download_status(
        &self,
        request: &Value,
    ) -> Result<Value, DomainError> {
        let id = parse_request_uuid(request, "job_id")?;
        let job = self
            .storage
            .get_match_download_job(id)
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::NotFound("Steam download job".to_owned()))?;
        serde_json::to_value(job).map_err(|error| json_error(&error))
    }

    pub(super) async fn list_active_steam_downloads(
        &self,
        config: &AppConfig,
    ) -> Result<Value, DomainError> {
        if config.steam.steam_id.trim().is_empty() {
            return Ok(json!([]));
        }
        let jobs = self
            .storage
            .list_active_match_download_jobs()
            .await
            .map_err(|error| storage_error(&error))?;
        let mut account_jobs = Vec::new();
        for job in jobs {
            let record = self
                .storage
                .get_steam_match(job.match_record_id.clone())
                .await
                .map_err(|error| storage_error(&error))?;
            if record.is_some_and(|record| record.steam_id == config.steam.steam_id) {
                account_jobs.push(job);
            }
        }
        serde_json::to_value(account_jobs).map_err(|error| json_error(&error))
    }

    pub(super) async fn cancel_steam_download(
        &self,
        request: &Value,
    ) -> Result<Value, DomainError> {
        let id = parse_request_uuid(request, "job_id")?;
        let mut job = self
            .storage
            .request_match_download_cancel(id)
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::NotFound("Steam download job".to_owned()))?;
        if job.status.is_terminal() {
            return serde_json::to_value(job).map_err(|error| json_error(&error));
        }
        if let Some(cancellation) = self.steam_downloads.lock().await.get(&id) {
            cancellation.cancel();
        } else {
            job.status = MatchDownloadStatus::Cancelled;
            job.error = None;
            job.updated_at = Utc::now();
            job = self
                .persist_match_download_terminal(job.clone(), None)
                .await?;
        }
        serde_json::to_value(job).map_err(|error| json_error(&error))
    }
}
