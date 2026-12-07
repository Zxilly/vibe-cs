use std::collections::HashSet;

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension as _, Transaction, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, Project, ProjectChangeAuthor, ProjectChangeGroup, ProjectEditLease, ProjectPatch,
};

use super::ProjectLeaseAcquire;
use crate::repository::{Storage, decode, encode, sql_u64};
use crate::{Result, StorageError};

const PROJECT_EDIT_LEASE_TIMEOUT_SECONDS: i64 = 30;

impl Storage {
    pub async fn acquire_project_edit_lease(
        &self,
        mut lease: ProjectEditLease,
    ) -> Result<ProjectLeaseAcquire> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let revision = transaction
                .query_row(
                    "SELECT revision FROM projects WHERE id = ?1",
                    [lease.project_id.to_string()],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?
                .ok_or_else(|| StorageError::Domain(DomainError::NotFound("project".to_owned())))?;
            if revision != sql_u64(lease.base_revision)? {
                return Err(StorageError::Domain(DomainError::Conflict(format!(
                    "project is at revision {revision}, lease expects {}",
                    lease.base_revision
                ))));
            }
            let now = Utc::now();
            lease.acquired_at = now;
            lease.heartbeat_at = now;
            let live_lease = read_live_project_edit_lease(&transaction, lease.project_id, now)?;
            let inserted = transaction.execute(
                "INSERT INTO project_edit_leases(\
                    project_id, id, session_id, turn_id, base_revision, acquired_at, heartbeat_at\
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(project_id) DO NOTHING",
                params![
                    lease.project_id.to_string(),
                    lease.id.to_string(),
                    lease.session_id.to_string(),
                    lease.turn_id.to_string(),
                    sql_u64(lease.base_revision)?,
                    lease.acquired_at.to_rfc3339(),
                    lease.heartbeat_at.to_rfc3339(),
                ],
            )?;
            let outcome = if inserted == 1 {
                ProjectLeaseAcquire::Acquired(lease)
            } else {
                ProjectLeaseAcquire::Held(live_lease.ok_or_else(|| {
                    StorageError::Domain(DomainError::Conflict(
                        "project edit lease disappeared during acquisition".to_owned(),
                    ))
                })?)
            };
            transaction.commit()?;
            Ok(outcome)
        })
        .await
    }

    pub async fn get_project_edit_lease(
        &self,
        project_id: Uuid,
    ) -> Result<Option<ProjectEditLease>> {
        self.run(move |connection| read_live_project_edit_lease(connection, project_id, Utc::now()))
            .await
    }

    pub async fn heartbeat_project_edit_lease(
        &self,
        project_id: Uuid,
        lease_id: Uuid,
    ) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute(
                "UPDATE project_edit_leases SET heartbeat_at = ?3 WHERE project_id = ?1 AND id = ?2",
                params![
                    project_id.to_string(),
                    lease_id.to_string(),
                    Utc::now().to_rfc3339(),
                ],
            )? == 1)
        })
        .await
    }

    pub async fn release_project_edit_lease(
        &self,
        project_id: Uuid,
        lease_id: Uuid,
    ) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute(
                "DELETE FROM project_edit_leases WHERE project_id = ?1 AND id = ?2",
                params![project_id.to_string(), lease_id.to_string()],
            )? == 1)
        })
        .await
    }

    pub async fn bind_project_recording_run(
        &self,
        recording_job_id: Uuid,
        project_id: Uuid,
    ) -> Result<()> {
        self.run(move |connection| {
            connection.execute(
                "INSERT INTO project_recording_runs(recording_job_id, project_id, created_at) \
                 VALUES (?1, ?2, ?3)",
                params![
                    recording_job_id.to_string(),
                    project_id.to_string(),
                    Utc::now().to_rfc3339(),
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn get_project_recording_run(&self, recording_job_id: Uuid) -> Result<Option<Uuid>> {
        self.run(move |connection| {
            connection
                .query_row(
                    "SELECT project_id FROM project_recording_runs WHERE recording_job_id = ?1",
                    [recording_job_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|id| Uuid::parse_str(&id).map_err(|_| invalid_stored("recording Project id")))
                .transpose()
        })
        .await
    }

    /// Clips already attached by this recording run or a later run. Committed
    /// change groups remain receipts after subsequent edits or undo; a job read
    /// must never reapply them. Keep this per clip so partial outputs can arrive
    /// incrementally and failed jobs retain their successful prefix.
    pub async fn reconciled_recording_clip_ids(
        &self,
        project_id: Uuid,
        recording_job_id: Uuid,
    ) -> Result<HashSet<Uuid>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT DISTINCT json_extract(operation.value, '$.clip_id')
                 FROM project_change_groups AS change_group
                 JOIN project_recording_runs AS run
                   ON run.recording_job_id = json_extract(change_group.document_json, '$.author.operation_id')
                  AND run.project_id = change_group.project_id
                 JOIN project_recording_runs AS target ON target.recording_job_id = ?2
                 JOIN json_each(change_group.document_json, '$.operations') AS operation
                 WHERE change_group.project_id = ?1
                   AND json_extract(change_group.document_json, '$.author.kind') = 'system'
                   AND (run.created_at, run.rowid) >= (target.created_at, target.rowid)
                   AND json_extract(operation.value, '$.op') = 'replace_clip'
                   AND json_extract(operation.value, '$.clip.material.kind') = 'take'",
            )?;
            let rows = statement.query_map(
                params![project_id.to_string(), recording_job_id.to_string()],
                |row| row.get::<_, String>(0),
            )?;
            rows.map(|row| {
                Uuid::parse_str(&row?).map_err(|_| invalid_stored("recording Timeline Clip id"))
            })
            .collect()
        })
        .await
    }
}

pub(super) fn allocate_inserted_project_ids(patch: &mut ProjectPatch) {
    for operation in &mut patch.operations {
        match operation {
            vibe_cs_domain::ProjectEditOperation::InsertTrack { track, .. } => {
                track.id = Uuid::new_v4();
                for clip in &mut track.clips {
                    clip.id = Uuid::new_v4();
                }
            }
            vibe_cs_domain::ProjectEditOperation::InsertClip { clip, .. } => {
                clip.id = Uuid::new_v4();
            }
            _ => {}
        }
    }
}

pub(super) fn authorize_project_patch(
    transaction: &Transaction<'_>,
    patch: &ProjectPatch,
    now: DateTime<Utc>,
) -> Result<()> {
    let lease = read_live_project_edit_lease(transaction, patch.project_id, now)?;
    match (&patch.author, lease) {
        (ProjectChangeAuthor::Human | ProjectChangeAuthor::System { .. }, None) => Ok(()),
        (ProjectChangeAuthor::Human, Some(_)) => Err(StorageError::Domain(DomainError::Conflict(
            "Project is read-only while an Agent Operation holds the edit lease".to_owned(),
        ))),
        (ProjectChangeAuthor::Agent { .. }, None) => Err(StorageError::Domain(
            DomainError::Conflict("Agent Project Patch has no edit lease".to_owned()),
        )),
        (
            ProjectChangeAuthor::Agent {
                session_id,
                turn_id,
            },
            Some(lease),
        ) if *session_id == lease.session_id && *turn_id == lease.turn_id => Ok(()),
        (ProjectChangeAuthor::Agent { .. }, Some(_)) => Err(StorageError::Domain(
            DomainError::Conflict("Agent Project Patch does not own the edit lease".to_owned()),
        )),
        (ProjectChangeAuthor::System { .. }, Some(_)) => Err(StorageError::Domain(
            DomainError::Conflict("Project has an active Agent edit lease".to_owned()),
        )),
    }
}

pub(super) fn read_project(
    connection: &rusqlite::Connection,
    project_id: Uuid,
) -> Result<Option<Project>> {
    let document = connection
        .query_row(
            "SELECT document_json FROM projects WHERE id = ?1",
            [project_id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    document.map(|json| decode::<Project>(&json)).transpose()
}

pub(super) fn insert_change_group(
    transaction: &Transaction<'_>,
    group: &ProjectChangeGroup,
) -> Result<()> {
    transaction.execute(
        "INSERT INTO project_change_groups(\
            id, project_id, from_revision, to_revision, status, reverts_change_group_id, \
            created_at, completed_at, document_json\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            group.id.to_string(),
            group.project_id.to_string(),
            sql_u64(group.from_revision)?,
            sql_u64(group.to_revision)?,
            match group.status {
                vibe_cs_domain::ProjectChangeGroupStatus::Completed => "completed",
                vibe_cs_domain::ProjectChangeGroupStatus::Interrupted => "interrupted",
            },
            group.reverts_change_group_id.map(|id| id.to_string()),
            group.created_at.to_rfc3339(),
            group.completed_at.to_rfc3339(),
            encode(group)?,
        ],
    )?;
    Ok(())
}

pub(super) fn read_change_group(
    connection: &rusqlite::Connection,
    project_id: Uuid,
    change_group_id: Uuid,
) -> Result<Option<ProjectChangeGroup>> {
    let document = connection
        .query_row(
            "SELECT document_json FROM project_change_groups WHERE project_id = ?1 AND id = ?2",
            params![project_id.to_string(), change_group_id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    document
        .map(|json| decode::<ProjectChangeGroup>(&json))
        .transpose()
}

fn read_project_edit_lease(
    connection: &rusqlite::Connection,
    project_id: Uuid,
) -> Result<Option<ProjectEditLease>> {
    connection
        .query_row(
            "SELECT id, session_id, turn_id, base_revision, acquired_at, heartbeat_at \
             FROM project_edit_leases WHERE project_id = ?1",
            [project_id.to_string()],
            |row| {
                let id = row.get::<_, String>(0)?;
                let session_id = row.get::<_, String>(1)?;
                let turn_id = row.get::<_, String>(2)?;
                let base_revision = row.get::<_, i64>(3)?;
                let acquired_at = row.get::<_, String>(4)?;
                let heartbeat_at = row.get::<_, String>(5)?;
                Ok((
                    id,
                    session_id,
                    turn_id,
                    base_revision,
                    acquired_at,
                    heartbeat_at,
                ))
            },
        )
        .optional()?
        .map(
            |(id, session_id, turn_id, base_revision, acquired_at, heartbeat_at)| {
                Ok(ProjectEditLease {
                    id: Uuid::parse_str(&id).map_err(|_| invalid_stored("project lease id"))?,
                    project_id,
                    session_id: Uuid::parse_str(&session_id)
                        .map_err(|_| invalid_stored("project lease session id"))?,
                    turn_id: Uuid::parse_str(&turn_id)
                        .map_err(|_| invalid_stored("project lease turn id"))?,
                    base_revision: u64::try_from(base_revision)
                        .map_err(|_| invalid_stored("project lease base revision"))?,
                    acquired_at: DateTime::parse_from_rfc3339(&acquired_at)
                        .map_err(|_| invalid_stored("project lease acquired_at"))?
                        .with_timezone(&Utc),
                    heartbeat_at: DateTime::parse_from_rfc3339(&heartbeat_at)
                        .map_err(|_| invalid_stored("project lease heartbeat_at"))?
                        .with_timezone(&Utc),
                })
            },
        )
        .transpose()
}

pub(super) fn read_live_project_edit_lease(
    connection: &rusqlite::Connection,
    project_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<ProjectEditLease>> {
    let stale_before = now - chrono::Duration::seconds(PROJECT_EDIT_LEASE_TIMEOUT_SECONDS);
    connection.execute(
        "DELETE FROM project_edit_leases WHERE project_id = ?1 AND heartbeat_at < ?2",
        params![project_id.to_string(), stale_before.to_rfc3339()],
    )?;
    read_project_edit_lease(connection, project_id)
}

fn invalid_stored(field: &str) -> StorageError {
    StorageError::Domain(DomainError::InvalidInput(format!(
        "stored {field} is invalid"
    )))
}
