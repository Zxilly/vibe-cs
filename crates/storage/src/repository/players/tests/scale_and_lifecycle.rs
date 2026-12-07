use std::time::Instant;

use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use uuid::Uuid;
use vibe_cs_domain::PlayerStats;

use super::super::sql::{
    EXACT_PLAYER_SQL, MAXIMUM_PLAYER_ALIASES, MAXIMUM_PLAYER_NAME_CHARS, MAXIMUM_PLAYER_TEAM_CHARS,
    PLAYER_ALIASES_SQL, PLAYER_DIRECTORY_CTE, PLAYER_MATCH_COUNT_SQL, PLAYER_MATCH_PAGE_SQL,
    PLAYER_PROJECTION_COVERAGE_SQL, player_order_sql,
};
use super::super::{
    PlayerDirectoryQuery, PlayerDirectorySort, PlayerMatchQuery, PlayerSortDirection,
};
use super::{PLAYER_ID, analysis, complete, demo, explain_plan};
use crate::Storage;

#[tokio::test]
async fn last_match_sort_keeps_unknown_dates_last_in_both_directions() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let known_player = "76561198000000001";
    let unknown_player = "76561198000000002";
    for (steam_id, match_date) in [
        (
            known_player,
            Some("2026-06-21T18:00:00Z".parse::<DateTime<Utc>>().unwrap()),
        ),
        (unknown_player, None),
    ] {
        let id = Uuid::new_v4();
        let mut record = demo(id);
        record.path = format!("C:/matches/{id}.dem");
        record.match_date = match_date;
        storage.put_demo(record).await.expect("put demo");
        let mut result = analysis(id);
        result.players[0].steam_id = steam_id.to_owned();
        complete(&storage, id, result).await.expect("complete");
    }

    for direction in [PlayerSortDirection::Asc, PlayerSortDirection::Desc] {
        let page = storage
            .list_players(PlayerDirectoryQuery {
                search: None,
                page: 1,
                page_size: 2,
                sort: PlayerDirectorySort::LastMatch,
                direction,
            })
            .await
            .expect("last-match sort");
        assert_eq!(page.items[0].steam_id, known_player);
        assert_eq!(page.items[1].steam_id, unknown_player);
        assert!(page.items[0].last_match_date.is_some());
        assert!(page.items[1].last_match_date.is_none());
    }
}

#[tokio::test]
async fn projection_preserves_bounded_local_name_and_team_fallbacks() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    let mut result = analysis(record.id);
    let template = result.players.remove(0);
    result.players = vec![
        PlayerStats {
            steam_id: "76561198000000001".to_owned(),
            name: "n".repeat(MAXIMUM_PLAYER_NAME_CHARS + 1),
            team: "bad\nteam".to_owned(),
            ..template.clone()
        },
        PlayerStats {
            steam_id: "76561198000000002".to_owned(),
            name: "bad\0name".to_owned(),
            team: "t".repeat(MAXIMUM_PLAYER_TEAM_CHARS + 1),
            ..template
        },
    ];
    complete(&storage, record.id, result)
        .await
        .expect("complete");

    for steam_id in ["76561198000000001", "76561198000000002"] {
        let profile = storage
            .get_player(steam_id.to_owned())
            .await
            .expect("profile read")
            .expect("projected player");
        assert_eq!(profile.player.name, steam_id);
        assert_eq!(profile.player.aliases.len(), 0);
        assert_eq!(profile.player.last_team, None);
        let matches = storage
            .list_player_matches(PlayerMatchQuery {
                steam_id: steam_id.to_owned(),
                page: 1,
                page_size: 20,
            })
            .await
            .expect("match read");
        assert_eq!(matches.items[0].team, None);
    }
    let rejected_text = storage
        .list_players(PlayerDirectoryQuery {
            search: Some("bad".to_owned()),
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::Player,
            direction: PlayerSortDirection::Asc,
        })
        .await
        .expect("rejected text search");
    assert_eq!(rejected_text.total, 0);
}

#[tokio::test]
async fn persistent_projection_queries_scale_without_reading_analysis_documents() {
    const ANALYSES: usize = 1_000;
    const PLAYERS_PER_ANALYSIS: usize = 10;
    const QUERY_CEILING: std::time::Duration = std::time::Duration::from_secs(5);

    let storage = Storage::open_in_memory().await.expect("open storage");
    let base_time = "2026-08-13T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
    let mut records = Vec::with_capacity(ANALYSES);
    for index in 0..ANALYSES {
        let id = Uuid::new_v4();
        let mut record = demo(id);
        record.path = format!("C:/scale/{index:04}-{id}.dem");
        record.file_name = format!("{index:04}-{id}.dem");
        record.display_name = format!("Scale match {index:04}");
        record.created_at = base_time + Duration::seconds(i64::try_from(index).unwrap());
        record.updated_at = record.created_at;
        records.push(record);
    }
    storage
        .put_demos(records.clone())
        .await
        .expect("put scale demos");
    for (analysis_index, record) in records.into_iter().enumerate() {
        let template = analysis(record.id).players.remove(0);
        let mut result = analysis(record.id);
        result.players = (1..=PLAYERS_PER_ANALYSIS)
            .map(|player_index| {
                let steam_id =
                    76_561_198_000_000_000_u64 + u64::try_from(player_index).expect("player index");
                PlayerStats {
                    steam_id: steam_id.to_string(),
                    name: format!("Scale Player {player_index:02}"),
                    team: format!("Team {}", player_index % 2),
                    kills: u32::try_from(analysis_index % 30 + player_index).unwrap(),
                    ..template.clone()
                }
            })
            .collect();
        complete(&storage, record.id, result)
            .await
            .expect("complete scale analysis");
    }

    let directory_started = Instant::now();
    let directory = storage
        .list_players(PlayerDirectoryQuery {
            search: None,
            page: 1,
            page_size: 5,
            sort: PlayerDirectorySort::Kills,
            direction: PlayerSortDirection::Desc,
        })
        .await
        .expect("scale directory page");
    let directory_elapsed = directory_started.elapsed();

    let match_started = Instant::now();
    let matches = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: "76561198000000001".to_owned(),
            page: 10,
            page_size: 50,
        })
        .await
        .expect("scale exact match page");
    let match_elapsed = match_started.elapsed();

    eprintln!(
        "player projection scale gate: analyses={ANALYSES}, rows={}, directory_count_page={directory_elapsed:?}, exact_match_page={match_elapsed:?}",
        ANALYSES * PLAYERS_PER_ANALYSIS
    );
    assert_eq!(directory.total, PLAYERS_PER_ANALYSIS as u64);
    assert_eq!(directory.items.len(), 5);
    assert_eq!(directory.coverage.projected_demos, ANALYSES as u64);
    assert_eq!(directory.coverage.total_analyses, ANALYSES as u64);
    assert!(directory.coverage.projection_complete);
    assert_eq!(matches.total, ANALYSES as u64);
    assert_eq!(matches.items.len(), 50);
    assert!(
        directory_elapsed < QUERY_CEILING,
        "directory: {directory_elapsed:?}"
    );
    assert!(match_elapsed < QUERY_CEILING, "matches: {match_elapsed:?}");

    for sql in [
        PLAYER_DIRECTORY_CTE,
        EXACT_PLAYER_SQL,
        PLAYER_ALIASES_SQL,
        PLAYER_MATCH_COUNT_SQL,
        PLAYER_MATCH_PAGE_SQL,
        PLAYER_PROJECTION_COVERAGE_SQL,
    ] {
        assert!(
            !sql.contains("document_json"),
            "player read SQL must never read serialized analysis documents: {sql}"
        );
    }
    let (payload_plan, coverage_plan) = storage
        .run(|connection| {
            let count_sql = format!("{PLAYER_DIRECTORY_CTE} SELECT COUNT(*) FROM filtered");
            let page_sql = format!(
                "{PLAYER_DIRECTORY_CTE} \
                 SELECT steam_id, current_name, current_team, last_match_date, \
                        last_cataloged_at, matches, kills, deaths, assists, headshots, damage, \
                        average_adr, average_kill_death_ratio \
                   FROM filtered ORDER BY {} LIMIT ?2 OFFSET ?3",
                player_order_sql(PlayerDirectorySort::Kills, PlayerSortDirection::Desc)
            );
            let mut payload_plan = explain_plan(connection, &count_sql, [Option::<String>::None])?;
            payload_plan.extend(explain_plan(
                connection,
                &page_sql,
                params![Option::<String>::None, 5_i64, 0_i64],
            )?);
            payload_plan.extend(explain_plan(
                connection,
                EXACT_PLAYER_SQL,
                params!["76561198000000001"],
            )?);
            payload_plan.extend(explain_plan(
                connection,
                PLAYER_ALIASES_SQL,
                params![
                    "76561198000000001",
                    "Scale Player 01",
                    i64::from(MAXIMUM_PLAYER_ALIASES),
                ],
            )?);
            payload_plan.extend(explain_plan(
                connection,
                PLAYER_MATCH_PAGE_SQL,
                params!["76561198000000001", 50_i64, 450_i64],
            )?);
            let coverage_plan = explain_plan(connection, PLAYER_PROJECTION_COVERAGE_SQL, [])?;
            Ok((payload_plan, coverage_plan))
        })
        .await
        .expect("explain player projection reads");
    assert!(
        payload_plan.iter().any(|detail| {
            detail.contains("player_match_items") || detail.contains("player_match_player_idx")
        }),
        "player payload plans must use persistent projection rows: {payload_plan:#?}"
    );
    assert!(
        payload_plan
            .iter()
            .filter(|detail| detail.contains("SEARCH analysis"))
            .all(|detail| detail.contains("sqlite_autoindex_analyses_1")),
        "player payload validity checks must bind analyses by demo id: {payload_plan:#?}"
    );
    assert!(
        coverage_plan
            .iter()
            .any(|detail| detail.starts_with("SCAN analyses USING COVERING INDEX")),
        "coverage total must count analyses through a covering index: {coverage_plan:#?}"
    );
    assert!(
        coverage_plan
            .iter()
            .filter(|detail| detail.contains("SEARCH analysis"))
            .all(|detail| detail.contains("sqlite_autoindex_analyses_1")),
        "coverage validity must bind each analysis by demo id: {coverage_plan:#?}"
    );
}

#[tokio::test]
async fn deleting_then_reanalyzing_cascades_and_replaces_player_rows() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    let mut first = analysis(record.id);
    let mut removed_player = first.players[0].clone();
    removed_player.steam_id = "76561198000000001".to_owned();
    first.players.push(removed_player);
    complete(&storage, record.id, first)
        .await
        .expect("first completion");

    assert!(storage.delete_analysis(record.id).await.unwrap());
    let removed = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("cascade read");
    assert_eq!(removed.total, 0);
    assert_eq!(removed.coverage.projected_demos, 0);
    assert_eq!(removed.coverage.total_analyses, 0);
    assert!(removed.coverage.projection_complete);

    let mut replacement = analysis(record.id);
    replacement.players[0].kills = 42;
    complete(&storage, record.id, replacement)
        .await
        .expect("replacement completion");
    let retained = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("replacement row");
    assert_eq!(retained.total, 1);
    assert_eq!(retained.items[0].kills, 42);
    assert_eq!(retained.coverage.projected_demos, 1);
    assert_eq!(retained.coverage.total_analyses, 1);
    assert!(
        storage
            .get_player("76561198000000001".to_owned())
            .await
            .expect("removed player lookup")
            .is_none()
    );
}

#[tokio::test]
async fn comparison_reads_both_ordered_identities_and_coverage_in_one_projection_snapshot() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    let mut result = analysis(record.id);
    let mut left = result.players[0].clone();
    left.steam_id = "76561198000000002".to_owned();
    left.name = "Left".to_owned();
    result.players.push(left);
    complete(&storage, record.id, result)
        .await
        .expect("complete");

    let comparison = storage
        .get_players(["76561198000000002".to_owned(), PLAYER_ID.to_owned()])
        .await
        .expect("comparison snapshot");

    assert_eq!(
        comparison.players.map(|player| player.unwrap().steam_id),
        ["76561198000000002", PLAYER_ID]
    );
    assert_eq!(comparison.coverage.projected_demos, 1);
    assert_eq!(comparison.coverage.total_analyses, 1);
    assert!(comparison.coverage.projection_complete);
}
