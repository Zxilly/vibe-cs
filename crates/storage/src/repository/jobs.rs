use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_domain::{ExportJob, PendingExportChain, RecordingJob};

use super::{Storage, collect_documents, decode, encode, get_document, job_status_text};
use crate::{Result, StorageError};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ExportJobRecord {
    pub kind: String,
    pub job: ExportJob,
}

impl Storage {
    pub async fn list_export_jobs(&self, project_id: Option<Uuid>) -> Result<Vec<ExportJobRecord>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM export_jobs \
                 WHERE (?1 IS NULL OR project_id = ?1) ORDER BY updated_at DESC",
            )?;
            let mut rows = statement.query([project_id.map(|id| id.to_string())])?;
            collect_documents(&mut rows)
        })
        .await
    }

    pub async fn list_export_jobs_limited(
        &self,
        project_id: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<ExportJobRecord>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM export_jobs \
                 WHERE (?1 IS NULL OR project_id = ?1) ORDER BY updated_at DESC LIMIT ?2",
            )?;
            let mut rows = statement.query(params![project_id.map(|id| id.to_string()), limit])?;
            collect_documents(&mut rows)
        })
        .await
    }

    pub async fn get_export_job(&self, id: Uuid) -> Result<Option<ExportJobRecord>> {
        self.run(move |connection| get_document(connection, "export_jobs", id))
            .await
    }

    pub async fn put_export_job(&self, record: ExportJobRecord) -> Result<ExportJobRecord> {
        self.run(move |connection| {
            connection.execute(
                "INSERT INTO export_jobs(id, project_id, kind, status, updated_at, document_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(id) DO UPDATE SET status = excluded.status, updated_at = excluded.updated_at, \
                 document_json = excluded.document_json",
                params![
                    record.job.id.to_string(),
                    record.job.project_id.to_string(),
                    record.kind,
                    job_status_text(record.job.status),
                    record.job.updated_at.to_rfc3339(),
                    encode(&record)?
                ],
            )?;
            Ok(record)
        })
        .await
    }

    pub async fn delete_export_job(&self, id: Uuid) -> Result<bool> {
        self.delete_document("export_jobs", id).await
    }

    pub async fn get_recording_job(&self, id: Uuid) -> Result<Option<RecordingJob>> {
        self.run(move |connection| get_document(connection, "recording_jobs", id))
            .await
    }

    /// Returns a structurally proven terminal recording attempt only when it
    /// is the latest leaf and no other persisted recording is active.
    pub async fn get_retryable_recording_job(&self, id: Uuid) -> Result<Option<RecordingJob>> {
        self.run(move |connection| {
            let document = connection
                .query_row(
                    "SELECT parent.document_json
                       FROM recording_jobs AS parent
                      WHERE parent.id = ?1
                        AND parent.status IN ('failed', 'cancelled')
                        AND NOT EXISTS (
                            SELECT 1 FROM recording_jobs AS child WHERE child.retry_of = parent.id
                        )
                        AND NOT EXISTS (
                            SELECT 1 FROM recording_jobs AS active
                             WHERE active.status NOT IN ('completed', 'failed', 'cancelled')
                        )",
                    params![id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            let Some(document) = document else {
                return Ok(None);
            };
            let job = decode::<RecordingJob>(&document)?;
            Ok(job.retryable_suffix().is_ok().then_some(job))
        })
        .await
    }

    pub async fn list_recording_jobs(&self) -> Result<Vec<RecordingJob>> {
        self.list_documents("recording_jobs", "updated_at DESC")
            .await
    }

    pub async fn put_recording_job(&self, job: RecordingJob) -> Result<RecordingJob> {
        self.run(move |connection| {
            let retry_of = job.retry_of;
            let result = connection.execute(
                "INSERT INTO recording_jobs(id, retry_of, status, updated_at, document_json) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(id) DO UPDATE SET status = excluded.status, updated_at = excluded.updated_at, \
                 document_json = excluded.document_json \
                 WHERE recording_jobs.retry_of IS excluded.retry_of",
                params![
                    job.id.to_string(),
                    job.retry_of.map(|id| id.to_string()),
                    job_status_text(job.status),
                    job.updated_at.to_rfc3339(),
                    encode(&job)?
                ],
            );
            let affected = match result {
                Ok(affected) => affected,
                Err(error) => {
                    let constraint_violation = matches!(
                        &error,
                        rusqlite::Error::SqliteFailure(failure, _)
                            if failure.code == rusqlite::ErrorCode::ConstraintViolation
                    );
                    if constraint_violation
                        && let Some(parent_id) = retry_of
                    {
                        let claimed = connection.query_row(
                            "SELECT EXISTS(
                                SELECT 1 FROM recording_jobs
                                 WHERE retry_of = ?1 AND id <> ?2
                             )",
                            params![parent_id.to_string(), job.id.to_string()],
                            |row| row.get::<_, bool>(0),
                        )?;
                        if claimed {
                            return Err(StorageError::RecordingRetryAlreadyClaimed(parent_id));
                        }
                    }
                    return Err(error.into());
                }
            };
            if affected == 0 {
                return Err(StorageError::RecordingRetryLineageImmutable(job.id));
            }
            Ok(job)
        })
        .await
    }

    pub async fn put_pending_export_chain(
        &self,
        chain: PendingExportChain,
    ) -> Result<PendingExportChain> {
        self.run(move |connection| {
            connection.execute(
                "INSERT INTO pending_project_exports(recording_job_id, project_id, status, updated_at, document_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(recording_job_id) DO UPDATE SET status = excluded.status, \
                 updated_at = excluded.updated_at, document_json = excluded.document_json",
                params![
                    chain.recording_job_id.to_string(),
                    chain.project_id.to_string(),
                    chain.status.as_str(),
                    chain.updated_at.to_rfc3339(),
                    encode(&chain)?
                ],
            )?;
            Ok(chain)
        })
        .await
    }

    pub async fn get_pending_export_chain(
        &self,
        recording_job_id: Uuid,
    ) -> Result<Option<PendingExportChain>> {
        self.run(move |connection| {
            let document = connection
                .query_row(
                    "SELECT document_json FROM pending_project_exports WHERE recording_job_id = ?1",
                    [recording_job_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            document.map(|json| decode(&json)).transpose()
        })
        .await
    }

    pub async fn list_pending_export_chains(
        &self,
        project_id: Option<Uuid>,
    ) -> Result<Vec<PendingExportChain>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM pending_project_exports \
                 WHERE (?1 IS NULL OR project_id = ?1) ORDER BY updated_at DESC",
            )?;
            let mut rows = statement.query([project_id.map(|id| id.to_string())])?;
            collect_documents(&mut rows)
        })
        .await
    }

    pub async fn list_active_pending_export_chains(&self) -> Result<Vec<PendingExportChain>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM pending_project_exports \
                 WHERE status = 'waiting_for_recording' ORDER BY updated_at ASC",
            )?;
            let mut rows = statement.query([])?;
            collect_documents(&mut rows)
        })
        .await
    }

    pub async fn delete_pending_export_chain(&self, recording_job_id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute(
                "DELETE FROM pending_project_exports WHERE recording_job_id = ?1",
                [recording_job_id.to_string()],
            )? > 0)
        })
        .await
    }
}
