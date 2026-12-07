mod heatmap;
mod projection;
mod sql;
mod types;

#[cfg(test)]
mod tests;

use rusqlite::params;
use vibe_cs_domain::MatchAnalysis;

use self::heatmap::{MAXIMUM_PLAYER_HEATMAP_POINTS, collect_player_heatmap_points};
use self::projection::{
    bounded_text, finish_projected_player, persisted_projected_player, player_projection_coverage,
    projected_player_by_id, projected_player_map, projected_player_match, validate_directory_query,
    validate_map_query, validate_match_query, validate_steam_id,
};
pub(super) use self::projection::{
    replace_player_match_projection, validate_player_match_projection,
};
use self::sql::{
    PLAYER_DIRECTORY_CTE, PLAYER_HEATMAP_ANALYSES_SQL, PLAYER_MAP_COUNT_SQL, PLAYER_MAP_PAGE_SQL,
    PLAYER_MATCH_COUNT_SQL, PLAYER_MATCH_PAGE_SQL, player_order_sql,
};
pub use self::types::{
    PlayerAggregateStats, PlayerComparisonProjection, PlayerDirectoryPage, PlayerDirectoryQuery,
    PlayerDirectorySort, PlayerHeatmapKind, PlayerHeatmapProjection, PlayerHeatmapQuery,
    PlayerMapPage, PlayerMapQuery, PlayerMatchPage, PlayerMatchQuery, PlayerProfile,
    PlayerProjectionCoverage, PlayerSortDirection, ProjectedPlayer, ProjectedPlayerHeatPoint,
    ProjectedPlayerMap, ProjectedPlayerMatch,
};
use super::{Storage, decode, row_u64, sql_u64};
use crate::{Result, StorageError};

impl Storage {
    pub async fn get_player(&self, steam_id: String) -> Result<Option<PlayerProfile>> {
        validate_steam_id(&steam_id)?;
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let coverage = player_projection_coverage(&transaction)?;
            let player = projected_player_by_id(&transaction, &steam_id)?;
            transaction.commit()?;
            Ok(player.map(|player| PlayerProfile { player, coverage }))
        })
        .await
    }

    pub async fn get_players(&self, steam_ids: [String; 2]) -> Result<PlayerComparisonProjection> {
        validate_steam_id(&steam_ids[0])?;
        validate_steam_id(&steam_ids[1])?;
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let coverage = player_projection_coverage(&transaction)?;
            let players = [
                projected_player_by_id(&transaction, &steam_ids[0])?,
                projected_player_by_id(&transaction, &steam_ids[1])?,
            ];
            transaction.commit()?;
            Ok(PlayerComparisonProjection { players, coverage })
        })
        .await
    }

    pub async fn list_players(&self, query: PlayerDirectoryQuery) -> Result<PlayerDirectoryPage> {
        let search = validate_directory_query(&query)?;
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let coverage = player_projection_coverage(&transaction)?;
            let count_sql = format!("{PLAYER_DIRECTORY_CTE} SELECT COUNT(*) FROM filtered");
            let total = transaction.query_row(&count_sql, [&search], |row| row_u64(row, 0))?;
            let order_sql = player_order_sql(query.sort, query.direction);
            let page_sql = format!(
                "{PLAYER_DIRECTORY_CTE} \
                 SELECT steam_id, current_name, current_team, last_match_date, \
                        last_cataloged_at, matches, kills, deaths, assists, headshots, damage, \
                        average_adr, average_kill_death_ratio \
                   FROM filtered ORDER BY {order_sql} LIMIT ?2 OFFSET ?3"
            );
            let offset = u64::from(query.page - 1) * u64::from(query.page_size);
            let mut statement = transaction.prepare(&page_sql)?;
            let persisted = statement
                .query_map(
                    params![search, query.page_size, sql_u64(offset)?],
                    persisted_projected_player,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);
            let items = persisted
                .into_iter()
                .map(|player| finish_projected_player(&transaction, player))
                .collect::<Result<Vec<_>>>()?;
            transaction.commit()?;
            Ok(PlayerDirectoryPage {
                items,
                total,
                page: query.page,
                page_size: query.page_size,
                coverage,
            })
        })
        .await
    }

    pub async fn list_player_matches(&self, query: PlayerMatchQuery) -> Result<PlayerMatchPage> {
        validate_match_query(&query)?;
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let coverage = player_projection_coverage(&transaction)?;
            let total = transaction.query_row(
                PLAYER_MATCH_COUNT_SQL,
                [query.steam_id.as_str()],
                |row| row_u64(row, 0),
            )?;
            let offset = u64::from(query.page - 1) * u64::from(query.page_size);
            let mut statement = transaction.prepare(PLAYER_MATCH_PAGE_SQL)?;
            let items = statement
                .query_map(
                    params![query.steam_id, query.page_size, sql_u64(offset)?],
                    projected_player_match,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);
            transaction.commit()?;
            Ok(PlayerMatchPage {
                steam_id: query.steam_id,
                items,
                total,
                page: query.page,
                page_size: query.page_size,
                coverage,
            })
        })
        .await
    }

    pub async fn list_player_maps(&self, query: PlayerMapQuery) -> Result<PlayerMapPage> {
        validate_map_query(&query)?;
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let coverage = player_projection_coverage(&transaction)?;
            let total =
                transaction.query_row(PLAYER_MAP_COUNT_SQL, [query.steam_id.as_str()], |row| {
                    row_u64(row, 0)
                })?;
            let offset = u64::from(query.page - 1) * u64::from(query.page_size);
            let mut statement = transaction.prepare(PLAYER_MAP_PAGE_SQL)?;
            let items = statement
                .query_map(
                    params![query.steam_id, query.page_size, sql_u64(offset)?],
                    projected_player_map,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);
            transaction.commit()?;
            Ok(PlayerMapPage {
                steam_id: query.steam_id,
                items,
                total,
                page: query.page,
                page_size: query.page_size,
                coverage,
            })
        })
        .await
    }

    pub async fn player_heatmap(
        &self,
        query: PlayerHeatmapQuery,
    ) -> Result<PlayerHeatmapProjection> {
        validate_steam_id(&query.steam_id)?;
        let map_name = bounded_text(&query.map_name, 128)
            .ok_or_else(|| StorageError::PlayerProjection("invalid heatmap map name".to_owned()))?;
        let kind = query.kind;
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let coverage = player_projection_coverage(&transaction)?;
            let mut statement = transaction.prepare(PLAYER_HEATMAP_ANALYSES_SQL)?;
            let mut rows = statement.query(params![query.steam_id, map_name])?;
            let mut points = Vec::new();
            let mut total = 0_u64;
            while let Some(row) = rows.next()? {
                let analysis: MatchAnalysis = decode(&row.get::<_, String>(0)?)?;
                if analysis.map_name != map_name {
                    continue;
                }
                collect_player_heatmap_points(
                    &analysis,
                    &query.steam_id,
                    kind,
                    &mut points,
                    &mut total,
                );
            }
            drop(rows);
            drop(statement);
            transaction.commit()?;
            let complete = total <= MAXIMUM_PLAYER_HEATMAP_POINTS;
            if complete {
                points.sort_by(|left, right| {
                    let kind_rank = |value: PlayerHeatmapKind| match value {
                        PlayerHeatmapKind::Kills => 0_u8,
                        PlayerHeatmapKind::Deaths => 1_u8,
                        PlayerHeatmapKind::All => 2_u8,
                    };
                    kind_rank(left.kind)
                        .cmp(&kind_rank(right.kind))
                        .then_with(|| left.demo_id.to_string().cmp(&right.demo_id.to_string()))
                        .then_with(|| left.evidence_id.cmp(&right.evidence_id))
                });
            } else {
                points.clear();
            }
            Ok(PlayerHeatmapProjection {
                steam_id: query.steam_id,
                map_name,
                points,
                total,
                maximum_points: MAXIMUM_PLAYER_HEATMAP_POINTS,
                complete,
                coverage,
            })
        })
        .await
    }
}
