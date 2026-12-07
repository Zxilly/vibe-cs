mod leases;

#[cfg(test)]
mod tests;

use chrono::{DateTime, Utc};
use rusqlite::{TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, Project, ProjectChangeAuthor, ProjectChangeGroup, ProjectEditLease, ProjectPatch,
};

use self::leases::{
    allocate_inserted_project_ids, authorize_project_patch, insert_change_group, read_change_group,
    read_live_project_edit_lease, read_project,
};
use super::{Storage, decode, encode, sql_u64};
use crate::{Result, StorageError};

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
}
