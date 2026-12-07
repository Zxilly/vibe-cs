use super::types::{PlayerDirectorySort, PlayerSortDirection};

pub(super) const MAXIMUM_PLAYER_MATCH_PAGE: u32 = 10_000;
pub(super) const MAXIMUM_PLAYER_MATCH_PAGE_SIZE: u32 = 100;
pub(super) const MAXIMUM_PLAYER_NAME_CHARS: usize = 128;
pub(super) const MAXIMUM_PLAYER_TEAM_CHARS: usize = 32;
pub(super) const MAXIMUM_PLAYER_SEARCH_CHARS: usize = 128;
pub(super) const MAXIMUM_PLAYER_ALIASES: u32 = 32;

macro_rules! valid_player_projections_cte {
    () => {
        "valid_player_projections AS (\
    SELECT analysis.demo_id \
      FROM analyses AS analysis \
      INNER JOIN player_match_projection_state AS state \
              ON state.demo_id = analysis.demo_id \
             AND state.analysis_updated_at = analysis.updated_at \
             AND state.projected_players = (\
                 SELECT COUNT(*) FROM player_match_items AS counted \
                  WHERE counted.demo_id = analysis.demo_id\
             )\
)"
    };
}

pub(super) const PLAYER_DIRECTORY_CTE: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    ", aggregated AS (\
    SELECT item.steam_id, \
           (SELECT latest.player_name \
              FROM player_match_items AS latest \
              INNER JOIN valid_player_projections AS latest_projection \
                      ON latest_projection.demo_id = latest.demo_id \
              INNER JOIN demos AS latest_demo ON latest_demo.id = latest.demo_id \
             WHERE latest.steam_id = item.steam_id \
             ORDER BY latest_demo.created_at DESC, latest.demo_id ASC LIMIT 1) AS current_name, \
           (SELECT latest.player_name_key \
              FROM player_match_items AS latest \
              INNER JOIN valid_player_projections AS latest_projection \
                      ON latest_projection.demo_id = latest.demo_id \
              INNER JOIN demos AS latest_demo ON latest_demo.id = latest.demo_id \
             WHERE latest.steam_id = item.steam_id \
             ORDER BY latest_demo.created_at DESC, latest.demo_id ASC LIMIT 1) AS current_name_key, \
           (SELECT latest.team \
              FROM player_match_items AS latest \
              INNER JOIN valid_player_projections AS latest_projection \
                      ON latest_projection.demo_id = latest.demo_id \
              INNER JOIN demos AS latest_demo ON latest_demo.id = latest.demo_id \
             WHERE latest.steam_id = item.steam_id \
             ORDER BY latest_demo.created_at DESC, latest.demo_id ASC LIMIT 1) AS current_team, \
           (SELECT latest.team_key \
              FROM player_match_items AS latest \
              INNER JOIN valid_player_projections AS latest_projection \
                      ON latest_projection.demo_id = latest.demo_id \
              INNER JOIN demos AS latest_demo ON latest_demo.id = latest.demo_id \
             WHERE latest.steam_id = item.steam_id \
             ORDER BY latest_demo.created_at DESC, latest.demo_id ASC LIMIT 1) AS current_team_key, \
           MAX(demo.match_date) AS last_match_date, \
           MAX(demo.created_at) AS last_cataloged_at, \
           COUNT(*) AS matches, SUM(item.kills) AS kills, SUM(item.deaths) AS deaths, \
           SUM(item.assists) AS assists, SUM(item.headshots) AS headshots, \
           SUM(item.damage) AS damage, AVG(item.adr) AS average_adr, \
           AVG(item.kill_death_ratio) AS average_kill_death_ratio \
      FROM player_match_items AS item \
      INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
      INNER JOIN demos AS demo ON demo.id = item.demo_id \
     GROUP BY item.steam_id\
), filtered AS (\
    SELECT * FROM aggregated \
     WHERE ?1 IS NULL OR instr(steam_id, ?1) > 0 \
        OR EXISTS (\
            SELECT 1 FROM player_match_items AS candidate \
            INNER JOIN valid_player_projections AS candidate_projection \
                    ON candidate_projection.demo_id = candidate.demo_id \
             WHERE candidate.steam_id = aggregated.steam_id \
               AND instr(candidate.player_name_key, ?1) > 0\
        )\
)"
);

pub(super) const EXACT_PLAYER_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    " SELECT item.steam_id, \
       (SELECT latest.player_name \
          FROM player_match_items AS latest \
          INNER JOIN valid_player_projections AS latest_projection \
                  ON latest_projection.demo_id = latest.demo_id \
          INNER JOIN demos AS latest_demo ON latest_demo.id = latest.demo_id \
         WHERE latest.steam_id = ?1 \
         ORDER BY latest_demo.created_at DESC, latest.demo_id ASC LIMIT 1), \
       (SELECT latest.team \
          FROM player_match_items AS latest \
          INNER JOIN valid_player_projections AS latest_projection \
                  ON latest_projection.demo_id = latest.demo_id \
          INNER JOIN demos AS latest_demo ON latest_demo.id = latest.demo_id \
         WHERE latest.steam_id = ?1 \
         ORDER BY latest_demo.created_at DESC, latest.demo_id ASC LIMIT 1), \
       MAX(demo.match_date), MAX(demo.created_at), COUNT(*), \
       SUM(item.kills), SUM(item.deaths), SUM(item.assists), SUM(item.headshots), \
       SUM(item.damage), AVG(item.adr), AVG(item.kill_death_ratio) \
  FROM player_match_items AS item \
  INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
  INNER JOIN demos AS demo ON demo.id = item.demo_id \
 WHERE item.steam_id = ?1 \
 GROUP BY item.steam_id"
);

pub(super) const PLAYER_MATCH_COUNT_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    " SELECT COUNT(*) \
        FROM player_match_items AS item \
        INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
       WHERE item.steam_id = ?1"
);

pub(super) const PLAYER_ALIASES_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    ", distinct_aliases AS (\
        SELECT item.player_name, item.player_name_key, \
               MAX(demo.created_at) AS latest_cataloged_at, \
               MIN(item.demo_id) AS stable_demo_id \
          FROM player_match_items AS item \
          INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
          INNER JOIN demos AS demo ON demo.id = item.demo_id \
         WHERE item.steam_id = ?1 AND item.player_name <> ?2 \
         GROUP BY item.player_name\
    ), counted_aliases AS (\
        SELECT player_name, player_name_key, latest_cataloged_at, stable_demo_id, \
               COUNT(*) OVER() AS aliases_total \
          FROM distinct_aliases\
    ) \
    SELECT player_name, aliases_total \
      FROM counted_aliases \
     ORDER BY latest_cataloged_at DESC, player_name_key ASC, player_name ASC, stable_demo_id ASC \
     LIMIT ?3"
);

pub(super) const PLAYER_MATCH_PAGE_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    " SELECT item.demo_id, demo.display_name, demo.map_name, \
       demo.match_date, demo.created_at, item.team, item.kills, item.deaths, item.assists, \
       item.headshots, item.damage, item.adr, item.kill_death_ratio \
  FROM player_match_items AS item \
  INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
  INNER JOIN demos AS demo ON demo.id = item.demo_id \
 WHERE item.steam_id = ?1 \
 ORDER BY (demo.match_date IS NULL) ASC, demo.match_date DESC, \
          demo.created_at DESC, item.demo_id ASC \
 LIMIT ?2 OFFSET ?3"
);

pub(super) const PLAYER_MAP_COUNT_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    " SELECT COUNT(*) FROM (\
        SELECT demo.map_name \
          FROM player_match_items AS item \
          INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
          INNER JOIN demos AS demo ON demo.id = item.demo_id \
         WHERE item.steam_id = ?1 \
         GROUP BY demo.map_name\
      )"
);

pub(super) const PLAYER_MAP_PAGE_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    " SELECT demo.map_name, COUNT(*), SUM(item.kills), SUM(item.deaths), \
       SUM(item.assists), SUM(item.headshots), SUM(item.damage), AVG(item.adr), \
       AVG(item.kill_death_ratio) \
  FROM player_match_items AS item \
  INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
  INNER JOIN demos AS demo ON demo.id = item.demo_id \
 WHERE item.steam_id = ?1 \
 GROUP BY demo.map_name \
 ORDER BY COUNT(*) DESC, (demo.map_name IS NULL) ASC, \
          lower(demo.map_name) ASC, demo.map_name ASC \
 LIMIT ?2 OFFSET ?3"
);

pub(super) const PLAYER_PROJECTION_COVERAGE_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    " SELECT \
    (SELECT COUNT(*) FROM valid_player_projections), \
    (SELECT COUNT(*) FROM analyses)"
);

pub(super) const PLAYER_HEATMAP_ANALYSES_SQL: &str = concat!(
    "WITH ",
    valid_player_projections_cte!(),
    " SELECT analysis.document_json \
        FROM player_match_items AS item \
        INNER JOIN valid_player_projections AS projection ON projection.demo_id = item.demo_id \
        INNER JOIN analyses AS analysis ON analysis.demo_id = item.demo_id \
        INNER JOIN demos AS demo ON demo.id = item.demo_id \
       WHERE item.steam_id = ?1 \
         AND demo.map_name = ?2 \
       ORDER BY item.demo_id ASC"
);

pub(super) fn player_order_sql(
    sort: PlayerDirectorySort,
    direction: PlayerSortDirection,
) -> &'static str {
    match (sort, direction) {
        (PlayerDirectorySort::Player, PlayerSortDirection::Asc) => {
            "current_name_key ASC, current_name ASC, steam_id ASC"
        }
        (PlayerDirectorySort::Player, PlayerSortDirection::Desc) => {
            "current_name_key DESC, current_name ASC, steam_id ASC"
        }
        (PlayerDirectorySort::Team, PlayerSortDirection::Asc) => {
            "(current_team_key IS NULL) ASC, current_team_key ASC, current_team ASC, steam_id ASC"
        }
        (PlayerDirectorySort::Team, PlayerSortDirection::Desc) => {
            "(current_team_key IS NULL) ASC, current_team_key DESC, current_team ASC, steam_id ASC"
        }
        (PlayerDirectorySort::Matches, PlayerSortDirection::Asc) => "matches ASC, steam_id ASC",
        (PlayerDirectorySort::Matches, PlayerSortDirection::Desc) => "matches DESC, steam_id ASC",
        (PlayerDirectorySort::Kd, PlayerSortDirection::Asc) => {
            "(kills = 0 AND deaths = 0) ASC, \
             (deaths = 0 AND kills > 0) ASC, \
             (CAST(kills AS REAL) / CAST(MAX(deaths, 1) AS REAL)) ASC, steam_id ASC"
        }
        (PlayerDirectorySort::Kd, PlayerSortDirection::Desc) => {
            "(kills = 0 AND deaths = 0) ASC, \
             (deaths = 0 AND kills > 0) DESC, \
             (CAST(kills AS REAL) / CAST(MAX(deaths, 1) AS REAL)) DESC, steam_id ASC"
        }
        (PlayerDirectorySort::Kills, PlayerSortDirection::Asc) => "kills ASC, steam_id ASC",
        (PlayerDirectorySort::Kills, PlayerSortDirection::Desc) => "kills DESC, steam_id ASC",
        (PlayerDirectorySort::Deaths, PlayerSortDirection::Asc) => "deaths ASC, steam_id ASC",
        (PlayerDirectorySort::Deaths, PlayerSortDirection::Desc) => "deaths DESC, steam_id ASC",
        (PlayerDirectorySort::Assists, PlayerSortDirection::Asc) => "assists ASC, steam_id ASC",
        (PlayerDirectorySort::Assists, PlayerSortDirection::Desc) => "assists DESC, steam_id ASC",
        (PlayerDirectorySort::Headshots, PlayerSortDirection::Asc) => {
            "(kills = 0) ASC, \
             (CAST(headshots AS REAL) / CAST(NULLIF(kills, 0) AS REAL)) ASC, steam_id ASC"
        }
        (PlayerDirectorySort::Headshots, PlayerSortDirection::Desc) => {
            "(kills = 0) ASC, \
             (CAST(headshots AS REAL) / CAST(NULLIF(kills, 0) AS REAL)) DESC, steam_id ASC"
        }
        (PlayerDirectorySort::Adr, PlayerSortDirection::Asc) => {
            "(average_adr IS NULL) ASC, average_adr ASC, steam_id ASC"
        }
        (PlayerDirectorySort::Adr, PlayerSortDirection::Desc) => {
            "(average_adr IS NULL) ASC, average_adr DESC, steam_id ASC"
        }
        (PlayerDirectorySort::Damage, PlayerSortDirection::Asc) => "damage ASC, steam_id ASC",
        (PlayerDirectorySort::Damage, PlayerSortDirection::Desc) => "damage DESC, steam_id ASC",
        (PlayerDirectorySort::LastMatch, PlayerSortDirection::Asc) => {
            "(last_match_date IS NULL) ASC, last_match_date ASC, \
             last_cataloged_at DESC, steam_id ASC"
        }
        (PlayerDirectorySort::LastMatch, PlayerSortDirection::Desc) => {
            "(last_match_date IS NULL) ASC, last_match_date DESC, \
             last_cataloged_at DESC, steam_id ASC"
        }
    }
}
