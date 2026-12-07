mod lifecycle;

use chrono::Utc;
use rusqlite::{OptionalExtension, TransactionBehavior};
use uuid::Uuid;
use vibe_cs_domain::{DemoRecord, MatchDownloadJob, MatchDownloadStatus, SteamMatchRecord};

use self::lifecycle::{
    match_download_update_is_monotonic, merge_match_download_progress, put_match_download_job_row,
};
use super::demos::{
    DemoCatalogIdentity, DemoContentIdentity, demo_catalog_identity, merge_trusted_match_date,
    put_demo_row,
};
use super::steam_matches::{get_steam_match_document, put_steam_match_row};
use super::{Storage, collect_documents, decode, get_document};
use crate::Result;

#[derive(Debug, Clone, PartialEq)]
pub enum MatchDownloadClaim {
    Claimed {
        job: MatchDownloadJob,
        record: Box<SteamMatchRecord>,
        linked_demo: Option<DemoCatalogIdentity>,
    },
    Existing(MatchDownloadJob),
}

impl Storage {
    pub async fn get_match_download_job(&self, id: Uuid) -> Result<Option<MatchDownloadJob>> {
        self.run(move |connection| get_document(connection, "match_download_jobs", id))
            .await
    }

    /// Atomically claims the only active download slot for a Steam match and
    /// transitions its current record to `Downloading` in the same transaction.
    pub async fn claim_match_download(
        &self,
        match_record_id: impl Into<String>,
        observed_demo_id: Option<Uuid>,
        job_id: Uuid,
    ) -> Result<Option<MatchDownloadClaim>> {
        let match_record_id = match_record_id.into();
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut record) = get_steam_match_document(&transaction, &match_record_id)? else {
                transaction.commit()?;
                return Ok(None);
            };
            let existing = transaction
                .query_row(
                    "SELECT document_json FROM match_download_jobs \
                     WHERE match_record_id = ?1 AND status NOT IN ('completed', 'cancelled', 'failed') \
                     LIMIT 1",
                    [&match_record_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(existing) = existing {
                let existing = decode(&existing)?;
                transaction.commit()?;
                return Ok(Some(MatchDownloadClaim::Existing(existing)));
            }
            if record.demo_id != observed_demo_id {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "Steam match Demo link changed before the download claim".to_owned(),
                )
                .into());
            }
            let linked_demo = record
                .demo_id
                .map(|id| get_document::<DemoRecord>(&transaction, "demos", id))
                .transpose()?
                .flatten()
                .as_ref()
                .map(demo_catalog_identity);
            let now = Utc::now();
            let job = MatchDownloadJob {
                id: job_id,
                match_record_id: record.id.clone(),
                status: MatchDownloadStatus::Queued,
                downloaded_bytes: 0,
                total_bytes: None,
                progress: 0.0,
                demo_id: None,
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            };
            put_match_download_job_row(&transaction, &job)?;
            record.demo_status = vibe_cs_domain::MatchDemoStatus::Downloading;
            record.last_error = None;
            record.updated_at = now;
            put_steam_match_row(&transaction, &record)?;
            transaction.commit()?;
            Ok(Some(MatchDownloadClaim::Claimed {
                job,
                record: Box::new(record),
                linked_demo,
            }))
        })
        .await
    }

    /// Atomically records that an exact, already-cataloged Demo satisfies the
    /// match download. An existing active owner wins and is returned unchanged.
    pub async fn complete_existing_match_download(
        &self,
        match_record_id: impl Into<String>,
        observed_demo_id: Option<Uuid>,
        demo_id: Uuid,
        observed_demo: DemoContentIdentity,
        job_id: Uuid,
    ) -> Result<Option<MatchDownloadClaim>> {
        let match_record_id = match_record_id.into();
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut record) = get_steam_match_document(&transaction, &match_record_id)? else {
                transaction.commit()?;
                return Ok(None);
            };
            let existing = transaction
                .query_row(
                    "SELECT document_json FROM match_download_jobs \
                     WHERE match_record_id = ?1 AND status NOT IN ('completed', 'cancelled', 'failed') \
                     LIMIT 1",
                    [&match_record_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(existing) = existing {
                let existing = decode(&existing)?;
                transaction.commit()?;
                return Ok(Some(MatchDownloadClaim::Existing(existing)));
            }
            if record.demo_id != observed_demo_id || record.demo_id != Some(demo_id) {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "Steam match Demo link changed before fast-path completion".to_owned(),
                )
                .into());
            }
            let Some(mut demo) = get_document::<DemoRecord>(&transaction, "demos", demo_id)? else {
                transaction.commit()?;
                return Ok(None);
            };
            if observed_demo.id != demo.id
                || observed_demo.path != demo.path
                || observed_demo.status != demo.status
                || demo.content_sha256.as_deref() != Some(observed_demo.content_sha256.as_str())
                || observed_demo.file_size != demo.file_size
            {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "downloaded Demo changed after fast-path validation".to_owned(),
                )
                .into());
            }
            if merge_trusted_match_date(&mut demo, record.played_at)? {
                put_demo_row(&transaction, &demo)?;
            }
            let now = Utc::now();
            let job = MatchDownloadJob {
                id: job_id,
                match_record_id: record.id.clone(),
                status: MatchDownloadStatus::Completed,
                downloaded_bytes: 0,
                total_bytes: None,
                progress: 1.0,
                demo_id: Some(demo_id),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            };
            record.demo_id = Some(demo_id);
            record.demo_status = vibe_cs_domain::MatchDemoStatus::Downloaded;
            record.last_error = None;
            record.updated_at = now;
            put_match_download_job_row(&transaction, &job)?;
            put_steam_match_row(&transaction, &record)?;
            transaction.commit()?;
            Ok(Some(MatchDownloadClaim::Claimed {
                job,
                record: Box::new(record),
                linked_demo: Some(demo_catalog_identity(&demo)),
            }))
        })
        .await
    }

    pub async fn get_active_match_download_job(
        &self,
        match_record_id: impl Into<String>,
    ) -> Result<Option<MatchDownloadJob>> {
        let match_record_id = match_record_id.into();
        self.run(move |connection| {
            let json = connection
                .query_row(
                    "SELECT document_json FROM match_download_jobs \
                     WHERE match_record_id = ?1 AND status NOT IN ('completed', 'cancelled', 'failed') \
                     ORDER BY updated_at DESC LIMIT 1",
                    [match_record_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            json.map(|json| decode(&json)).transpose()
        })
        .await
    }

    pub async fn list_active_match_download_jobs(&self) -> Result<Vec<MatchDownloadJob>> {
        self.run(|connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM match_download_jobs \
                 WHERE status NOT IN ('completed', 'cancelled', 'failed') \
                 ORDER BY updated_at ASC",
            )?;
            let mut rows = statement.query([])?;
            collect_documents(&mut rows)
        })
        .await
    }

    /// Lists every persisted match download job, including terminal history.
    ///
    /// The match-history polling endpoint intentionally exposes active jobs only. Cross-workflow
    /// activity views need stored terminal outcomes too, so this read model keeps that distinction
    /// explicit instead of treating a missing active job as a successful download.
    pub async fn list_match_download_jobs(&self) -> Result<Vec<MatchDownloadJob>> {
        self.list_documents("match_download_jobs", "updated_at DESC")
            .await
    }

    pub async fn put_match_download_job(&self, job: MatchDownloadJob) -> Result<MatchDownloadJob> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) =
                get_document::<MatchDownloadJob>(&transaction, "match_download_jobs", job.id)?
            else {
                put_match_download_job_row(&transaction, &job)?;
                transaction.commit()?;
                return Ok(job);
            };
            if current.match_record_id != job.match_record_id {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "match download job ownership changed".to_owned(),
                )
                .into());
            }
            if !match_download_update_is_monotonic(current.status, job.status) {
                transaction.commit()?;
                return Ok(current);
            }
            let job = merge_match_download_progress(job, &current);
            put_match_download_job_row(&transaction, &job)?;
            transaction.commit()?;
            Ok(job)
        })
        .await
    }
}
