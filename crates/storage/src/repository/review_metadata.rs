mod queries;

#[cfg(test)]
mod tests;

use chrono::Utc;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, PlayerReviewMetadata, ReviewMetadataUpdate, ReviewTag, ReviewTagCreate,
    RoundReviewMetadata,
};

use self::queries::{
    current_player_exists, current_round_source, read_current_round_metadata, read_player_metadata,
    read_round_metadata, replace_player_tags, replace_round_tags, validate_player_review_id,
    validate_round_number, validate_tag_ids,
};
use crate::repository::{Storage, parse_repository_datetime, read_demo_tag};
use crate::{Result, StorageError};

impl Storage {
    pub async fn create_review_tag(&self, input: ReviewTagCreate) -> Result<ReviewTag> {
        let input = input.normalize()?;
        self.run(move |connection| {
            let now = Utc::now();
            let tag = ReviewTag {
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

    pub async fn list_review_tags(&self) -> Result<Vec<ReviewTag>> {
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

    pub async fn update_review_tag(
        &self,
        id: Uuid,
        input: ReviewTagCreate,
    ) -> Result<Option<ReviewTag>> {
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
            Ok(Some(ReviewTag {
                id,
                name: input.name,
                color: input.color,
                created_at: parse_repository_datetime(&created_at)?,
                updated_at,
            }))
        })
        .await
    }

    pub async fn delete_review_tag(&self, id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            Ok(connection.execute("DELETE FROM review_tags WHERE id = ?1", [id.to_string()])? > 0)
        })
        .await
    }

    pub async fn get_player_review_metadata(
        &self,
        steam_id: String,
    ) -> Result<Option<PlayerReviewMetadata>> {
        validate_player_review_id(&steam_id)?;
        self.run(move |connection| read_player_metadata(connection, &steam_id))
            .await
    }

    pub async fn update_player_review_metadata(
        &self,
        steam_id: String,
        update: ReviewMetadataUpdate,
    ) -> Result<Option<PlayerReviewMetadata>> {
        validate_player_review_id(&steam_id)?;
        update.validate()?;
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !current_player_exists(&transaction, &steam_id)? {
                transaction.commit()?;
                return Ok(None);
            }
            validate_tag_ids(&transaction, &update.tag_ids)?;
            let now = Utc::now();
            transaction.execute(
                "INSERT INTO player_review_metadata(steam_id, comment, updated_at) \
                 VALUES (?1, ?2, ?3) \
                 ON CONFLICT(steam_id) DO UPDATE SET \
                    comment = excluded.comment, updated_at = excluded.updated_at",
                params![steam_id, update.comment, now.to_rfc3339()],
            )?;
            replace_player_tags(&transaction, &steam_id, &update.tag_ids)?;
            let metadata = read_player_metadata(&transaction, &steam_id)?.ok_or_else(|| {
                StorageError::Domain(DomainError::Internal(
                    "Player review metadata disappeared during its transaction".to_owned(),
                ))
            })?;
            transaction.commit()?;
            Ok(Some(metadata))
        })
        .await
    }

    pub async fn get_round_review_metadata(
        &self,
        demo_id: Uuid,
        round: u32,
    ) -> Result<Option<RoundReviewMetadata>> {
        validate_round_number(round)?;
        self.run(move |connection| read_current_round_metadata(connection, demo_id, round))
            .await
    }

    pub async fn update_round_review_metadata(
        &self,
        demo_id: Uuid,
        round: u32,
        update: ReviewMetadataUpdate,
    ) -> Result<Option<RoundReviewMetadata>> {
        validate_round_number(round)?;
        update.validate()?;
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some((source_sha256, analysis_updated_at)) =
                current_round_source(&transaction, demo_id, round)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            validate_tag_ids(&transaction, &update.tag_ids)?;
            let now = Utc::now();
            transaction.execute(
                "INSERT INTO round_review_metadata(\
                    demo_id, source_sha256, round, comment, updated_at\
                 ) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(demo_id, source_sha256, round) DO UPDATE SET \
                    comment = excluded.comment, updated_at = excluded.updated_at",
                params![
                    demo_id.to_string(),
                    source_sha256,
                    i64::from(round),
                    update.comment,
                    now.to_rfc3339(),
                ],
            )?;
            replace_round_tags(
                &transaction,
                demo_id,
                &source_sha256,
                round,
                &update.tag_ids,
            )?;
            let metadata = read_round_metadata(
                &transaction,
                demo_id,
                &source_sha256,
                round,
                analysis_updated_at,
            )?;
            transaction.commit()?;
            Ok(Some(metadata))
        })
        .await
    }
}
