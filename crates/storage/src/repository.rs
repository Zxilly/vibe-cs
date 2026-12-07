#![allow(
    clippy::missing_errors_doc,
    reason = "all repository methods consistently return the documented StorageError"
)]

mod activity;
mod agent_sessions;
mod analysis_runs;
mod config;
mod demos;
mod jobs;
mod lineups;
mod match_downloads;
mod media;
mod players;
mod projects;
mod review_metadata;
mod steam_matches;

pub use activity::{
    ActivityKind, ActivityPage, ActivityQuery, ActivitySource, ActivityState, ActivitySummary,
};
pub use analysis_runs::{AnalysisReplaySource, AnalysisRunClaim};
pub use demos::{
    ContentAddressedDemoPut, DemoCatalogIdentity, DemoContentIdentity, DemoContentRecovery,
};
pub use jobs::ExportJobRecord;
pub use lineups::{
    LineupDirectoryItem, LineupDirectoryPage, LineupDirectoryQuery, LineupMapItem, LineupMapPage,
    LineupProjectionCoverage,
};
pub use match_downloads::MatchDownloadClaim;
pub use media::{MediaAssetUpdate, MediaProxyCleanupPlan};
pub use players::{
    PlayerAggregateStats, PlayerComparisonProjection, PlayerDirectoryPage, PlayerDirectoryQuery,
    PlayerDirectorySort, PlayerHeatmapKind, PlayerHeatmapProjection, PlayerHeatmapQuery,
    PlayerMapPage, PlayerMapQuery, PlayerMatchPage, PlayerMatchQuery, PlayerProfile,
    PlayerProjectionCoverage, PlayerSortDirection, ProjectedPlayer, ProjectedPlayerHeatPoint,
    ProjectedPlayerMap, ProjectedPlayerMatch,
};
pub use projects::ProjectLeaseAcquire;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

use self::demos::{put_demo_row, read_demo_tag};
use crate::{Result, StorageError, schema};

#[derive(Debug, Clone)]
pub struct Storage {
    connection: Arc<Mutex<Connection>>,
}

impl Storage {
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        Self::open_with(move || Connection::open(path)).await
    }

    pub async fn open_in_memory() -> Result<Self> {
        Self::open_with(Connection::open_in_memory).await
    }

    async fn open_with<F>(open: F) -> Result<Self>
    where
        F: FnOnce() -> rusqlite::Result<Connection> + Send + 'static,
    {
        let connection = tokio::task::spawn_blocking(move || {
            let mut connection = open()?;
            schema::configure(&connection)?;
            schema::run(&mut connection)?;
            // Edit leases are process-owned. No Agent turn survives an app restart, so
            // retaining one would only leave the Project incorrectly read-only.
            agent_sessions::recover_interrupted_turns(&mut connection)?;
            Ok::<_, StorageError>(connection)
        })
        .await??;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    async fn run<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let connection = Arc::clone(&self.connection);
        tokio::task::spawn_blocking(move || {
            let mut connection = connection.lock().map_err(|_| StorageError::LockPoisoned)?;
            operation(&mut connection)
        })
        .await?
    }

    async fn list_documents<T>(&self, table: &'static str, order: &'static str) -> Result<Vec<T>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        self.run(move |connection| {
            let mut statement = connection.prepare(&format!(
                "SELECT document_json FROM {table} ORDER BY {order}"
            ))?;
            let mut rows = statement.query([])?;
            collect_documents(&mut rows)
        })
        .await
    }

    async fn delete_document(&self, table: &'static str, id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute(
                &format!("DELETE FROM {table} WHERE id = ?1"),
                [id.to_string()],
            )? > 0)
        })
        .await
    }

    pub async fn database_path(&self) -> Result<Option<PathBuf>> {
        self.run(|connection| {
            let path =
                connection.query_row("PRAGMA database_list", [], |row| row.get::<_, String>(2))?;
            Ok((!path.is_empty()).then(|| PathBuf::from(path)))
        })
        .await
    }
}

fn sql_u64(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| StorageError::IntegerOutOfRange(value))
}

fn row_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value = row.get::<_, i64>(index)?;
    u64::try_from(value).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "negative SQLite integer cannot represent an unsigned value",
            )),
        )
    })
}

fn get_document<T: DeserializeOwned>(
    connection: &Connection,
    table: &str,
    id: Uuid,
) -> Result<Option<T>> {
    let json = connection
        .query_row(
            &format!("SELECT document_json FROM {table} WHERE id = ?1"),
            [id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    json.map(|json| decode(&json)).transpose()
}

fn collect_documents<T: DeserializeOwned>(rows: &mut rusqlite::Rows<'_>) -> Result<Vec<T>> {
    let mut documents = Vec::new();
    while let Some(row) = rows.next()? {
        documents.push(decode(&row.get::<_, String>(0)?)?);
    }
    Ok(documents)
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn decode<T: DeserializeOwned>(value: &str) -> Result<T> {
    Ok(serde_json::from_str(value)?)
}

fn parse_repository_datetime(value: &str) -> rusqlite::Result<DateTime<Utc>> {
    value.parse().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn job_status_text(status: vibe_cs_domain::JobStatus) -> &'static str {
    use vibe_cs_domain::JobStatus;
    match status {
        JobStatus::Queued => "queued",
        JobStatus::Preparing => "preparing",
        JobStatus::Running => "running",
        JobStatus::Cancelling => "cancelling",
        JobStatus::Completed => "completed",
        JobStatus::Failed => "failed",
        JobStatus::Cancelled => "cancelled",
    }
}
