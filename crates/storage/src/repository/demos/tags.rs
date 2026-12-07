use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    DemoMatchSource, DemoMetadata, DemoMetadataBatchUpdate, DemoMetadataUpdate, DemoRecord,
    DemoTag, DemoTagCreate,
};

use super::put_demo_row;
use crate::repository::{Storage, get_document, parse_repository_datetime};
use crate::{Result, StorageError};

impl Storage {
    pub async fn create_demo_tag(&self, input: DemoTagCreate) -> Result<DemoTag> {
        let input = input.normalize()?;
        self.run(move |connection| {
            let now = Utc::now();
            let tag = DemoTag {
                id: Uuid::new_v4(),
                name: input.name,
                color: input.color,
                created_at: now,
                updated_at: now,
            };
            connection.execute(
                "INSERT INTO review_tags(id, name, name_key, color, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    tag.id.to_string(),
                    tag.name,
                    tag.name.to_lowercase(),
                    tag.color,
                    tag.created_at.to_rfc3339(),
                    tag.updated_at.to_rfc3339(),
                ],
            )?;
            Ok(tag)
        })
        .await
    }

    pub async fn list_demo_tags(&self) -> Result<Vec<DemoTag>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT id, name, color, created_at, updated_at FROM review_tags \
                 ORDER BY name_key ASC, name ASC, id ASC",
            )?;
            let rows = statement.query_map([], read_demo_tag)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(Into::into)
        })
        .await
    }

    pub async fn update_demo_tag(&self, id: Uuid, input: DemoTagCreate) -> Result<Option<DemoTag>> {
        let input = input.normalize()?;
        self.run(move |connection| {
            let Some(created_at) = connection
                .query_row(
                    "SELECT created_at FROM review_tags WHERE id = ?1",
                    [id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            else {
                return Ok(None);
            };
            let updated_at = Utc::now();
            connection.execute(
                "UPDATE review_tags SET name = ?2, name_key = ?3, color = ?4, updated_at = ?5 WHERE id = ?1",
                params![
                    id.to_string(),
                    input.name,
                    input.name.to_lowercase(),
                    input.color,
                    updated_at.to_rfc3339(),
                ],
            )?;
            Ok(Some(DemoTag {
                id,
                name: input.name,
                color: input.color,
                created_at: parse_repository_datetime(&created_at)?,
                updated_at,
            }))
        })
        .await
    }

    pub async fn delete_demo_tag(&self, id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute("DELETE FROM review_tags WHERE id = ?1", [id.to_string()])? > 0)
        })
        .await
    }

    pub async fn get_demo_metadata(&self, id: Uuid) -> Result<Option<DemoMetadata>> {
        self.run(move |connection| read_demo_metadata(connection, id))
            .await
    }

    pub async fn update_demo_metadata(
        &self,
        id: Uuid,
        update: DemoMetadataUpdate,
    ) -> Result<Option<DemoMetadata>> {
        update.validate()?;
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut demo) = get_document::<DemoRecord>(&transaction, "demos", id)? else {
                return Ok(None);
            };
            let tag_count = if update.tag_ids.is_empty() {
                0
            } else {
                let placeholders = std::iter::repeat_n("?", update.tag_ids.len())
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!("SELECT COUNT(*) FROM review_tags WHERE id IN ({placeholders})");
                let ids = update.tag_ids.iter().map(Uuid::to_string).collect::<Vec<_>>();
                transaction.query_row(
                    &sql,
                    rusqlite::params_from_iter(ids.iter()),
                    |row| row.get::<_, i64>(0),
                )?
            };
            let requested_tag_count = i64::try_from(update.tag_ids.len()).map_err(|_| {
                StorageError::Domain(vibe_cs_domain::DomainError::InvalidInput(
                    "demo tag assignment count is out of range".to_owned(),
                ))
            })?;
            if tag_count != requested_tag_count {
                return Err(StorageError::Domain(vibe_cs_domain::DomainError::InvalidInput(
                    "one or more assigned demo tags do not exist".to_owned(),
                )));
            }
            let now = Utc::now();
            demo.remark = update.comment;
            demo.updated_at = now;
            put_demo_row(&transaction, &demo)?;
            transaction.execute(
                "INSERT INTO demo_metadata(demo_id, match_source, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(demo_id) DO UPDATE SET match_source = excluded.match_source, updated_at = excluded.updated_at",
                params![id.to_string(), update.match_source.map(match_source_text), now.to_rfc3339()],
            )?;
            transaction.execute(
                "DELETE FROM demo_tag_assignments WHERE demo_id = ?1",
                [id.to_string()],
            )?;
            for (position, tag_id) in update.tag_ids.iter().enumerate() {
                let position = i64::try_from(position).map_err(|_| {
                    StorageError::Domain(vibe_cs_domain::DomainError::InvalidInput(
                        "demo tag position is out of range".to_owned(),
                    ))
                })?;
                transaction.execute(
                    "INSERT INTO demo_tag_assignments(demo_id, tag_id, position) VALUES (?1, ?2, ?3)",
                    params![id.to_string(), tag_id.to_string(), position],
                )?;
            }
            let metadata = read_demo_metadata(&transaction, id)?.ok_or_else(|| {
                StorageError::Domain(vibe_cs_domain::DomainError::Internal(
                    "demo disappeared during its metadata transaction".to_owned(),
                ))
            })?;
            transaction.commit()?;
            Ok(Some(metadata))
        })
        .await
    }

    pub async fn update_demo_metadata_batch(
        &self,
        update: DemoMetadataBatchUpdate,
    ) -> Result<Vec<DemoMetadata>> {
        update.validate()?;
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let requested_tags = update
                .add_tag_ids
                .iter()
                .chain(update.remove_tag_ids.iter())
                .copied()
                .collect::<std::collections::BTreeSet<_>>();
            for tag_id in &requested_tags {
                let exists = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM review_tags WHERE id = ?1)",
                    [tag_id.to_string()],
                    |row| row.get::<_, bool>(0),
                )?;
                if !exists {
                    return Err(StorageError::Domain(vibe_cs_domain::DomainError::InvalidInput(
                        "one or more batch demo tags do not exist".to_owned(),
                    )));
                }
            }

            let now = Utc::now();
            let removed = update.remove_tag_ids.iter().copied().collect::<std::collections::BTreeSet<_>>();
            let mut output = Vec::with_capacity(update.demo_ids.len());
            for demo_id in &update.demo_ids {
                let Some(mut demo) = get_document::<DemoRecord>(&transaction, "demos", *demo_id)? else {
                    return Err(StorageError::Domain(vibe_cs_domain::DomainError::NotFound(
                        format!("demo {demo_id}"),
                    )));
                };
                let current = read_demo_metadata(&transaction, *demo_id)?.ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::NotFound(format!("demo {demo_id}")))
                })?;
                let mut tag_ids = current.tags.iter().map(|tag| tag.id).collect::<Vec<_>>();
                tag_ids.retain(|tag_id| !removed.contains(tag_id));
                for tag_id in &update.add_tag_ids {
                    if !tag_ids.contains(tag_id) {
                        tag_ids.push(*tag_id);
                    }
                }
                if tag_ids.len() > vibe_cs_domain::DEMO_TAG_MAX_ASSIGNMENTS {
                    return Err(StorageError::Domain(vibe_cs_domain::DomainError::InvalidInput(
                        "a demo may have at most 32 tags".to_owned(),
                    )));
                }

                demo.updated_at = now;
                put_demo_row(&transaction, &demo)?;
                let match_source = if update.set_match_source {
                    update.match_source
                } else {
                    current.match_source
                };
                transaction.execute(
                    "INSERT INTO demo_metadata(demo_id, match_source, updated_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(demo_id) DO UPDATE SET match_source = excluded.match_source, updated_at = excluded.updated_at",
                    params![demo_id.to_string(), match_source.map(match_source_text), now.to_rfc3339()],
                )?;
                transaction.execute(
                    "DELETE FROM demo_tag_assignments WHERE demo_id = ?1",
                    [demo_id.to_string()],
                )?;
                for (position, tag_id) in tag_ids.iter().enumerate() {
                    let position = i64::try_from(position).map_err(|_| {
                        StorageError::Domain(vibe_cs_domain::DomainError::InvalidInput(
                            "demo tag position is out of range".to_owned(),
                        ))
                    })?;
                    transaction.execute(
                        "INSERT INTO demo_tag_assignments(demo_id, tag_id, position) VALUES (?1, ?2, ?3)",
                        params![demo_id.to_string(), tag_id.to_string(), position],
                    )?;
                }
                output.push(read_demo_metadata(&transaction, *demo_id)?.ok_or_else(|| {
                    StorageError::Domain(vibe_cs_domain::DomainError::Internal(
                        "demo disappeared during its metadata batch transaction".to_owned(),
                    ))
                })?);
            }
            transaction.commit()?;
            Ok(output)
        })
        .await
    }
}

pub(super) fn match_source_text(source: DemoMatchSource) -> &'static str {
    match source {
        DemoMatchSource::Challengermode => "challengermode",
        DemoMatchSource::Ebot => "ebot",
        DemoMatchSource::Esl => "esl",
        DemoMatchSource::Esplay => "esplay",
        DemoMatchSource::Esportal => "esportal",
        DemoMatchSource::Esportligaen => "esportligaen",
        DemoMatchSource::Faceit => "faceit",
        DemoMatchSource::Fastcup => "fastcup",
        DemoMatchSource::FiveEplay => "five_eplay",
        DemoMatchSource::Matchzy => "matchzy",
        DemoMatchSource::PerfectWorld => "perfect_world",
        DemoMatchSource::Pracc => "pracc",
        DemoMatchSource::Renown => "renown",
        DemoMatchSource::Valve => "valve",
    }
}

fn parse_match_source(value: &str) -> rusqlite::Result<DemoMatchSource> {
    match value {
        "challengermode" => Ok(DemoMatchSource::Challengermode),
        "ebot" => Ok(DemoMatchSource::Ebot),
        "esl" => Ok(DemoMatchSource::Esl),
        "esplay" => Ok(DemoMatchSource::Esplay),
        "esportal" => Ok(DemoMatchSource::Esportal),
        "esportligaen" => Ok(DemoMatchSource::Esportligaen),
        "faceit" => Ok(DemoMatchSource::Faceit),
        "fastcup" => Ok(DemoMatchSource::Fastcup),
        "five_eplay" => Ok(DemoMatchSource::FiveEplay),
        "matchzy" => Ok(DemoMatchSource::Matchzy),
        "perfect_world" => Ok(DemoMatchSource::PerfectWorld),
        "pracc" => Ok(DemoMatchSource::Pracc),
        "renown" => Ok(DemoMatchSource::Renown),
        "valve" => Ok(DemoMatchSource::Valve),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("invalid demo match source {other}").into(),
        )),
    }
}

pub(crate) fn read_demo_tag(row: &rusqlite::Row<'_>) -> rusqlite::Result<DemoTag> {
    let id = row.get::<_, String>(0)?;
    Ok(DemoTag {
        id: Uuid::parse_str(&id).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        name: row.get(1)?,
        color: row.get(2)?,
        created_at: parse_repository_datetime(&row.get::<_, String>(3)?)?,
        updated_at: parse_repository_datetime(&row.get::<_, String>(4)?)?,
    })
}

pub(super) fn read_demo_metadata(
    connection: &Connection,
    demo_id: Uuid,
) -> Result<Option<DemoMetadata>> {
    let Some(demo) = get_document::<DemoRecord>(connection, "demos", demo_id)? else {
        return Ok(None);
    };
    let stored = connection
        .query_row(
            "SELECT match_source, updated_at FROM demo_metadata WHERE demo_id = ?1",
            [demo_id.to_string()],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let (match_source, updated_at) = match stored {
        Some((source, updated_at)) => (
            source.as_deref().map(parse_match_source).transpose()?,
            parse_repository_datetime(&updated_at)?,
        ),
        None => (None, demo.updated_at),
    };
    let mut statement = connection.prepare(
        "SELECT tag.id, tag.name, tag.color, tag.created_at, tag.updated_at \
         FROM demo_tag_assignments AS assignment \
         INNER JOIN review_tags AS tag ON tag.id = assignment.tag_id \
         WHERE assignment.demo_id = ?1 ORDER BY assignment.position ASC",
    )?;
    let tags = statement
        .query_map([demo_id.to_string()], read_demo_tag)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(Some(DemoMetadata {
        demo_id,
        match_source,
        comment: demo.remark,
        tags,
        updated_at,
    }))
}
