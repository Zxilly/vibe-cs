use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, MatchAnalysis, PlayerReviewMetadata, ReviewTag, RoundReviewMetadata,
    is_canonical_review_steam64, is_review_source_sha256,
};

use crate::repository::{parse_repository_datetime, read_demo_tag};
use crate::{Result, StorageError};

pub(super) fn validate_player_review_id(steam_id: &str) -> Result<()> {
    if is_canonical_review_steam64(steam_id) {
        return Ok(());
    }
    Err(DomainError::InvalidInput(
        "Player review metadata requires one canonical 17-digit Steam64 identity".to_owned(),
    )
    .into())
}

pub(super) fn validate_round_number(round: u32) -> Result<()> {
    if round > 0 {
        return Ok(());
    }
    Err(DomainError::InvalidInput(
        "Round review metadata requires a positive round number".to_owned(),
    )
    .into())
}

pub(super) fn player_projection_complete(connection: &Connection) -> Result<bool> {
    let (projected, analyses) = connection.query_row(
        "SELECT \
            (SELECT COUNT(*) FROM analyses AS analysis \
              INNER JOIN player_match_projection_state AS state \
                      ON state.demo_id = analysis.demo_id \
                     AND state.analysis_updated_at = analysis.updated_at \
                     AND state.projected_players = (\
                         SELECT COUNT(*) FROM player_match_items AS counted \
                          WHERE counted.demo_id = analysis.demo_id\
                     )), \
            (SELECT COUNT(*) FROM analyses)",
        [],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
    )?;
    Ok(projected == analyses)
}

pub(super) fn current_player_exists(connection: &Connection, steam_id: &str) -> Result<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS(\
            SELECT 1 FROM player_match_items AS item \
            INNER JOIN analyses AS analysis ON analysis.demo_id = item.demo_id \
            INNER JOIN player_match_projection_state AS state \
                    ON state.demo_id = analysis.demo_id \
                   AND state.analysis_updated_at = analysis.updated_at \
                   AND state.projected_players = (\
                       SELECT COUNT(*) FROM player_match_items AS counted \
                        WHERE counted.demo_id = analysis.demo_id\
                   ) \
            WHERE item.steam_id = ?1\
        )",
        [steam_id],
        |row| row.get(0),
    )?)
}

pub(super) fn validate_tag_ids(transaction: &Transaction<'_>, tag_ids: &[Uuid]) -> Result<()> {
    for tag_id in tag_ids {
        let exists = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM review_tags WHERE id = ?1)",
            [tag_id.to_string()],
            |row| row.get::<_, bool>(0),
        )?;
        if !exists {
            return Err(DomainError::InvalidInput(
                "one or more assigned review tags do not exist".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}

pub(super) fn replace_player_tags(
    transaction: &Transaction<'_>,
    steam_id: &str,
    tag_ids: &[Uuid],
) -> Result<()> {
    transaction.execute(
        "DELETE FROM player_review_tag_assignments WHERE steam_id = ?1",
        [steam_id],
    )?;
    for (position, tag_id) in tag_ids.iter().enumerate() {
        transaction.execute(
            "INSERT INTO player_review_tag_assignments(steam_id, tag_id, position) \
             VALUES (?1, ?2, ?3)",
            params![steam_id, tag_id.to_string(), usize_to_i64(position)?],
        )?;
    }
    Ok(())
}

pub(super) fn replace_round_tags(
    transaction: &Transaction<'_>,
    demo_id: Uuid,
    source_sha256: &str,
    round: u32,
    tag_ids: &[Uuid],
) -> Result<()> {
    transaction.execute(
        "DELETE FROM round_review_tag_assignments \
         WHERE demo_id = ?1 AND source_sha256 = ?2 AND round = ?3",
        params![demo_id.to_string(), source_sha256, i64::from(round)],
    )?;
    for (position, tag_id) in tag_ids.iter().enumerate() {
        transaction.execute(
            "INSERT INTO round_review_tag_assignments(\
                demo_id, source_sha256, round, tag_id, position\
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                demo_id.to_string(),
                source_sha256,
                i64::from(round),
                tag_id.to_string(),
                usize_to_i64(position)?,
            ],
        )?;
    }
    Ok(())
}

fn usize_to_i64(value: usize) -> Result<i64> {
    i64::try_from(value).map_err(|_| {
        StorageError::Domain(DomainError::InvalidInput(
            "review tag position is out of range".to_owned(),
        ))
    })
}

fn read_tags(
    connection: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
) -> Result<Vec<ReviewTag>> {
    let mut statement = connection.prepare(sql)?;
    Ok(statement
        .query_map(values, read_demo_tag)?
        .collect::<std::result::Result<Vec<_>, _>>()?)
}

pub(super) fn read_player_metadata(
    connection: &Connection,
    steam_id: &str,
) -> Result<Option<PlayerReviewMetadata>> {
    if !current_player_exists(connection, steam_id)? {
        if !player_projection_complete(connection)? {
            return Err(DomainError::DependencyUnavailable(
                "Player review metadata requires a complete current Player projection".to_owned(),
            )
            .into());
        }
        return Ok(None);
    }
    let stored = connection
        .query_row(
            "SELECT comment, updated_at FROM player_review_metadata WHERE steam_id = ?1",
            [steam_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let fallback = connection.query_row(
        "SELECT MAX(demo.created_at) \
         FROM player_match_items AS item \
         INNER JOIN analyses AS analysis ON analysis.demo_id = item.demo_id \
         INNER JOIN player_match_projection_state AS state \
                 ON state.demo_id = analysis.demo_id \
                AND state.analysis_updated_at = analysis.updated_at \
                AND state.projected_players = (\
                    SELECT COUNT(*) FROM player_match_items AS counted \
                     WHERE counted.demo_id = analysis.demo_id\
                ) \
         INNER JOIN demos AS demo ON demo.id = item.demo_id \
         WHERE item.steam_id = ?1",
        [steam_id],
        |row| row.get::<_, Option<String>>(0),
    )?;
    let (comment, updated_at) = match stored {
        Some((comment, updated_at)) => (comment, parse_repository_datetime(&updated_at)?),
        None => (
            String::new(),
            parse_repository_datetime(&fallback.ok_or_else(|| {
                StorageError::Domain(DomainError::Internal(
                    "Projected Player has no catalog timestamp".to_owned(),
                ))
            })?)?,
        ),
    };
    let tags = read_tags(
        connection,
        "SELECT tag.id, tag.name, tag.color, tag.created_at, tag.updated_at \
         FROM player_review_tag_assignments AS assignment \
         INNER JOIN review_tags AS tag ON tag.id = assignment.tag_id \
         WHERE assignment.steam_id = ?1 ORDER BY assignment.position ASC",
        [steam_id],
    )?;
    Ok(Some(PlayerReviewMetadata {
        steam_id: steam_id.to_owned(),
        comment,
        tags,
        updated_at,
    }))
}

pub(super) fn current_round_source(
    connection: &Connection,
    demo_id: Uuid,
    round: u32,
) -> Result<Option<(String, DateTime<Utc>)>> {
    let stored = connection
        .query_row(
            "SELECT demo.content_sha256, json_extract(demo.document_json, '$.file_size'), \
                    analysis.document_json, \
                    analysis.updated_at, run.input_sha256, run.input_size \
             FROM demos AS demo \
             LEFT JOIN analyses AS analysis ON analysis.demo_id = demo.id \
             LEFT JOIN analysis_runs AS run ON run.id = analysis.producer_run_id \
             WHERE demo.id = ?1",
            [demo_id.to_string()],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((demo_hash, demo_size, document, analysis_updated_at, run_hash, run_size)) = stored
    else {
        return Ok(None);
    };
    let (
        Some(demo_hash),
        Some(document),
        Some(analysis_updated_at),
        Some(run_hash),
        Some(run_size),
    ) = (demo_hash, document, analysis_updated_at, run_hash, run_size)
    else {
        return Err(DomainError::DependencyUnavailable(
            "Round review metadata requires one current completed Analysis".to_owned(),
        )
        .into());
    };
    if !is_review_source_sha256(&demo_hash)
        || demo_hash != run_hash
        || demo_size < 0
        || demo_size != run_size
    {
        return Err(DomainError::DependencyUnavailable(
            "Round review metadata source identity does not match its producer".to_owned(),
        )
        .into());
    }
    let analysis: MatchAnalysis = serde_json::from_str(&document)?;
    if analysis.demo_id != demo_id {
        return Err(DomainError::DependencyUnavailable(
            "Round review metadata Analysis belongs to another Demo".to_owned(),
        )
        .into());
    }
    let count = analysis
        .rounds
        .iter()
        .filter(|candidate| candidate.number == round)
        .count();
    if count == 0 {
        return Ok(None);
    }
    if count != 1 {
        return Err(DomainError::DependencyUnavailable(
            "Round review metadata requires one unique current round".to_owned(),
        )
        .into());
    }
    Ok(Some((
        demo_hash,
        parse_repository_datetime(&analysis_updated_at)?,
    )))
}

pub(super) fn read_current_round_metadata(
    connection: &Connection,
    demo_id: Uuid,
    round: u32,
) -> Result<Option<RoundReviewMetadata>> {
    let Some((source_sha256, analysis_updated_at)) =
        current_round_source(connection, demo_id, round)?
    else {
        return Ok(None);
    };
    Ok(Some(read_round_metadata(
        connection,
        demo_id,
        &source_sha256,
        round,
        analysis_updated_at,
    )?))
}

pub(super) fn read_round_metadata(
    connection: &Connection,
    demo_id: Uuid,
    source_sha256: &str,
    round: u32,
    fallback_updated_at: DateTime<Utc>,
) -> Result<RoundReviewMetadata> {
    let stored = connection
        .query_row(
            "SELECT comment, updated_at FROM round_review_metadata \
             WHERE demo_id = ?1 AND source_sha256 = ?2 AND round = ?3",
            params![demo_id.to_string(), source_sha256, i64::from(round)],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let (comment, updated_at) = match stored {
        Some((comment, updated_at)) => (comment, parse_repository_datetime(&updated_at)?),
        None => (String::new(), fallback_updated_at),
    };
    let tags = read_tags(
        connection,
        "SELECT tag.id, tag.name, tag.color, tag.created_at, tag.updated_at \
         FROM round_review_tag_assignments AS assignment \
         INNER JOIN review_tags AS tag ON tag.id = assignment.tag_id \
         WHERE assignment.demo_id = ?1 AND assignment.source_sha256 = ?2 \
           AND assignment.round = ?3 ORDER BY assignment.position ASC",
        params![demo_id.to_string(), source_sha256, i64::from(round)],
    )?;
    Ok(RoundReviewMetadata {
        demo_id,
        source_sha256: source_sha256.to_owned(),
        round,
        comment,
        tags,
        updated_at,
    })
}
