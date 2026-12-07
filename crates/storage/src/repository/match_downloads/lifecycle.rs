use chrono::Utc;
use rusqlite::{Connection, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{DemoRecord, MatchDownloadJob, MatchDownloadStatus};

use crate::repository::demos::{DemoContentIdentity, merge_trusted_match_date, put_demo_row};
use crate::repository::steam_matches::{get_steam_match_document, put_steam_match_row};
use crate::repository::{Storage, collect_documents, encode, get_document};
use crate::{Result, StorageError};

impl Storage {
    /// Advances an owned download through its active stages without allowing
    /// stale progress or stage writers to undo cancellation or terminal truth.
    pub async fn advance_match_download(
        &self,
        job: MatchDownloadJob,
    ) -> Result<Option<MatchDownloadJob>> {
        if match_download_stage(job.status).is_none() {
            return Err(vibe_cs_domain::DomainError::InvalidInput(
                "match download advancement requires an active worker stage".to_owned(),
            )
            .into());
        }
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) =
                get_document::<MatchDownloadJob>(&transaction, "match_download_jobs", job.id)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            if current.match_record_id != job.match_record_id {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "match download job ownership changed".to_owned(),
                )
                .into());
            }
            if !match_download_update_is_monotonic(current.status, job.status) {
                transaction.commit()?;
                return Ok(Some(current));
            }
            let job = merge_match_download_progress(job, &current);
            put_match_download_job_row(&transaction, &job)?;
            transaction.commit()?;
            Ok(Some(job))
        })
        .await
    }

    /// Requests cancellation without allowing a stale caller to move a
    /// terminal job back into the active state set.
    pub async fn request_match_download_cancel(
        &self,
        id: Uuid,
    ) -> Result<Option<MatchDownloadJob>> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut job) =
                get_document::<MatchDownloadJob>(&transaction, "match_download_jobs", id)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            if !job.status.is_terminal() && job.status != MatchDownloadStatus::Cancelling {
                job.status = MatchDownloadStatus::Cancelling;
                job.updated_at = Utc::now();
                put_match_download_job_row(&transaction, &job)?;
            }
            transaction.commit()?;
            Ok(Some(job))
        })
        .await
    }

    /// Commits a terminal download outcome together with the linked Steam
    /// match. Only the still-active owning job may change the record.
    pub async fn finalize_match_download(
        &self,
        mut job: MatchDownloadJob,
        expected_demo: Option<DemoContentIdentity>,
    ) -> Result<Option<MatchDownloadJob>> {
        if !job.status.is_terminal() {
            return Err(vibe_cs_domain::DomainError::InvalidInput(
                "match download finalization requires a terminal status".to_owned(),
            )
            .into());
        }
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) =
                get_document::<MatchDownloadJob>(&transaction, "match_download_jobs", job.id)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            if current.match_record_id != job.match_record_id {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "match download job ownership changed".to_owned(),
                )
                .into());
            }
            if current.status.is_terminal() {
                transaction.commit()?;
                return Ok(Some(current));
            }
            if current.status == MatchDownloadStatus::Cancelling
                && job.status != MatchDownloadStatus::Cancelled
            {
                return Err(
                    vibe_cs_domain::DomainError::Conflict("download cancelled".to_owned()).into(),
                );
            }
            let Some(mut record) =
                get_steam_match_document(&transaction, &current.match_record_id)?
            else {
                return Err(vibe_cs_domain::DomainError::NotFound("Steam match".to_owned()).into());
            };
            job.created_at = current.created_at;
            record.updated_at = job.updated_at;
            match job.status {
                MatchDownloadStatus::Completed => {
                    let demo_id = job.demo_id.ok_or_else(|| {
                        vibe_cs_domain::DomainError::InvalidInput(
                            "completed match download requires a Demo".to_owned(),
                        )
                    })?;
                    let expected_demo = expected_demo.as_ref().ok_or_else(|| {
                        vibe_cs_domain::DomainError::InvalidInput(
                            "completed match download requires a verified Demo identity".to_owned(),
                        )
                    })?;
                    let Some(mut demo) =
                        get_document::<DemoRecord>(&transaction, "demos", demo_id)?
                    else {
                        return Err(vibe_cs_domain::DomainError::NotFound(
                            "downloaded Demo".to_owned(),
                        )
                        .into());
                    };
                    if expected_demo.id != demo_id
                        || expected_demo.path != demo.path
                        || expected_demo.status != demo.status
                        || demo.content_sha256.as_deref()
                            != Some(expected_demo.content_sha256.as_str())
                        || expected_demo.file_size != demo.file_size
                    {
                        return Err(vibe_cs_domain::DomainError::Conflict(
                            "downloaded Demo changed before completion".to_owned(),
                        )
                        .into());
                    }
                    if merge_trusted_match_date(&mut demo, record.played_at)? {
                        put_demo_row(&transaction, &demo)?;
                    }
                    record.demo_id = Some(demo_id);
                    record.demo_status = vibe_cs_domain::MatchDemoStatus::Downloaded;
                    record.last_error = None;
                }
                MatchDownloadStatus::Cancelled => {
                    record.demo_status = vibe_cs_domain::MatchDemoStatus::Available;
                    record.last_error = None;
                }
                MatchDownloadStatus::Failed => {
                    record.demo_status = vibe_cs_domain::MatchDemoStatus::Failed;
                    record.last_error.clone_from(&job.error);
                }
                _ => unreachable!("terminal status checked above"),
            }
            put_match_download_job_row(&transaction, &job)?;
            put_steam_match_row(&transaction, &record)?;
            transaction.commit()?;
            Ok(Some(job))
        })
        .await
    }

    /// Fails every active Steam download left without an in-process owner in
    /// one transaction so reservations and match truth cannot diverge.
    pub async fn recover_orphaned_match_downloads(&self, error: String) -> Result<u64> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut statement = transaction.prepare(
                "SELECT document_json FROM match_download_jobs \
                 WHERE status NOT IN ('completed', 'cancelled', 'failed') \
                 ORDER BY updated_at ASC",
            )?;
            let mut rows = statement.query([])?;
            let mut jobs = collect_documents::<MatchDownloadJob>(&mut rows)?;
            drop(rows);
            drop(statement);
            let now = Utc::now();
            for job in &mut jobs {
                let cancelled = job.status == MatchDownloadStatus::Cancelling;
                job.status = if cancelled {
                    MatchDownloadStatus::Cancelled
                } else {
                    MatchDownloadStatus::Failed
                };
                job.error = (!cancelled).then(|| error.clone());
                job.updated_at = now;
                let Some(mut record) =
                    get_steam_match_document(&transaction, &job.match_record_id)?
                else {
                    return Err(
                        vibe_cs_domain::DomainError::NotFound("Steam match".to_owned()).into(),
                    );
                };
                record.demo_status = if cancelled {
                    vibe_cs_domain::MatchDemoStatus::Available
                } else {
                    vibe_cs_domain::MatchDemoStatus::Failed
                };
                record.last_error = (!cancelled).then(|| error.clone());
                record.updated_at = now;
                put_match_download_job_row(&transaction, job)?;
                put_steam_match_row(&transaction, &record)?;
            }
            transaction.commit()?;
            u64::try_from(jobs.len()).map_err(|_| StorageError::IntegerOutOfRange(u64::MAX))
        })
        .await
    }
}

pub(super) fn put_match_download_job_row(
    connection: &Connection,
    job: &MatchDownloadJob,
) -> Result<()> {
    connection.execute(
        "INSERT INTO match_download_jobs(id, match_record_id, status, updated_at, document_json) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(id) DO UPDATE SET match_record_id = excluded.match_record_id, \
         status = excluded.status, updated_at = excluded.updated_at, \
         document_json = excluded.document_json",
        params![
            job.id.to_string(),
            job.match_record_id,
            match_download_status_text(job.status),
            job.updated_at.to_rfc3339(),
            encode(job)?
        ],
    )?;
    Ok(())
}

const fn match_download_stage(status: MatchDownloadStatus) -> Option<u8> {
    match status {
        MatchDownloadStatus::Queued => Some(0),
        MatchDownloadStatus::Downloading => Some(1),
        MatchDownloadStatus::Decompressing => Some(2),
        MatchDownloadStatus::Importing => Some(3),
        MatchDownloadStatus::Completed
        | MatchDownloadStatus::Cancelling
        | MatchDownloadStatus::Cancelled
        | MatchDownloadStatus::Failed => None,
    }
}

pub(super) fn match_download_update_is_monotonic(
    current: MatchDownloadStatus,
    proposed: MatchDownloadStatus,
) -> bool {
    if current.is_terminal() || current == MatchDownloadStatus::Cancelling {
        return false;
    }
    match (
        match_download_stage(current),
        match_download_stage(proposed),
    ) {
        (Some(current), Some(proposed)) => proposed >= current,
        (Some(_), None) | (None, _) => false,
    }
}

pub(super) fn merge_match_download_progress(
    mut proposed: MatchDownloadJob,
    current: &MatchDownloadJob,
) -> MatchDownloadJob {
    proposed.created_at = current.created_at;
    proposed.downloaded_bytes = proposed.downloaded_bytes.max(current.downloaded_bytes);
    proposed.total_bytes = proposed.total_bytes.or(current.total_bytes);
    proposed.progress = proposed.progress.max(current.progress);
    if proposed.updated_at < current.updated_at {
        proposed.updated_at = current.updated_at;
    }
    proposed
}

fn match_download_status_text(status: MatchDownloadStatus) -> &'static str {
    match status {
        MatchDownloadStatus::Queued => "queued",
        MatchDownloadStatus::Downloading => "downloading",
        MatchDownloadStatus::Decompressing => "decompressing",
        MatchDownloadStatus::Importing => "importing",
        MatchDownloadStatus::Completed => "completed",
        MatchDownloadStatus::Cancelling => "cancelling",
        MatchDownloadStatus::Cancelled => "cancelled",
        MatchDownloadStatus::Failed => "failed",
    }
}
