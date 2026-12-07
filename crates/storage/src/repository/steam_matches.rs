use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use vibe_cs_domain::{MatchHistoryQuery, Page, SteamMatchRecord};

use super::{Storage, collect_documents, decode, encode, row_u64, sql_u64};
use crate::Result;

impl Storage {
    pub async fn list_steam_matches(
        &self,
        query: MatchHistoryQuery,
    ) -> Result<Page<SteamMatchRecord>> {
        self.run(move |connection| {
            let page = query.page.unwrap_or(1).max(1);
            let page_size = query.page_size.unwrap_or(50).clamp(1, 200);
            let steam_id = query.steam_id.filter(|value| !value.trim().is_empty());
            let search = query.search.and_then(|value| {
                let value = value.trim();
                (!value.is_empty()).then(|| {
                    let escaped = value
                        .to_lowercase()
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_");
                    format!("%{escaped}%")
                })
            });
            let total = connection.query_row(
                "SELECT COUNT(*) FROM steam_matches \
                 WHERE (?1 IS NULL OR steam_id = ?1) \
                 AND (?2 IS NULL OR lower(document_json) LIKE ?2 ESCAPE '\\')",
                params![steam_id, search],
                |row| row_u64(row, 0),
            )?;
            let mut statement = connection.prepare(
                "SELECT document_json FROM steam_matches \
                 WHERE (?1 IS NULL OR steam_id = ?1) \
                 AND (?2 IS NULL OR lower(document_json) LIKE ?2 ESCAPE '\\') \
                 ORDER BY length(match_id) DESC, match_id DESC LIMIT ?3 OFFSET ?4",
            )?;
            let mut rows = statement.query(params![
                steam_id,
                search,
                page_size,
                sql_u64(u64::from(page - 1) * u64::from(page_size))?
            ])?;
            Ok(Page {
                items: collect_documents(&mut rows)?,
                total,
                page,
                page_size,
            })
        })
        .await
    }

    pub async fn get_steam_match(&self, id: impl Into<String>) -> Result<Option<SteamMatchRecord>> {
        let id = id.into();
        self.run(move |connection| {
            let json = connection
                .query_row(
                    "SELECT document_json FROM steam_matches WHERE id = ?1",
                    [id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            json.map(|json| decode(&json)).transpose()
        })
        .await
    }

    pub async fn put_steam_match(&self, record: SteamMatchRecord) -> Result<SteamMatchRecord> {
        let mut records = self.put_steam_matches(vec![record]).await?;
        Ok(records.remove(0))
    }

    pub async fn put_steam_matches(
        &self,
        records: Vec<SteamMatchRecord>,
    ) -> Result<Vec<SteamMatchRecord>> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            for record in &records {
                put_steam_match_row(&transaction, record)?;
            }
            transaction.commit()?;
            Ok(records)
        })
        .await
    }

    /// Atomically merges Steam synchronization fields while preserving the
    /// current download/link workflow and any already-known trusted date.
    pub async fn merge_synced_steam_matches(
        &self,
        records: Vec<SteamMatchRecord>,
    ) -> Result<(Vec<SteamMatchRecord>, u64)> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut merged = Vec::with_capacity(records.len());
            let mut created = 0_u64;
            for incoming in records {
                let record = if let Some(mut current) =
                    get_steam_match_document(&transaction, &incoming.id)?
                {
                    if current.steam_id != incoming.steam_id
                        || current.match_id != incoming.match_id
                    {
                        return Err(vibe_cs_domain::DomainError::Conflict(
                            "Steam match identity changed during synchronization".to_owned(),
                        )
                        .into());
                    }
                    current.outcome_id = incoming.outcome_id;
                    current.token = incoming.token;
                    if incoming.map_name.is_some() {
                        current.map_name = incoming.map_name;
                    }
                    if incoming.score.is_some() {
                        current.score = incoming.score;
                    }
                    if incoming.result != vibe_cs_domain::MatchHistoryResult::Unknown {
                        current.result = incoming.result;
                    }
                    current.synced_at = incoming.synced_at;
                    current.updated_at = incoming.updated_at;
                    current.played_at =
                        merge_trusted_steam_match_date(current.played_at, incoming.played_at)?;
                    current
                } else {
                    created = created.saturating_add(1);
                    incoming
                };
                put_steam_match_row(&transaction, &record)?;
                merged.push(record);
            }
            transaction.commit()?;
            Ok((merged, created))
        })
        .await
    }
}

pub(super) fn get_steam_match_document(
    connection: &Connection,
    id: &str,
) -> Result<Option<SteamMatchRecord>> {
    let json = connection
        .query_row(
            "SELECT document_json FROM steam_matches WHERE id = ?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    json.map(|json| decode(&json)).transpose()
}

pub(super) fn put_steam_match_row(
    connection: &Connection,
    record: &SteamMatchRecord,
) -> Result<()> {
    connection.execute(
        "INSERT INTO steam_matches(id, steam_id, match_id, synced_at, updated_at, document_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(id) DO UPDATE SET steam_id = excluded.steam_id, \
         match_id = excluded.match_id, synced_at = excluded.synced_at, \
         updated_at = excluded.updated_at, document_json = excluded.document_json",
        params![
            record.id,
            record.steam_id,
            record.match_id,
            record.synced_at.to_rfc3339(),
            record.updated_at.to_rfc3339(),
            encode(record)?
        ],
    )?;
    Ok(())
}

fn merge_trusted_steam_match_date(
    current: Option<DateTime<Utc>>,
    incoming: Option<DateTime<Utc>>,
) -> Result<Option<DateTime<Utc>>> {
    match (current, incoming) {
        (Some(current), Some(incoming)) if current != incoming => {
            Err(vibe_cs_domain::DomainError::Conflict(
                "Steam match already has a different trusted match date".to_owned(),
            )
            .into())
        }
        (Some(current), _) => Ok(Some(current)),
        (None, incoming) => Ok(incoming),
    }
}
