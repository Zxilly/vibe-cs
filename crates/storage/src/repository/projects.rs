use std::collections::HashSet;

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension as _, Transaction, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, Project, ProjectChangeAuthor, ProjectChangeGroup, ProjectEditLease, ProjectPatch,
};

use super::{Storage, decode, encode, sql_u64};
use crate::{Result, StorageError};

const PROJECT_EDIT_LEASE_TIMEOUT_SECONDS: i64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectLeaseAcquire {
    Acquired(ProjectEditLease),
    Held(ProjectEditLease),
}

impl Storage {
    pub async fn create_project(&self, project: Project) -> Result<Project> {
        project.validate()?;
        if project.revision != 1 {
            return Err(StorageError::Domain(DomainError::InvalidInput(
                "new project revision must be 1".to_owned(),
            )));
        }
        self.run(move |connection| {
            if read_project(connection, project.id)?.is_some() {
                return Err(StorageError::ProjectAlreadyExists(project.id));
            }
            connection.execute(
                "INSERT INTO projects(id, name, revision, created_at, updated_at, document_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    project.id.to_string(),
                    project.name,
                    sql_u64(project.revision)?,
                    project.created_at.to_rfc3339(),
                    project.updated_at.to_rfc3339(),
                    encode(&project)?,
                ],
            )?;
            Ok(project)
        })
        .await
    }

    pub async fn get_project(&self, project_id: Uuid) -> Result<Option<Project>> {
        self.run(move |connection| read_project(connection, project_id))
            .await
    }

    pub async fn list_projects(&self) -> Result<Vec<Project>> {
        self.run(|connection| {
            let mut statement = connection
                .prepare("SELECT document_json FROM projects ORDER BY updated_at DESC, id")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            let mut projects = Vec::new();
            for row in rows {
                projects.push(decode::<Project>(&row?)?);
            }
            Ok(projects)
        })
        .await
    }

    pub async fn delete_project(&self, project_id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let id = project_id.to_string();
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [&id],
                |row| row.get(0),
            )?;
            if !exists {
                return Ok(false);
            }
            if read_live_project_edit_lease(&transaction, project_id, Utc::now())?.is_some() {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "Project cannot be deleted while an Agent Operation holds the edit lease"
                        .to_owned(),
                )));
            }
            let has_active_export: bool = transaction.query_row(
                "SELECT EXISTS(\
                    SELECT 1 FROM export_jobs \
                    WHERE project_id = ?1 \
                      AND status NOT IN ('completed', 'failed', 'cancelled')\
                 )",
                [&id],
                |row| row.get(0),
            )?;
            if has_active_export {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "Project cannot be deleted while an export job is active".to_owned(),
                )));
            }
            let has_active_recording: bool = transaction.query_row(
                "SELECT EXISTS(\
                    SELECT 1 \
                    FROM project_recording_runs AS run \
                    JOIN recording_jobs AS job ON job.id = run.recording_job_id \
                    WHERE run.project_id = ?1 \
                      AND job.status NOT IN ('completed', 'failed', 'cancelled')\
                 )",
                [&id],
                |row| row.get(0),
            )?;
            if has_active_recording {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "Project cannot be deleted while a recording job is active".to_owned(),
                )));
            }
            // Clear self-referential revert pointers before cascading delete so
            // `reverts_change_group_id ... ON DELETE RESTRICT` never blocks deletion.
            transaction.execute(
                "UPDATE project_change_groups SET reverts_change_group_id = NULL \
                 WHERE project_id = ?1 AND reverts_change_group_id IS NOT NULL",
                [&id],
            )?;
            let affected = transaction.execute("DELETE FROM projects WHERE id = ?1", [&id])?;
            transaction.commit()?;
            Ok(affected == 1)
        })
        .await
    }

    pub async fn apply_project_patch(
        &self,
        mut patch: ProjectPatch,
        change_group_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(Project, ProjectChangeGroup)> {
        allocate_inserted_project_ids(&mut patch);
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            authorize_project_patch(&transaction, &patch, Utc::now())?;
            let mut project = read_project(&transaction, patch.project_id)?
                .ok_or_else(|| StorageError::Domain(DomainError::NotFound("project".to_owned())))?;
            let group = project.apply_patch(patch, change_group_id, now)?;
            let affected = transaction.execute(
                "UPDATE projects SET name = ?2, revision = ?3, updated_at = ?4, document_json = ?5 \
                 WHERE id = ?1 AND revision = ?6",
                params![
                    project.id.to_string(),
                    project.name,
                    sql_u64(project.revision)?,
                    project.updated_at.to_rfc3339(),
                    encode(&project)?,
                    sql_u64(group.from_revision)?,
                ],
            )?;
            if affected != 1 {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "project revision changed while applying patch".to_owned(),
                )));
            }
            insert_change_group(&transaction, &group)?;
            transaction.commit()?;
            Ok((project, group))
        })
        .await
    }

    pub async fn create_nested_project(
        &self,
        child: Project,
        parent_patch: ProjectPatch,
        change_group_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(Project, Project, ProjectChangeGroup)> {
        child.validate()?;
        if child.revision != 1 || child.id == parent_patch.project_id {
            return Err(StorageError::Domain(DomainError::InvalidInput(
                "nested project must be a distinct revision 1 Project".to_owned(),
            )));
        }
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            authorize_project_patch(&transaction, &parent_patch, Utc::now())?;
            if read_project(&transaction, child.id)?.is_some() {
                return Err(StorageError::ProjectAlreadyExists(child.id));
            }
            let mut parent = read_project(&transaction, parent_patch.project_id)?
                .ok_or_else(|| StorageError::Domain(DomainError::NotFound("project".to_owned())))?;
            let group = parent.apply_patch(parent_patch, change_group_id, now)?;
            transaction.execute(
                "INSERT INTO projects(id, name, revision, created_at, updated_at, document_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    child.id.to_string(),
                    child.name,
                    sql_u64(child.revision)?,
                    child.created_at.to_rfc3339(),
                    child.updated_at.to_rfc3339(),
                    encode(&child)?,
                ],
            )?;
            let affected = transaction.execute(
                "UPDATE projects SET name = ?2, revision = ?3, updated_at = ?4, document_json = ?5 \
                 WHERE id = ?1 AND revision = ?6",
                params![
                    parent.id.to_string(),
                    parent.name,
                    sql_u64(parent.revision)?,
                    parent.updated_at.to_rfc3339(),
                    encode(&parent)?,
                    sql_u64(group.from_revision)?,
                ],
            )?;
            if affected != 1 {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "project revision changed while nesting clips".to_owned(),
                )));
            }
            insert_change_group(&transaction, &group)?;
            transaction.commit()?;
            Ok((parent, child, group))
        })
        .await
    }

    pub async fn list_project_change_groups(
        &self,
        project_id: Uuid,
        limit: u32,
    ) -> Result<Vec<ProjectChangeGroup>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM project_change_groups \
                 WHERE project_id = ?1 ORDER BY to_revision DESC LIMIT ?2",
            )?;
            let rows = statement.query_map(
                params![project_id.to_string(), i64::from(limit.min(1_000))],
                |row| row.get::<_, String>(0),
            )?;
            let mut groups = Vec::new();
            for row in rows {
                groups.push(decode::<ProjectChangeGroup>(&row?)?);
            }
            Ok(groups)
        })
        .await
    }

    pub async fn revert_project_change_group(
        &self,
        project_id: Uuid,
        change_group_id: Uuid,
        expected_revision: u64,
        author: ProjectChangeAuthor,
        inverse_group_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(Project, ProjectChangeGroup)> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if read_live_project_edit_lease(&transaction, project_id, Utc::now())?.is_some() {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "Project is read-only while an Agent Operation holds the edit lease".to_owned(),
                )));
            }
            let target =
                read_change_group(&transaction, project_id, change_group_id)?.ok_or_else(|| {
                    StorageError::Domain(DomainError::NotFound("project change group".to_owned()))
                })?;
            let mut project = read_project(&transaction, project_id)?
                .ok_or_else(|| StorageError::Domain(DomainError::NotFound("project".to_owned())))?;
            if project.revision != expected_revision {
                return Err(StorageError::Domain(DomainError::Conflict(format!(
                    "project is at revision {}, revert expects {expected_revision}",
                    project.revision
                ))));
            }
            let group = project.revert_change_group(&target, author, inverse_group_id, now)?;
            let affected = transaction.execute(
                "UPDATE projects SET name = ?2, revision = ?3, updated_at = ?4, document_json = ?5 \
                 WHERE id = ?1 AND revision = ?6",
                params![
                    project.id.to_string(),
                    project.name,
                    sql_u64(project.revision)?,
                    project.updated_at.to_rfc3339(),
                    encode(&project)?,
                    sql_u64(group.from_revision)?,
                ],
            )?;
            if affected != 1 {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "project revision changed while reverting change group".to_owned(),
                )));
            }
            insert_change_group(&transaction, &group)?;
            transaction.commit()?;
            Ok((project, group))
        })
        .await
    }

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

fn allocate_inserted_project_ids(patch: &mut ProjectPatch) {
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

fn authorize_project_patch(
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

fn read_project(connection: &rusqlite::Connection, project_id: Uuid) -> Result<Option<Project>> {
    let document = connection
        .query_row(
            "SELECT document_json FROM projects WHERE id = ?1",
            [project_id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    document.map(|json| decode::<Project>(&json)).transpose()
}

fn insert_change_group(transaction: &Transaction<'_>, group: &ProjectChangeGroup) -> Result<()> {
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

fn read_change_group(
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

fn read_live_project_edit_lease(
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

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_cs_domain::{
        EditingDocument, ProjectChangeGroupStatus, ProjectEditOperation, ProjectPatchScope,
        TimelineClip, TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement,
        TimelineTrack, TrackKind, Transform,
    };

    fn project() -> Project {
        let project_id = Uuid::from_u128(100);
        let story_track_id = Uuid::from_u128(101);
        Project {
            id: project_id,
            name: "Unified project".to_owned(),
            revision: 1,
            document: EditingDocument {
                width: 1920,
                height: 1080,
                fps: 60,
                duration_seconds: 5.0,
                story_track_id,
                tracks: vec![TimelineTrack {
                    id: story_track_id,
                    name: "Story".to_owned(),
                    kind: TrackKind::Video,
                    order: 0,
                    muted: false,
                    solo: false,
                    volume: 1.0,
                    pan: 0.0,
                    keyframes: Vec::new(),
                    locked: false,
                    hidden: false,
                    clips: vec![TimelineClip {
                        id: Uuid::from_u128(102),
                        name: "Imported clip".to_owned(),
                        capture_intent: None,
                        material: TimelineClipMaterial::Asset {
                            asset_id: Uuid::from_u128(103),
                            media_duration_seconds: 10.0,
                        },
                        placement: TimelinePlacement {
                            start: 0.0,
                            duration: 5.0,
                            source_in: 0.0,
                            source_out: 5.0,
                            speed: 1.0,
                            reverse: false,
                            frame_hold_source_time: None,
                            volume: 1.0,
                            pan: 0.0,
                            enabled: true,
                        },
                        transform: Transform::default(),
                        effects: Vec::new(),
                        transitions: TimelineClipTransitions::default(),
                        text: None,
                        metadata: serde_json::json!({}),
                        group_id: None,
                        link_group_id: None,
                        keyframes: Vec::new(),
                        speed_segments: Vec::new(),
                    }],
                }],
                markers: Vec::new(),
                settings: vibe_cs_domain::EditingDocumentSettings::default(),
            },
            created_at: DateTime::UNIX_EPOCH,
            updated_at: DateTime::UNIX_EPOCH,
        }
    }

    #[tokio::test]
    async fn project_patch_and_revert_share_one_revisioned_head() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let created = storage.create_project(project()).await.expect("create");
        let group_id = Uuid::from_u128(110);
        let (updated, group) = storage
            .apply_project_patch(
                ProjectPatch {
                    project_id: created.id,
                    base_revision: 1,
                    scope: ProjectPatchScope::Project,
                    author: ProjectChangeAuthor::Human,
                    reverts_change_group_id: None,
                    summary: "Rename project".to_owned(),
                    operations: vec![ProjectEditOperation::RenameProject {
                        name: "Renamed".to_owned(),
                    }],
                },
                group_id,
                DateTime::UNIX_EPOCH + chrono::Duration::seconds(1),
            )
            .await
            .expect("patch");
        assert_eq!(updated.revision, 2);
        assert_eq!(updated.name, "Renamed");
        assert_eq!(group.status, ProjectChangeGroupStatus::Completed);

        let (reverted, inverse) = storage
            .revert_project_change_group(
                created.id,
                group_id,
                2,
                ProjectChangeAuthor::Human,
                Uuid::from_u128(111),
                DateTime::UNIX_EPOCH + chrono::Duration::seconds(2),
            )
            .await
            .expect("revert");
        assert_eq!(reverted.revision, 3);
        assert_eq!(reverted.name, "Unified project");
        assert_eq!(inverse.reverts_change_group_id, Some(group_id));
    }

    #[tokio::test]
    async fn selective_revert_preserves_later_markers_and_redoes_the_agent_edit() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let original = storage.create_project(project()).await.expect("create");
        let mut edited_clips = original.document.tracks[0].clips.clone();
        edited_clips[0].name = "Agent opening".to_owned();
        let (edited, agent_group) = apply_revert_test_edit(
            &storage,
            &original,
            ProjectEditOperation::ReplaceTrackClips {
                track_id: original.document.story_track_id,
                clips: edited_clips.clone(),
            },
        )
        .await;
        let markers = vec![vibe_cs_domain::EditorMarker {
            id: Uuid::new_v4(),
            time: 1.0,
            duration: 0.0,
            label: "Keep my marker".to_owned(),
            color: "#FFFFFF".to_owned(),
            kind: vibe_cs_domain::EditorMarkerKind::Comment,
            comment: String::new(),
        }];
        let (marked, _) = apply_revert_test_edit(
            &storage,
            &edited,
            ProjectEditOperation::ReplaceMarkers {
                markers: markers.clone(),
            },
        )
        .await;
        let (reverted, inverse) = storage
            .revert_project_change_group(
                original.id,
                agent_group.id,
                marked.revision,
                ProjectChangeAuthor::Human,
                Uuid::new_v4(),
                Utc::now(),
            )
            .await
            .expect("safe targeted undo");
        assert_eq!(
            reverted.document.tracks[0].clips,
            original.document.tracks[0].clips
        );
        assert_eq!(reverted.document.markers, markers);
        let (redone, _) = storage
            .revert_project_change_group(
                original.id,
                inverse.id,
                reverted.revision,
                ProjectChangeAuthor::Human,
                Uuid::new_v4(),
                Utc::now(),
            )
            .await
            .expect("redo");
        assert_eq!(redone.document.tracks[0].clips, edited_clips);
        assert_eq!(redone.document.markers, markers);
    }

    #[tokio::test]
    async fn selective_revert_rejects_overwriting_later_story_edits_without_a_write() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let original = storage.create_project(project()).await.expect("create");
        let mut edited_clips = original.document.tracks[0].clips.clone();
        edited_clips[0].name = "Agent opening".to_owned();
        let (edited, agent_group) = apply_revert_test_edit(
            &storage,
            &original,
            ProjectEditOperation::ReplaceTrackClips {
                track_id: original.document.story_track_id,
                clips: edited_clips,
            },
        )
        .await;
        let mut later_clip = edited.document.tracks[0].clips[0].clone();
        later_clip.placement.volume = 0.5;
        let (later, _) = apply_revert_test_edit(
            &storage,
            &edited,
            ProjectEditOperation::ReplaceClip {
                clip_id: later_clip.id,
                clip: Box::new(later_clip),
            },
        )
        .await;
        let result = storage
            .revert_project_change_group(
                original.id,
                agent_group.id,
                later.revision,
                ProjectChangeAuthor::Human,
                Uuid::new_v4(),
                Utc::now(),
            )
            .await;
        assert!(matches!(
            result,
            Err(StorageError::Domain(DomainError::Conflict(_)))
        ));
        assert_eq!(
            storage.get_project(original.id).await.expect("read"),
            Some(later)
        );
        assert_eq!(
            storage
                .list_project_change_groups(original.id, 100)
                .await
                .expect("history")
                .len(),
            2
        );
    }

    async fn apply_revert_test_edit(
        storage: &Storage,
        current: &Project,
        operation: ProjectEditOperation,
    ) -> (Project, ProjectChangeGroup) {
        storage
            .apply_project_patch(
                ProjectPatch {
                    project_id: current.id,
                    base_revision: current.revision,
                    scope: ProjectPatchScope::Project,
                    author: ProjectChangeAuthor::Human,
                    reverts_change_group_id: None,
                    summary: "Review edit".to_owned(),
                    operations: vec![operation],
                },
                Uuid::new_v4(),
                Utc::now(),
            )
            .await
            .expect("edit")
    }

    #[tokio::test]
    async fn one_project_edit_lease_excludes_another_agent_turn() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let created = storage.create_project(project()).await.expect("create");
        let first = ProjectEditLease {
            id: Uuid::from_u128(120),
            project_id: created.id,
            session_id: Uuid::from_u128(121),
            turn_id: Uuid::from_u128(122),
            base_revision: 1,
            acquired_at: DateTime::UNIX_EPOCH,
            heartbeat_at: DateTime::UNIX_EPOCH,
        };
        let acquired = match storage
            .acquire_project_edit_lease(first.clone())
            .await
            .expect("first lease")
        {
            ProjectLeaseAcquire::Acquired(lease) => lease,
            ProjectLeaseAcquire::Held(_) => panic!("first lease must be acquired"),
        };
        assert!(acquired.acquired_at > DateTime::UNIX_EPOCH);
        assert_eq!(acquired.acquired_at, acquired.heartbeat_at);
        let second = ProjectEditLease {
            id: Uuid::from_u128(123),
            turn_id: Uuid::from_u128(124),
            ..first.clone()
        };
        assert_eq!(
            storage
                .acquire_project_edit_lease(second)
                .await
                .expect("held lease"),
            ProjectLeaseAcquire::Held(acquired.clone())
        );
        assert!(
            storage
                .release_project_edit_lease(created.id, acquired.id)
                .await
                .expect("release")
        );
    }

    #[tokio::test]
    async fn stale_project_edit_lease_does_not_block_human_edits() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let created = storage.create_project(project()).await.expect("create");
        let lease = ProjectEditLease {
            id: Uuid::from_u128(130),
            project_id: created.id,
            session_id: Uuid::from_u128(131),
            turn_id: Uuid::from_u128(132),
            base_revision: created.revision,
            acquired_at: Utc::now(),
            heartbeat_at: Utc::now(),
        };
        storage
            .acquire_project_edit_lease(lease)
            .await
            .expect("acquire lease");
        storage
            .run(move |connection| {
                connection.execute(
                    "UPDATE project_edit_leases SET heartbeat_at = ?2 WHERE project_id = ?1",
                    params![
                        created.id.to_string(),
                        (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
                    ],
                )?;
                Ok(())
            })
            .await
            .expect("age lease");

        assert_eq!(
            storage
                .get_project_edit_lease(created.id)
                .await
                .expect("read lease"),
            None
        );
        let (updated, _) = storage
            .apply_project_patch(
                ProjectPatch {
                    project_id: created.id,
                    base_revision: created.revision,
                    scope: ProjectPatchScope::Project,
                    author: ProjectChangeAuthor::Human,
                    reverts_change_group_id: None,
                    summary: "Rename after stale lease".to_owned(),
                    operations: vec![ProjectEditOperation::RenameProject {
                        name: "Recovered".to_owned(),
                    }],
                },
                Uuid::from_u128(133),
                Utc::now(),
            )
            .await
            .expect("human edit");
        assert_eq!(updated.name, "Recovered");
    }

    #[tokio::test]
    async fn reopening_storage_clears_process_owned_project_edit_leases() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let database_path = directory.path().join("vibe-cs.sqlite3");
        let storage = Storage::open(&database_path).await.expect("storage");
        let created = storage.create_project(project()).await.expect("create");
        storage
            .acquire_project_edit_lease(ProjectEditLease {
                id: Uuid::from_u128(140),
                project_id: created.id,
                session_id: Uuid::from_u128(141),
                turn_id: Uuid::from_u128(142),
                base_revision: created.revision,
                acquired_at: Utc::now(),
                heartbeat_at: Utc::now(),
            })
            .await
            .expect("acquire lease");
        assert!(
            storage
                .get_project_edit_lease(created.id)
                .await
                .expect("read lease")
                .is_some()
        );
        drop(storage);

        let reopened = Storage::open(&database_path).await.expect("reopen storage");
        assert_eq!(
            reopened
                .get_project_edit_lease(created.id)
                .await
                .expect("read lease after restart"),
            None
        );
    }

    #[tokio::test]
    async fn delete_project_removes_project_and_owned_records_including_reverted_change_groups() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let created = storage.create_project(project()).await.expect("create");
        let group_id = Uuid::from_u128(150);
        let (updated, _) = storage
            .apply_project_patch(
                ProjectPatch {
                    project_id: created.id,
                    base_revision: 1,
                    scope: ProjectPatchScope::Project,
                    author: ProjectChangeAuthor::Human,
                    reverts_change_group_id: None,
                    summary: "Rename".to_owned(),
                    operations: vec![ProjectEditOperation::RenameProject {
                        name: "Renamed".to_owned(),
                    }],
                },
                group_id,
                Utc::now(),
            )
            .await
            .expect("patch");
        storage
            .revert_project_change_group(
                created.id,
                group_id,
                updated.revision,
                ProjectChangeAuthor::Human,
                Uuid::from_u128(151),
                Utc::now(),
            )
            .await
            .expect("revert");

        let now = Utc::now();
        let owned_asset_id = Uuid::from_u128(152);
        let shared_asset_id = Uuid::from_u128(153);
        for (id, project_id, name) in [
            (owned_asset_id, Some(created.id), "project-music.wav"),
            (shared_asset_id, None, "library-music.wav"),
        ] {
            storage
                .put_asset(vibe_cs_domain::MediaAsset {
                    id,
                    project_id,
                    path: format!("C:/media/{name}"),
                    name: name.to_owned(),
                    kind: "audio".to_owned(),
                    duration_seconds: Some(5.0),
                    width: None,
                    height: None,
                    file_size: 4,
                    has_audio: true,
                    proxy_path: None,
                    proxy_status: vibe_cs_domain::MediaProxyStatus::NotRequested,
                    waveform: None,
                    metadata_status: vibe_cs_domain::MediaMetadataStatus::Ready,
                    markers: Vec::new(),
                    created_at: now,
                })
                .await
                .expect("put asset");
        }

        let export_id = Uuid::from_u128(154);
        storage
            .put_export_job(crate::ExportJobRecord {
                kind: "project".to_owned(),
                job: vibe_cs_domain::ExportJob {
                    id: export_id,
                    project_id: created.id,
                    project_revision: 3,
                    range_start_seconds: 0.0,
                    range_end_seconds: 5.0,
                    status: vibe_cs_domain::JobStatus::Completed,
                    progress: 1.0,
                    output_path: "C:/exports/done.mp4".to_owned(),
                    error: None,
                    error_code: None,
                    created_at: now,
                    updated_at: now,
                },
            })
            .await
            .expect("put export");

        let recording_id = Uuid::from_u128(155);
        storage
            .put_recording_job(vibe_cs_domain::RecordingJob {
                id: recording_id,
                retry_of: None,
                status: vibe_cs_domain::JobStatus::Completed,
                items: Vec::new(),
                current_index: 0,
                progress: 1.0,
                message: String::new(),
                outputs: Vec::new(),
                error_code: None,
                created_at: now,
                updated_at: now,
            })
            .await
            .expect("put recording");
        storage
            .bind_project_recording_run(recording_id, created.id)
            .await
            .expect("bind recording");

        assert!(
            storage
                .delete_project(created.id)
                .await
                .expect("delete project")
        );
        assert_eq!(storage.get_project(created.id).await.expect("read"), None);
        assert_eq!(
            storage
                .list_project_change_groups(created.id, 100)
                .await
                .expect("change groups"),
            Vec::new()
        );
        assert_eq!(
            storage
                .get_asset(owned_asset_id)
                .await
                .expect("owned asset"),
            None
        );
        assert!(
            storage
                .get_asset(shared_asset_id)
                .await
                .expect("shared asset")
                .is_some()
        );
        assert_eq!(
            storage.get_export_job(export_id).await.expect("export"),
            None
        );
        assert_eq!(
            storage
                .get_project_recording_run(recording_id)
                .await
                .expect("recording binding"),
            None
        );
        assert!(
            storage
                .get_recording_job(recording_id)
                .await
                .expect("recording job stays")
                .is_some()
        );
    }

    #[tokio::test]
    async fn delete_project_returns_false_for_unknown_project() {
        let storage = Storage::open_in_memory().await.expect("storage");
        assert!(
            !storage
                .delete_project(Uuid::from_u128(999))
                .await
                .expect("delete missing")
        );
    }

    #[tokio::test]
    async fn delete_project_rejects_active_edit_lease_and_allows_stale_lease() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let created = storage.create_project(project()).await.expect("create");
        storage
            .acquire_project_edit_lease(ProjectEditLease {
                id: Uuid::from_u128(160),
                project_id: created.id,
                session_id: Uuid::from_u128(161),
                turn_id: Uuid::from_u128(162),
                base_revision: created.revision,
                acquired_at: Utc::now(),
                heartbeat_at: Utc::now(),
            })
            .await
            .expect("acquire lease");

        let blocked = storage.delete_project(created.id).await;
        assert!(matches!(
            blocked,
            Err(StorageError::Domain(DomainError::Conflict(_)))
        ));
        assert!(
            storage
                .get_project(created.id)
                .await
                .expect("read")
                .is_some()
        );

        storage
            .run(move |connection| {
                connection.execute(
                    "UPDATE project_edit_leases SET heartbeat_at = ?2 WHERE project_id = ?1",
                    params![
                        created.id.to_string(),
                        (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
                    ],
                )?;
                Ok(())
            })
            .await
            .expect("age lease");

        assert!(
            storage
                .delete_project(created.id)
                .await
                .expect("delete after stale lease")
        );
    }

    #[tokio::test]
    async fn delete_project_rejects_active_export_and_recording_jobs() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let created = storage.create_project(project()).await.expect("create");
        let now = Utc::now();

        let export_id = Uuid::from_u128(170);
        let export_job = |status| crate::ExportJobRecord {
            kind: "project".to_owned(),
            job: vibe_cs_domain::ExportJob {
                id: export_id,
                project_id: created.id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 5.0,
                status,
                progress: 0.25,
                output_path: "C:/exports/in-progress.mp4".to_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        };
        storage
            .put_export_job(export_job(vibe_cs_domain::JobStatus::Running))
            .await
            .expect("put running export");
        assert!(matches!(
            storage.delete_project(created.id).await,
            Err(StorageError::Domain(DomainError::Conflict(_)))
        ));
        storage
            .put_export_job(export_job(vibe_cs_domain::JobStatus::Cancelled))
            .await
            .expect("cancel export");

        let recording_id = Uuid::from_u128(171);
        let recording_job = |status| vibe_cs_domain::RecordingJob {
            id: recording_id,
            retry_of: None,
            status,
            items: Vec::new(),
            current_index: 0,
            progress: 0.0,
            message: String::new(),
            outputs: Vec::new(),
            error_code: None,
            created_at: now,
            updated_at: now,
        };
        storage
            .put_recording_job(recording_job(vibe_cs_domain::JobStatus::Queued))
            .await
            .expect("put queued recording");
        storage
            .bind_project_recording_run(recording_id, created.id)
            .await
            .expect("bind recording");
        assert!(matches!(
            storage.delete_project(created.id).await,
            Err(StorageError::Domain(DomainError::Conflict(_)))
        ));
        storage
            .put_recording_job(recording_job(vibe_cs_domain::JobStatus::Failed))
            .await
            .expect("fail recording");

        assert!(
            storage
                .delete_project(created.id)
                .await
                .expect("delete once jobs are terminal")
        );
    }
}
