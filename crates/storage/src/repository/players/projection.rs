use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension as _, Transaction, params};
use uuid::Uuid;
use vibe_cs_domain::{DomainError, MatchAnalysis};

use super::sql::{
    EXACT_PLAYER_SQL, MAXIMUM_PLAYER_ALIASES, MAXIMUM_PLAYER_MATCH_PAGE,
    MAXIMUM_PLAYER_MATCH_PAGE_SIZE, MAXIMUM_PLAYER_NAME_CHARS, MAXIMUM_PLAYER_SEARCH_CHARS,
    MAXIMUM_PLAYER_TEAM_CHARS, PLAYER_ALIASES_SQL, PLAYER_PROJECTION_COVERAGE_SQL,
};
use super::types::{
    PersistedProjectedPlayer, PlayerAggregateStats, PlayerDirectoryQuery, PlayerMapQuery,
    PlayerMatchQuery, PlayerProjectionCoverage, ProjectedPlayer, ProjectedPlayerMap,
    ProjectedPlayerMatch,
};
use crate::repository::{row_u64, sql_u64};
use crate::{Result, StorageError};

pub(crate) fn replace_player_match_projection(
    transaction: &Transaction<'_>,
    analysis: &MatchAnalysis,
    analysis_updated_at: &str,
) -> Result<()> {
    validate_player_match_projection(analysis)?;
    let projected = analysis
        .players
        .iter()
        .filter(|player| is_steam_id(&player.steam_id))
        .collect::<Vec<_>>();
    transaction.execute(
        "DELETE FROM player_match_items WHERE demo_id = ?1",
        [analysis.demo_id.to_string()],
    )?;
    let mut projected_players = 0_u64;
    for player in projected {
        let name = bounded_text(&player.name, MAXIMUM_PLAYER_NAME_CHARS)
            .unwrap_or_else(|| player.steam_id.clone());
        let name_key = name.to_lowercase();
        let team = bounded_text(&player.team, MAXIMUM_PLAYER_TEAM_CHARS);
        let team_key = team.as_deref().map(str::to_lowercase);
        transaction.execute(
            "INSERT INTO player_match_items(\
                 demo_id, steam_id, player_name, player_name_key, team, team_key, kills, deaths, \
                 assists, headshots, damage, adr, kill_death_ratio\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                analysis.demo_id.to_string(),
                player.steam_id,
                name,
                name_key,
                team,
                team_key,
                i64::from(player.kills),
                i64::from(player.deaths),
                i64::from(player.assists),
                i64::from(player.headshots),
                i64::from(player.damage),
                player.adr,
                player.kill_death_ratio,
            ],
        )?;
        projected_players = projected_players.saturating_add(1);
    }
    transaction.execute(
        "INSERT INTO player_match_projection_state(\
             demo_id, analysis_updated_at, projected_players\
         ) VALUES (?1, ?2, ?3) \
         ON CONFLICT(demo_id) DO UPDATE SET \
             analysis_updated_at = excluded.analysis_updated_at, \
             projected_players = excluded.projected_players",
        params![
            analysis.demo_id.to_string(),
            analysis_updated_at,
            sql_u64(projected_players)?,
        ],
    )?;
    Ok(())
}

pub(crate) fn validate_player_match_projection(analysis: &MatchAnalysis) -> Result<()> {
    let mut identities = HashSet::with_capacity(analysis.players.len());
    for player in analysis
        .players
        .iter()
        .filter(|player| is_steam_id(&player.steam_id))
    {
        if !identities.insert(player.steam_id.as_str()) {
            return Err(StorageError::PlayerProjection(format!(
                "duplicate valid Steam64 identity {} in analysis {}",
                player.steam_id, analysis.demo_id
            )));
        }
        if !player.adr.is_finite() || player.adr < 0.0 {
            return Err(StorageError::PlayerProjection(format!(
                "player {} has invalid ADR in analysis {}",
                player.steam_id, analysis.demo_id
            )));
        }
        if !player.kill_death_ratio.is_finite() || player.kill_death_ratio < 0.0 {
            return Err(StorageError::PlayerProjection(format!(
                "player {} has invalid kill/death ratio in analysis {}",
                player.steam_id, analysis.demo_id
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_match_query(query: &PlayerMatchQuery) -> Result<()> {
    validate_steam_id(&query.steam_id)?;
    if !(1..=MAXIMUM_PLAYER_MATCH_PAGE).contains(&query.page) {
        return Err(DomainError::InvalidInput(format!(
            "page must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE}"
        ))
        .into());
    }
    if !(1..=MAXIMUM_PLAYER_MATCH_PAGE_SIZE).contains(&query.page_size) {
        return Err(DomainError::InvalidInput(format!(
            "page_size must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE_SIZE}"
        ))
        .into());
    }
    Ok(())
}

pub(super) fn validate_map_query(query: &PlayerMapQuery) -> Result<()> {
    validate_steam_id(&query.steam_id)?;
    validate_pagination(query.page, query.page_size)
}

fn validate_pagination(page: u32, page_size: u32) -> Result<()> {
    if !(1..=MAXIMUM_PLAYER_MATCH_PAGE).contains(&page) {
        return Err(DomainError::InvalidInput(format!(
            "page must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE}"
        ))
        .into());
    }
    if !(1..=MAXIMUM_PLAYER_MATCH_PAGE_SIZE).contains(&page_size) {
        return Err(DomainError::InvalidInput(format!(
            "page_size must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE_SIZE}"
        ))
        .into());
    }
    Ok(())
}

pub(super) fn validate_steam_id(steam_id: &str) -> Result<()> {
    if is_steam_id(steam_id) {
        return Ok(());
    }
    Err(DomainError::InvalidInput(
        "Steam ID must contain one valid 17-digit Steam64 identity".to_owned(),
    )
    .into())
}

pub(super) fn validate_directory_query(query: &PlayerDirectoryQuery) -> Result<Option<String>> {
    if !(1..=MAXIMUM_PLAYER_MATCH_PAGE).contains(&query.page) {
        return Err(DomainError::InvalidInput(format!(
            "page must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE}"
        ))
        .into());
    }
    if !(1..=MAXIMUM_PLAYER_MATCH_PAGE_SIZE).contains(&query.page_size) {
        return Err(DomainError::InvalidInput(format!(
            "page_size must be between 1 and {MAXIMUM_PLAYER_MATCH_PAGE_SIZE}"
        ))
        .into());
    }
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if search.is_some_and(|value| value.chars().count() > MAXIMUM_PLAYER_SEARCH_CHARS) {
        return Err(DomainError::InvalidInput(format!(
            "search must contain at most {MAXIMUM_PLAYER_SEARCH_CHARS} characters"
        ))
        .into());
    }
    Ok(search.map(str::to_lowercase))
}

pub(super) fn player_projection_coverage(
    connection: &Connection,
) -> Result<PlayerProjectionCoverage> {
    let (projected_demos, total_analyses) =
        connection.query_row(PLAYER_PROJECTION_COVERAGE_SQL, [], |row| {
            Ok((row_u64(row, 0)?, row_u64(row, 1)?))
        })?;
    Ok(PlayerProjectionCoverage {
        projected_demos,
        total_analyses,
        projection_complete: projected_demos == total_analyses,
    })
}

pub(super) fn projected_player_match(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ProjectedPlayerMatch> {
    let demo_id = row.get::<_, String>(0)?;
    Ok(ProjectedPlayerMatch {
        demo_id: parse_uuid(&demo_id, 0)?,
        demo_name: row.get(1)?,
        map_name: row.get(2)?,
        match_date: row.get(3)?,
        cataloged_at: row.get(4)?,
        team: row.get(5)?,
        kills: row_u32(row, 6)?,
        deaths: row_u32(row, 7)?,
        assists: row_u32(row, 8)?,
        headshots: row_u32(row, 9)?,
        damage: row_u32(row, 10)?,
        adr: row.get(11)?,
        kill_death_ratio: row.get(12)?,
    })
}

pub(super) fn projected_player_map(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ProjectedPlayerMap> {
    Ok(ProjectedPlayerMap {
        map_name: row.get(0)?,
        stats: PlayerAggregateStats {
            matches: row_u32(row, 1)?,
            kills: row_u64(row, 2)?,
            deaths: row_u64(row, 3)?,
            assists: row_u64(row, 4)?,
            headshots: row_u64(row, 5)?,
            damage: row_u64(row, 6)?,
            average_adr: row.get(7)?,
            average_kill_death_ratio: row.get(8)?,
        },
    })
}

pub(super) fn persisted_projected_player(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<PersistedProjectedPlayer> {
    Ok(PersistedProjectedPlayer {
        steam_id: row.get(0)?,
        name: row.get(1)?,
        last_team: row.get(2)?,
        last_match_date: row.get(3)?,
        last_cataloged_at: row.get(4)?,
        stats: PlayerAggregateStats {
            matches: row_u32(row, 5)?,
            kills: row_u64(row, 6)?,
            deaths: row_u64(row, 7)?,
            assists: row_u64(row, 8)?,
            headshots: row_u64(row, 9)?,
            damage: row_u64(row, 10)?,
            average_adr: row.get(11)?,
            average_kill_death_ratio: row.get(12)?,
        },
    })
}

pub(super) fn finish_projected_player(
    connection: &Connection,
    persisted: PersistedProjectedPlayer,
) -> Result<ProjectedPlayer> {
    let mut statement = connection.prepare(PLAYER_ALIASES_SQL)?;
    let persisted_aliases = statement
        .query_map(
            params![
                persisted.steam_id,
                persisted.name,
                i64::from(MAXIMUM_PLAYER_ALIASES),
            ],
            |row| Ok((row.get::<_, String>(0)?, row_u64(row, 1)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let aliases_total = persisted_aliases
        .first()
        .map_or(0, |(_, aliases_total)| *aliases_total);
    let aliases = persisted_aliases
        .into_iter()
        .map(|(alias, _)| alias)
        .collect();
    Ok(ProjectedPlayer {
        steam_id: persisted.steam_id,
        name: persisted.name,
        aliases,
        aliases_total,
        last_team: persisted.last_team,
        last_match_date: persisted.last_match_date,
        last_cataloged_at: persisted.last_cataloged_at,
        stats: persisted.stats,
    })
}

pub(super) fn projected_player_by_id(
    connection: &Connection,
    steam_id: &str,
) -> Result<Option<ProjectedPlayer>> {
    connection
        .query_row(EXACT_PLAYER_SQL, [steam_id], persisted_projected_player)
        .optional()?
        .map(|player| finish_projected_player(connection, player))
        .transpose()
}

fn parse_uuid(value: &str, index: usize) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn row_u32(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u32> {
    let value = row.get::<_, i64>(index)?;
    u32::try_from(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

pub(super) fn bounded_text(value: &str, maximum_chars: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.chars().count() <= maximum_chars
        && !value.contains(['\r', '\n', '\0']))
    .then(|| value.to_owned())
}

fn is_steam_id(value: &str) -> bool {
    if value.len() != 17 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(steam_id) = value.parse::<u64>() else {
        return false;
    };
    let universe = (steam_id >> 56) & 0xff;
    let account_type = (steam_id >> 52) & 0x0f;
    let instance = (steam_id >> 32) & 0x000f_ffff;
    let account_id = steam_id & u64::from(u32::MAX);
    universe == 1 && account_type == 1 && instance == 1 && account_id != 0
}
