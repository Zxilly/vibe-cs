use std::collections::HashSet;

use chrono::Utc;
use rusqlite::{OptionalExtension as _, Transaction, params};
use uuid::Uuid;
use vibe_cs_domain::{DomainError, Project, ProjectChangeGroup, ProjectPatch};

use crate::repository::{Storage, decode, encode, sql_u64};
use crate::{Result, StorageError};

impl Storage {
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

fn invalid_stored(field: &str) -> StorageError {
    StorageError::Domain(DomainError::InvalidInput(format!(
        "stored {field} is invalid"
    )))
}
