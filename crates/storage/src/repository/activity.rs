mod sql;
mod types;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use rusqlite::{OptionalExtension as _, named_params, params_from_iter};

use self::sql::{
    ACTIVITY_FILTER_SQL, ACTIVITY_SUMMARY_SQL, ANALYSIS_RETRYABILITY_SQL, ActivityBranch,
    DOWNLOAD_RETRYABILITY_SQL, EXPORT_ACTIVITY_SQL, RECORDING_ACTIVITY_SQL,
    RECORDING_RETRYABILITY_SQL, activity_count_sql, activity_page_sql, analysis_retryability_sql,
    download_retryability_sql, recording_retryability_sql,
};
pub use self::types::{
    ActivityKind, ActivityPage, ActivityQuery, ActivitySource, ActivityState, ActivitySummary,
};
use self::types::{PersistedActivity, decode_persisted_activity};
use super::{Storage, row_u64, sql_u64};
use crate::{Result, StorageError};

const MAXIMUM_ACTIVITY_PAGE: u32 = 10_000;
const MAXIMUM_ACTIVITY_PAGE_SIZE: u32 = 100;
const MAXIMUM_ACTIVITY_SEARCH_CHARS: usize = 128;

impl Storage {
    /// Reads one exact activity from its authoritative persisted source.
    pub async fn get_activity(
        &self,
        kind: ActivityKind,
        id: uuid::Uuid,
    ) -> Result<Option<ActivitySource>> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let branch = ActivityBranch::for_kind(kind);
            let persisted = transaction
                .query_row(
                    &format!(
                        "SELECT source_kind, source_id, document_json \
                           FROM ({}) AS activity WHERE source_id = ?1",
                        branch.source_sql
                    ),
                    [id.to_string()],
                    |row| {
                        Ok(PersistedActivity {
                            source_kind: row.get(0)?,
                            source_id: row.get(1)?,
                            document: row.get(2)?,
                            retryable: false,
                            owner_steam_id: None,
                            project_id: None,
                            result_available: false,
                        })
                    },
                )
                .optional()?;
            let Some(mut persisted) = persisted else {
                transaction.commit()?;
                return Ok(None);
            };
            match kind {
                ActivityKind::Recording => {
                    let (retryable, project_id) = transaction.query_row(
                        &format!("{RECORDING_RETRYABILITY_SQL} WHERE job.id = ?1"),
                        [id.to_string()],
                        |row| Ok((row.get::<_, bool>(1)?, row.get::<_, Option<String>>(2)?)),
                    )?;
                    persisted.retryable = retryable;
                    persisted.project_id = project_id;
                }
                ActivityKind::Export => {}
                ActivityKind::Download => {
                    let (owner_steam_id, retryable) = transaction.query_row(
                        &format!("{DOWNLOAD_RETRYABILITY_SQL} WHERE job.id = ?1"),
                        [id.to_string()],
                        |row| Ok((row.get::<_, Option<String>>(1)?, row.get::<_, bool>(2)?)),
                    )?;
                    persisted.owner_steam_id = owner_steam_id;
                    persisted.retryable = retryable;
                }
                ActivityKind::Analysis => {
                    persisted.retryable = transaction.query_row(
                        &format!("{ANALYSIS_RETRYABILITY_SQL} WHERE run.id = ?1"),
                        [id.to_string()],
                        |row| row.get::<_, bool>(1),
                    )?;
                    persisted.result_available = transaction.query_row(
                        "SELECT EXISTS(\
                             SELECT 1 FROM analyses \
                             WHERE analyses.producer_run_id = ?1 \
                               AND analyses.demo_id = (\
                                   SELECT demo_id FROM analysis_runs WHERE id = ?1\
                               )\
                         )",
                        [id.to_string()],
                        |row| row.get::<_, bool>(0),
                    )?;
                }
            }
            transaction.commit()?;
            decode_persisted_activity(persisted).map(Some)
        })
        .await
    }

    /// Queries the current cross-workflow activity projection without loading complete job
    /// histories into application memory.
    ///
    /// Summary, filtered count and page rows are read in one `SQLite` transaction, so every
    /// number and item in the result describes one persisted snapshot. Every activity kind is
    /// filtered and windowed at its authoritative table before the cross-kind merge. Writes,
    /// deletes and foreign-key cascades are therefore visible immediately without rebuilding a
    /// derived history.
    pub async fn query_activities(&self, query: ActivityQuery) -> Result<ActivityPage> {
        if !(1..=MAXIMUM_ACTIVITY_PAGE).contains(&query.page) {
            return Err(vibe_cs_domain::DomainError::InvalidInput(format!(
                "activity page must be between 1 and {MAXIMUM_ACTIVITY_PAGE}"
            ))
            .into());
        }
        if !(1..=MAXIMUM_ACTIVITY_PAGE_SIZE).contains(&query.page_size) {
            return Err(vibe_cs_domain::DomainError::InvalidInput(format!(
                "activity page_size must be between 1 and {MAXIMUM_ACTIVITY_PAGE_SIZE}"
            ))
            .into());
        }
        if query
            .search
            .as_deref()
            .is_some_and(|search| search.chars().count() > MAXIMUM_ACTIVITY_SEARCH_CHARS)
        {
            return Err(vibe_cs_domain::DomainError::InvalidInput(format!(
                "activity search must contain at most {MAXIMUM_ACTIVITY_SEARCH_CHARS} characters"
            ))
            .into());
        }
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let project_id = query.project_id.map(|id| id.to_string());
            let summary_sql = format!(
                "SELECT COUNT(*),
                    COALESCE(SUM(status NOT IN ('completed', 'failed', 'cancelled')), 0),
                    COALESCE(SUM(status = 'failed'), 0),
                    COALESCE(SUM(status = 'completed'), 0),
                    COALESCE(SUM(status = 'cancelled'), 0)
                 FROM ({RECORDING_ACTIVITY_SQL} UNION ALL {EXPORT_ACTIVITY_SQL}) AS activity{ACTIVITY_FILTER_SQL}"
            );
            let read_summary = |row: &rusqlite::Row<'_>| {
                Ok(ActivitySummary {
                    total: row_u64(row, 0)?,
                    active: row_u64(row, 1)?,
                    failed: row_u64(row, 2)?,
                    completed: row_u64(row, 3)?,
                    cancelled: row_u64(row, 4)?,
                })
            };
            let summary = if project_id.is_some() {
                transaction.query_row(
                    &summary_sql,
                    named_params! {
                        ":state": Option::<&str>::None,
                        ":search": Option::<&str>::None,
                        ":project_id": project_id,
                    },
                    read_summary,
                )?
            } else {
                transaction.query_row(ACTIVITY_SUMMARY_SQL, [], read_summary)?
            };
            let state = query.state.map(ActivityState::as_str);
            let search = query
                .search
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let total = transaction.query_row(
                &activity_count_sql(query.kind),
                named_params! {
                    ":state": state,
                    ":search": search,
                    ":project_id": project_id,
                },
                |row| row_u64(row, 0),
            )?;
            let offset = u64::from(query.page.saturating_sub(1)) * u64::from(query.page_size);
            let mut statement = transaction.prepare(&activity_page_sql(query.kind))?;
            let limit = sql_u64(u64::from(query.page_size))?;
            let offset = sql_u64(offset)?;
            let mut rows = if query.kind.is_some() {
                statement.query(named_params! {
                    ":state": state,
                    ":search": search,
                    ":project_id": project_id,
                    ":limit": limit,
                    ":offset": offset,
                })?
            } else {
                let window = offset.checked_add(limit).ok_or_else(|| {
                    StorageError::ActivityProjection(
                        "activity page window exceeds SQLite integer range".to_owned(),
                    )
                })?;
                statement.query(named_params! {
                    ":state": state,
                    ":search": search,
                    ":project_id": project_id,
                    ":window": window,
                    ":limit": limit,
                    ":offset": offset,
                })?
            };
            let mut persisted = Vec::new();
            while let Some(row) = rows.next()? {
                persisted.push(PersistedActivity {
                    source_kind: row.get(0)?,
                    source_id: row.get(1)?,
                    document: row.get(2)?,
                    retryable: false,
                    owner_steam_id: None,
                    project_id: None,
                    result_available: false,
                });
            }
            drop(rows);
            drop(statement);

            let recording_ids = persisted
                .iter()
                .filter(|activity| activity.source_kind == "recording")
                .map(|activity| activity.source_id.clone())
                .collect::<Vec<_>>();
            if !recording_ids.is_empty() {
                let mut statement =
                    transaction.prepare(&recording_retryability_sql(recording_ids.len()))?;
                let retryability = statement
                    .query_map(params_from_iter(&recording_ids), |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            (row.get::<_, bool>(1)?, row.get::<_, Option<String>>(2)?),
                        ))
                    })?
                    .collect::<rusqlite::Result<HashMap<_, _>>>()?;
                for activity in &mut persisted {
                    if activity.source_kind == "recording"
                        && let Some((retryable, project_id)) =
                            retryability.get(&activity.source_id)
                    {
                        activity.retryable = *retryable;
                        activity.project_id.clone_from(project_id);
                    }
                }
            }

            let download_ids = persisted
                .iter()
                .filter(|activity| activity.source_kind == "download")
                .map(|activity| activity.source_id.clone())
                .collect::<Vec<_>>();
            if !download_ids.is_empty() {
                let mut statement =
                    transaction.prepare(&download_retryability_sql(download_ids.len()))?;
                let retryability = statement
                    .query_map(params_from_iter(&download_ids), |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            (row.get::<_, Option<String>>(1)?, row.get::<_, bool>(2)?),
                        ))
                    })?
                    .collect::<rusqlite::Result<HashMap<_, _>>>()?;
                for activity in &mut persisted {
                    if activity.source_kind == "download"
                        && let Some((owner_steam_id, retryable)) =
                            retryability.get(&activity.source_id)
                    {
                        activity.owner_steam_id.clone_from(owner_steam_id);
                        activity.retryable = *retryable;
                    }
                }
            }
            let analysis_ids = persisted
                .iter()
                .filter(|activity| activity.source_kind == "analysis")
                .map(|activity| activity.source_id.clone())
                .collect::<Vec<_>>();
            if !analysis_ids.is_empty() {
                let mut statement =
                    transaction.prepare(&analysis_retryability_sql(analysis_ids.len()))?;
                let retryability = statement
                    .query_map(params_from_iter(&analysis_ids), |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
                    })?
                    .collect::<rusqlite::Result<HashMap<_, _>>>()?;
                for activity in &mut persisted {
                    if activity.source_kind == "analysis"
                        && let Some(retryable) = retryability.get(&activity.source_id)
                    {
                        activity.retryable = *retryable;
                    }
                }
                let parameters = (1..=analysis_ids.len())
                    .map(|index| format!("?{index}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut statement = transaction.prepare(&format!(
                    "SELECT run.id, EXISTS(\
                         SELECT 1 FROM analyses \
                         WHERE analyses.producer_run_id = run.id \
                           AND analyses.demo_id = run.demo_id\
                     ) \
                     FROM analysis_runs AS run WHERE run.id IN ({parameters})"
                ))?;
                let availability = statement
                    .query_map(params_from_iter(&analysis_ids), |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
                    })?
                    .collect::<rusqlite::Result<HashMap<_, _>>>()?;
                for activity in &mut persisted {
                    if activity.source_kind == "analysis"
                        && let Some(result_available) = availability.get(&activity.source_id)
                    {
                        activity.result_available = *result_available;
                    }
                }
            }
            transaction.commit()?;

            let items = persisted
                .into_iter()
                .map(decode_persisted_activity)
                .collect::<Result<Vec<_>>>()?;
            Ok(ActivityPage {
                items,
                total,
                page: query.page,
                page_size: query.page_size,
                summary,
            })
        })
        .await
    }

    /// Marks one terminal activity as dismissed so it is hidden from the activity
    /// feed and badge summary without deleting its authoritative job row.
    ///
    /// Returns `Ok(false)` when no matching activity exists and returns
    /// `DomainError::Conflict` when the activity is still active.
    pub async fn dismiss_activity(&self, kind: &str, id: uuid::Uuid) -> Result<bool> {
        let query = match kind {
            "recording" => "SELECT status FROM recording_jobs WHERE id = ?1",
            "export" => "SELECT status FROM export_jobs WHERE id = ?1",
            "download" => "SELECT status FROM match_download_jobs WHERE id = ?1",
            "analysis" => "SELECT status FROM analysis_runs WHERE id = ?1",
            _ => {
                return Err(vibe_cs_domain::DomainError::InvalidInput(format!(
                    "unknown activity kind {kind:?}"
                ))
                .into());
            }
        };
        let kind = kind.to_owned();
        let id_str = id.to_string();
        let dismissed_at = chrono::Utc::now().to_rfc3339();
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let status: Option<String> = transaction
                .query_row(query, [&id_str], |row| row.get(0))
                .optional()?;
            let Some(status) = status else {
                transaction.commit()?;
                return Ok(false);
            };
            let is_terminal = if kind == "analysis" {
                matches!(
                    status.as_str(),
                    "completed" | "failed" | "interrupted" | "cancelled"
                )
            } else {
                matches!(status.as_str(), "completed" | "failed" | "cancelled")
            };
            if !is_terminal {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "active activities cannot be dismissed".to_owned(),
                )
                .into());
            }
            transaction.execute(
                "INSERT OR IGNORE INTO dismissed_activities(kind, id, dismissed_at) \
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![kind, id_str, dismissed_at],
            )?;
            transaction.commit()?;
            Ok(true)
        })
        .await
    }

    /// Dismisses all non-dismissed terminal activities, optionally narrowed to
    /// `failed`, `completed`, or `cancelled`. Active rows and authoritative job
    /// records are never modified or deleted.
    pub async fn clear_terminal_activities(&self, state_filter: Option<&str>) -> Result<u64> {
        let (job_condition, analysis_condition) = match state_filter {
            None => (
                "status IN ('completed', 'failed', 'cancelled')",
                "status IN ('completed', 'failed', 'interrupted', 'cancelled')",
            ),
            Some("failed") => ("status = 'failed'", "status IN ('failed', 'interrupted')"),
            Some("completed") => ("status = 'completed'", "status = 'completed'"),
            Some("cancelled") => ("status = 'cancelled'", "status = 'cancelled'"),
            Some(other) => {
                return Err(vibe_cs_domain::DomainError::InvalidInput(format!(
                    "clearable activity state must be failed, completed, or cancelled, got {other:?}"
                ))
                .into());
            }
        };
        let dismissed_at = chrono::Utc::now().to_rfc3339();
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let mut cleared = 0_u64;
            for (kind, table, condition) in [
                ("recording", "recording_jobs", job_condition),
                ("export", "export_jobs", job_condition),
                ("download", "match_download_jobs", job_condition),
                ("analysis", "analysis_runs", analysis_condition),
            ] {
                let sql = format!(
                    "INSERT OR IGNORE INTO dismissed_activities(kind, id, dismissed_at) \
                     SELECT '{kind}', id, ?1 FROM {table} \
                     WHERE {condition} \
                       AND NOT EXISTS ( \
                           SELECT 1 FROM dismissed_activities AS dismissed \
                           WHERE dismissed.kind = '{kind}' AND dismissed.id = {table}.id \
                       )"
                );
                let inserted = transaction.execute(&sql, [&dismissed_at])?;
                cleared = cleared.saturating_add(u64::try_from(inserted).unwrap_or(u64::MAX));
            }
            transaction.commit()?;
            Ok(cleared)
        })
        .await
    }
}
