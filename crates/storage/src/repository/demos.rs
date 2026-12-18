mod content;
mod tags;

pub use self::content::{
    ContentAddressedDemoPut, DemoCatalogIdentity, DemoContentIdentity, DemoContentRecovery,
};
pub(super) use self::content::{demo_catalog_identity, merge_trusted_match_date};
pub(super) use self::tags::read_demo_tag;

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;
use vibe_cs_domain::{
    DEMO_MAX_PAGE, DEMO_MAX_PAGE_SIZE, DemoMetadata, DemoPatch, DemoQuery, DemoRecord, DemoSort,
    DemoStatus, MatchAnalysis, Page,
};

use self::tags::{match_source_text, read_demo_metadata};
use super::{Storage, decode, encode, get_document, row_u64, sql_u64};
use crate::{Result, StorageError};

impl Storage {
    pub async fn list_demos(&self, query: DemoQuery) -> Result<Page<DemoRecord>> {
        self.run(move |connection| {
            let page = query.page.unwrap_or(1);
            if !(1..=DEMO_MAX_PAGE).contains(&page) {
                return Err(vibe_cs_domain::DomainError::InvalidInput(format!(
                    "demo page must be between 1 and {DEMO_MAX_PAGE}"
                ))
                .into());
            }
            let page_size = query.page_size.unwrap_or(50);
            if !(1..=DEMO_MAX_PAGE_SIZE).contains(&page_size) {
                return Err(vibe_cs_domain::DomainError::InvalidInput(format!(
                    "demo page_size must be between 1 and {DEMO_MAX_PAGE_SIZE}"
                ))
                .into());
            }
            let search = query.search.filter(|value| !value.trim().is_empty());
            let source = query.source.filter(|value| !value.trim().is_empty());
            let match_source = query.match_source.map(match_source_text);
            let tag_id = query.tag_id.map(|id| id.to_string());
            let map_name = query.map_name.filter(|value| !value.trim().is_empty());
            let status = query.status.map(status_text);
            let order_sql = demo_order_sql(query.sort.unwrap_or_default());
            let values: [&dyn rusqlite::ToSql; 6] = [
                &search,
                &source,
                &map_name,
                &status,
                &match_source,
                &tag_id,
            ];
            let where_sql = " WHERE (?1 IS NULL OR display_name LIKE '%' || ?1 || '%' OR file_name LIKE '%' || ?1 || '%' \
                             OR EXISTS (SELECT 1 FROM json_each(demos.document_json, '$.player_names') AS player \
                                        WHERE CAST(player.value AS TEXT) LIKE '%' || ?1 || '%')) \
                             AND (?2 IS NULL OR source = ?2) \
                             AND (?3 IS NULL OR map_name = ?3) \
                             AND (?4 IS NULL OR status = ?4) \
                             AND (?5 IS NULL OR EXISTS (SELECT 1 FROM demo_metadata AS metadata \
                                                        WHERE metadata.demo_id = demos.id AND metadata.match_source = ?5)) \
                             AND (?6 IS NULL OR EXISTS (SELECT 1 FROM demo_tag_assignments AS assignment \
                                                        WHERE assignment.demo_id = demos.id AND assignment.tag_id = ?6))";
            let total = connection.query_row(
                &format!("SELECT COUNT(*) FROM demos{where_sql}"),
                values,
                |row| row_u64(row, 0),
            )?;

            let mut statement = connection.prepare(&format!(
                "SELECT document_json FROM demos{where_sql} \
                 ORDER BY {order_sql} LIMIT ?7 OFFSET ?8"
            ))?;
            let mut rows = statement.query(params![
                search,
                source,
                map_name,
                status,
                match_source,
                tag_id,
                page_size,
                sql_u64(u64::from(page - 1) * u64::from(page_size))?
            ])?;
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                items.push(decode(&row.get::<_, String>(0)?)?);
            }
            Ok(Page {
                items,
                total,
                page,
                page_size,
            })
        })
        .await
    }

    /// Every distinct map name in the catalogue, sorted — the library's map
    /// filter facet, independent of whatever page or filter is on screen.
    pub async fn list_demo_map_names(&self) -> Result<Vec<String>> {
        self.run(|connection| {
            let mut statement = connection.prepare(
                "SELECT DISTINCT map_name FROM demos WHERE map_name IS NOT NULL ORDER BY map_name",
            )?;
            let names = statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(names)
        })
        .await
    }

    pub async fn list_demo_metadata_export(
        &self,
        query: DemoQuery,
        maximum_rows: u32,
    ) -> Result<Vec<(DemoRecord, DemoMetadata)>> {
        if maximum_rows == 0 {
            return Err(StorageError::Domain(
                vibe_cs_domain::DomainError::InvalidInput(
                    "demo export maximum_rows must be positive".to_owned(),
                ),
            ));
        }
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let search = query.search.filter(|value| !value.trim().is_empty());
            let source = query.source.filter(|value| !value.trim().is_empty());
            let match_source = query.match_source.map(match_source_text);
            let tag_id = query.tag_id.map(|id| id.to_string());
            let map_name = query.map_name.filter(|value| !value.trim().is_empty());
            let status = query.status.map(status_text);
            let order_sql = demo_order_sql(query.sort.unwrap_or_default());
            let where_sql = " WHERE (?1 IS NULL OR display_name LIKE '%' || ?1 || '%' OR file_name LIKE '%' || ?1 || '%' \
                             OR EXISTS (SELECT 1 FROM json_each(demos.document_json, '$.player_names') AS player \
                                        WHERE CAST(player.value AS TEXT) LIKE '%' || ?1 || '%')) \
                             AND (?2 IS NULL OR source = ?2) \
                             AND (?3 IS NULL OR map_name = ?3) \
                             AND (?4 IS NULL OR status = ?4) \
                             AND (?5 IS NULL OR EXISTS (SELECT 1 FROM demo_metadata AS metadata \
                                                        WHERE metadata.demo_id = demos.id AND metadata.match_source = ?5)) \
                             AND (?6 IS NULL OR EXISTS (SELECT 1 FROM demo_tag_assignments AS assignment \
                                                        WHERE assignment.demo_id = demos.id AND assignment.tag_id = ?6))";
            let limit = i64::from(maximum_rows) + 1;
            let mut statement = transaction.prepare(&format!(
                "SELECT document_json FROM demos{where_sql} ORDER BY {order_sql} LIMIT ?7"
            ))?;
            let documents = statement
                .query_map(
                    params![search, source, map_name, status, match_source, tag_id, limit],
                    |row| row.get::<_, String>(0),
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(statement);
            if documents.len() > usize::try_from(maximum_rows).unwrap_or(usize::MAX) {
                return Err(StorageError::Domain(
                    vibe_cs_domain::DomainError::InvalidInput(format!(
                        "demo export exceeds the {maximum_rows} row limit"
                    )),
                ));
            }
            let mut output = Vec::with_capacity(documents.len());
            for document in documents {
                let demo = decode::<DemoRecord>(&document)?;
                let metadata = read_demo_metadata(&transaction, demo.id)?.ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::Internal(
                        "demo disappeared during export snapshot".to_owned(),
                    ))
                })?;
                output.push((demo, metadata));
            }
            transaction.commit()?;
            Ok(output)
        })
        .await
    }

    pub async fn get_demo(&self, id: Uuid) -> Result<Option<DemoRecord>> {
        self.run(move |connection| get_document(connection, "demos", id))
            .await
    }

    pub async fn get_demo_by_path(&self, path: impl Into<String>) -> Result<Option<DemoRecord>> {
        let path = path.into();
        self.run(move |connection| {
            let json = connection
                .query_row(
                    "SELECT document_json FROM demos WHERE path = ?1",
                    [path],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            json.map(|json| decode(&json)).transpose()
        })
        .await
    }

    pub async fn get_demo_by_hash(&self, hash: impl Into<String>) -> Result<Option<DemoRecord>> {
        let hash = hash.into();
        self.run(move |connection| {
            let json = connection
                .query_row(
                    "SELECT document_json FROM demos WHERE content_sha256 = ?1 LIMIT 1",
                    [hash],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            json.map(|json| decode(&json)).transpose()
        })
        .await
    }

    pub async fn put_demo(&self, demo: DemoRecord) -> Result<DemoRecord> {
        let mut demos = self.put_demos(vec![demo]).await?;
        Ok(demos.remove(0))
    }

    pub async fn put_demos(&self, demos: Vec<DemoRecord>) -> Result<Vec<DemoRecord>> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            for demo in &demos {
                put_demo_row(&transaction, demo)?;
            }
            transaction.commit()?;
            Ok(demos)
        })
        .await
    }

    /// Inserts a batch transactionally while rejecting records whose content
    /// hash is already present, including duplicates earlier in the same batch.
    pub async fn put_unique_demos(
        &self,
        demos: Vec<DemoRecord>,
    ) -> Result<(Vec<DemoRecord>, Vec<DemoRecord>)> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let mut inserted = Vec::new();
            let mut duplicates = Vec::new();
            for demo in demos {
                let duplicate = if let Some(hash) = demo.content_sha256.as_deref() {
                    transaction
                        .query_row(
                            "SELECT 1 FROM demos WHERE content_sha256 = ?1 LIMIT 1",
                            [hash],
                            |_| Ok(()),
                        )
                        .optional()?
                        .is_some()
                } else {
                    false
                };
                if duplicate {
                    duplicates.push(demo);
                } else {
                    put_demo_row(&transaction, &demo)?;
                    inserted.push(demo);
                }
            }
            transaction.commit()?;
            Ok((inserted, duplicates))
        })
        .await
    }

    pub async fn patch_demo(&self, id: Uuid, patch: DemoPatch) -> Result<Option<DemoRecord>> {
        self.run(move |connection| {
            let Some(mut demo) = get_document::<DemoRecord>(connection, "demos", id)? else {
                return Ok(None);
            };
            if let Some(display_name) = patch.display_name {
                demo.display_name = display_name;
            }
            if let Some(remark) = patch.remark {
                demo.remark = remark;
            }
            demo.updated_at = Utc::now();
            put_demo_row(connection, &demo)?;
            Ok(Some(demo))
        })
        .await
    }

    pub async fn set_demo_status(
        &self,
        id: Uuid,
        status: DemoStatus,
    ) -> Result<Option<DemoRecord>> {
        self.run(move |connection| {
            let Some(mut demo) = get_document::<DemoRecord>(connection, "demos", id)? else {
                return Ok(None);
            };
            demo.status = status;
            demo.updated_at = Utc::now();
            put_demo_row(connection, &demo)?;
            Ok(Some(demo))
        })
        .await
    }

    pub async fn delete_demo(&self, id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute("DELETE FROM demos WHERE id = ?1", [id.to_string()])? > 0)
        })
        .await
    }

    pub async fn delete_analysis(&self, demo_id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute(
                "DELETE FROM analyses WHERE demo_id = ?1",
                [demo_id.to_string()],
            )? > 0)
        })
        .await
    }

    /// Read the compact index from the same committed analysis as the match.
    pub async fn get_timeline_events(
        &self,
        demo_id: Uuid,
    ) -> Result<Option<vibe_cs_domain::DemoTimelineEvents>> {
        self.run(move |connection| {
            let row = connection
                .query_row(
                    "SELECT json_extract(document_json, '$.tick_rate'),
                            json_extract(document_json, '$.timeline_events')
                     FROM analyses WHERE demo_id = ?1",
                    [demo_id.to_string()],
                    |row| Ok((row.get::<_, f64>(0)?, row.get::<_, Option<String>>(1)?)),
                )
                .optional()?;
            row.map(|(tick_rate, json)| {
                let players = match json {
                    Some(json) => decode(&json)?,
                    None => std::collections::BTreeMap::new(),
                };
                Ok(vibe_cs_domain::DemoTimelineEvents { tick_rate, players })
            })
            .transpose()
        })
        .await
    }

    pub async fn get_analysis(&self, demo_id: Uuid) -> Result<Option<MatchAnalysis>> {
        self.run(move |connection| {
            let json = connection
                .query_row(
                    "SELECT document_json FROM analyses WHERE demo_id = ?1",
                    [demo_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            json.map(|json| decode(&json)).transpose()
        })
        .await
    }
}

pub(super) fn put_demo_row(connection: &Connection, demo: &DemoRecord) -> Result<()> {
    connection.execute(
        "INSERT INTO demos(id, path, file_name, display_name, source, status, map_name, match_date, created_at, updated_at, content_sha256, document_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
         ON CONFLICT(id) DO UPDATE SET path = excluded.path, file_name = excluded.file_name, \
         display_name = excluded.display_name, source = excluded.source, status = excluded.status, \
         map_name = excluded.map_name, match_date = excluded.match_date, created_at = excluded.created_at, \
         updated_at = excluded.updated_at, \
         content_sha256 = excluded.content_sha256, document_json = excluded.document_json",
        params![
            demo.id.to_string(),
            demo.path,
            demo.file_name,
            demo.display_name,
            demo.source,
            status_text(demo.status),
            demo.map_name,
            demo.match_date.map(|date| date.to_rfc3339()),
            demo.created_at.to_rfc3339(),
            demo.updated_at.to_rfc3339(),
            demo.content_sha256,
            encode(demo)?
        ],
    )?;
    Ok(())
}

fn status_text(status: DemoStatus) -> &'static str {
    match status {
        DemoStatus::Discovered => "discovered",
        DemoStatus::Indexing => "indexing",
        DemoStatus::Ready => "ready",
        DemoStatus::Analyzing => "analyzing",
        DemoStatus::Failed => "failed",
        DemoStatus::Missing => "missing",
    }
}

const fn demo_order_sql(sort: DemoSort) -> &'static str {
    match sort {
        DemoSort::UpdatedDesc => "updated_at DESC, id ASC",
        DemoSort::UpdatedAsc => "updated_at ASC, id ASC",
        DemoSort::FileAsc => "file_name COLLATE NOCASE ASC, id ASC",
        DemoSort::FileDesc => "file_name COLLATE NOCASE DESC, id ASC",
        DemoSort::StatusAsc => "status COLLATE NOCASE ASC, id ASC",
        DemoSort::StatusDesc => "status COLLATE NOCASE DESC, id ASC",
        DemoSort::MapAsc => {
            "CASE WHEN map_name IS NULL OR trim(map_name) = '' THEN 1 ELSE 0 END ASC, map_name COLLATE NOCASE ASC, id ASC"
        }
        DemoSort::MapDesc => {
            "CASE WHEN map_name IS NULL OR trim(map_name) = '' THEN 1 ELSE 0 END ASC, map_name COLLATE NOCASE DESC, id ASC"
        }
        DemoSort::ScoreAsc => {
            "CASE WHEN status != 'ready' OR json_extract(document_json, '$.team_a_score') IS NULL OR json_extract(document_json, '$.team_b_score') IS NULL OR trim(coalesce(json_extract(document_json, '$.team_a_name'), '')) = '' OR trim(coalesce(json_extract(document_json, '$.team_b_name'), '')) = '' THEN 1 ELSE 0 END ASC, (json_extract(document_json, '$.team_a_score') + json_extract(document_json, '$.team_b_score')) ASC, id ASC"
        }
        DemoSort::ScoreDesc => {
            "CASE WHEN status != 'ready' OR json_extract(document_json, '$.team_a_score') IS NULL OR json_extract(document_json, '$.team_b_score') IS NULL OR trim(coalesce(json_extract(document_json, '$.team_a_name'), '')) = '' OR trim(coalesce(json_extract(document_json, '$.team_b_name'), '')) = '' THEN 1 ELSE 0 END ASC, (json_extract(document_json, '$.team_a_score') + json_extract(document_json, '$.team_b_score')) DESC, id ASC"
        }
        DemoSort::DurationAsc => {
            "CASE WHEN coalesce(json_extract(document_json, '$.duration_seconds'), 0) <= 0 THEN 1 ELSE 0 END ASC, json_extract(document_json, '$.duration_seconds') ASC, id ASC"
        }
        DemoSort::DurationDesc => {
            "CASE WHEN coalesce(json_extract(document_json, '$.duration_seconds'), 0) <= 0 THEN 1 ELSE 0 END ASC, json_extract(document_json, '$.duration_seconds') DESC, id ASC"
        }
        DemoSort::RoundsAsc => {
            "CASE WHEN coalesce(json_extract(document_json, '$.total_rounds'), 0) <= 0 THEN 1 ELSE 0 END ASC, json_extract(document_json, '$.total_rounds') ASC, id ASC"
        }
        DemoSort::RoundsDesc => {
            "CASE WHEN coalesce(json_extract(document_json, '$.total_rounds'), 0) <= 0 THEN 1 ELSE 0 END ASC, json_extract(document_json, '$.total_rounds') DESC, id ASC"
        }
    }
}

#[cfg(test)]
mod timeline_events_tests {
    use chrono::Utc;
    use uuid::Uuid;
    use vibe_cs_domain::{
        AnalysisRun, AnalysisRunStage, AnalysisRunStatus, DemoRecord, DemoStatus,
    };

    use crate::Storage;

    #[tokio::test]
    async fn get_timeline_events_handles_sql_null_safely() {
        let storage = Storage::open_in_memory().await.expect("in-memory storage");
        let demo_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let now = Utc::now();
        let demo = DemoRecord {
            id: demo_id,
            path: "C:/demos/null-events.dem".to_owned(),
            file_name: "null-events.dem".to_owned(),
            display_name: "Null Events".to_owned(),
            source: "manual".to_owned(),
            status: DemoStatus::Ready,
            map_name: Some("de_inferno".to_owned()),
            match_date: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            duration_seconds: Some(30.0),
            total_rounds: Some(1),
            file_size: 128,
            content_sha256: Some("a".repeat(64)),
            player_names: Vec::new(),
            remark: String::new(),
            created_at: now,
            updated_at: now,
        };
        storage.put_demo(demo).await.expect("store demo");
        let run = AnalysisRun {
            id: run_id,
            demo_id,
            input_sha256: Some("a".repeat(64)),
            input_size: Some(128),
            status: AnalysisRunStatus::Completed,
            stage: AnalysisRunStage::Completed,
            error: None,
            error_code: None,
            created_at: now,
            updated_at: now,
        };
        // Insert a completed analysis_run and an analyses row whose JSON omits `$.timeline_events`
        // (causing SQLite json_extract(..., '$.timeline_events') to return SQL NULL).
        storage
            .run(move |connection| {
                connection.execute(
                    "INSERT INTO analysis_runs(id, demo_id, input_sha256, input_size, status, stage, error, created_at, updated_at, document_json) \
                     VALUES (?1, ?2, ?3, ?4, 'completed', 'completed', NULL, ?5, ?5, ?6)",
                    rusqlite::params![
                        run_id.to_string(),
                        demo_id.to_string(),
                        "a".repeat(64),
                        128_i64,
                        now.to_rfc3339(),
                        serde_json::to_string(&run).expect("run json")
                    ],
                )?;
                connection.execute(
                    "INSERT INTO analyses(demo_id, producer_run_id, producer_status, document_json, updated_at) \
                     VALUES (?1, ?2, 'completed', ?3, ?4)",
                    rusqlite::params![
                        demo_id.to_string(),
                        run_id.to_string(),
                        r#"{"tick_rate":64.0}"#,
                        now.to_rfc3339()
                    ],
                )?;
                Ok(())
            })
            .await
            .expect("seed null timeline_events analysis");

        let events = storage
            .get_timeline_events(demo_id)
            .await
            .expect("NULL timeline_events must not fail")
            .expect("analysis row exists");
        assert!((events.tick_rate - 64.0).abs() < f64::EPSILON);
        assert_eq!(events.players.len(), 0);

        // Explicit JSON null also produces an empty player event map without error.
        storage
            .run(move |connection| {
                connection.execute(
                    "UPDATE analyses SET document_json = ?2 WHERE demo_id = ?1",
                    rusqlite::params![
                        demo_id.to_string(),
                        r#"{"tick_rate":128.0,"timeline_events":null}"#
                    ],
                )?;
                Ok(())
            })
            .await
            .expect("update to explicit json null");
        let events = storage
            .get_timeline_events(demo_id)
            .await
            .expect("explicit JSON null timeline_events must not fail")
            .expect("analysis row exists");
        assert!((events.tick_rate - 128.0).abs() < f64::EPSILON);
        assert_eq!(events.players.len(), 0);
    }
}
