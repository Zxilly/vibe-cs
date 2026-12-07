use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;
use vibe_cs_domain::PlayerStats;

use super::super::{
    PlayerDirectoryQuery, PlayerDirectorySort, PlayerMatchQuery, PlayerSortDirection,
};
use super::{PLAYER_ID, analysis, complete, demo};
use crate::Storage;

#[tokio::test]
async fn profile_reads_one_exact_projected_steam_identity_with_coverage() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    complete(&storage, record.id, analysis(record.id))
        .await
        .expect("complete");

    let profile = storage
        .get_player(PLAYER_ID.to_owned())
        .await
        .expect("get player")
        .expect("projected player");

    assert_eq!(profile.player.steam_id, PLAYER_ID);
    assert_eq!(profile.player.name, "FalleN");
    assert_eq!(profile.coverage.projected_demos, 1);
    assert_eq!(profile.coverage.total_analyses, 1);
    assert!(profile.coverage.projection_complete);
    assert!(
        storage
            .get_player("76561198000000001".to_owned())
            .await
            .expect("unknown lookup")
            .is_none()
    );
}

#[tokio::test]
async fn trusted_match_date_updates_reorder_without_reprojection_or_changing_current_identity() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let older_id = Uuid::parse_str("ee98d419-cf81-4a3a-831f-e0e19882d3b0").unwrap();
    let newer_id = Uuid::parse_str("70330609-4b7a-44d3-9c03-47336e5e578c").unwrap();
    let mut older = demo(older_id);
    older.created_at = "2026-08-13T16:51:52.817524300Z".parse().unwrap();
    older.updated_at = older.created_at;
    older.display_name = "M1 Mirage".to_owned();
    let mut newer = demo(newer_id);
    newer.created_at = "2026-08-13T16:51:58.999300400Z".parse().unwrap();
    newer.updated_at = newer.created_at;
    newer.display_name = "M2 Anubis".to_owned();
    storage.put_demo(older.clone()).await.expect("put older");
    storage.put_demo(newer.clone()).await.expect("put newer");
    let mut older_analysis = analysis(older_id);
    older_analysis.players[0].name = "Historical FalleN".to_owned();
    older_analysis.players[0].team = "Historical team".to_owned();
    complete(&storage, older_id, older_analysis)
        .await
        .expect("complete older");
    let mut newer_analysis = analysis(newer_id);
    newer_analysis.map_name = "de_anubis".to_owned();
    newer_analysis.players[0].name = "Current FalleN".to_owned();
    newer_analysis.players[0].team = "Current team".to_owned();
    complete(&storage, newer_id, newer_analysis)
        .await
        .expect("complete newer");

    let trusted_date = "2026-06-21T18:00:00Z".parse::<DateTime<Utc>>().unwrap();
    let mut updated = storage.get_demo(older_id).await.unwrap().unwrap();
    updated.match_date = Some(trusted_date);
    storage
        .put_demo(updated)
        .await
        .expect("publish trusted date");

    let matches = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("ordered matches");
    assert_eq!(
        matches
            .items
            .iter()
            .map(|item| (item.demo_id, item.match_date))
            .collect::<Vec<_>>(),
        vec![(older_id, Some(trusted_date)), (newer_id, None)]
    );

    let directory = storage
        .list_players(PlayerDirectoryQuery {
            search: Some("Historical FalleN".to_owned()),
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::LastMatch,
            direction: PlayerSortDirection::Desc,
        })
        .await
        .expect("alias search");
    let player = directory.items.first().expect("alias match");
    assert_eq!(player.name, "Current FalleN");
    assert_eq!(player.aliases, vec!["Historical FalleN"]);
    assert_eq!(player.last_team.as_deref(), Some("Current team"));
    assert_eq!(player.last_match_date, Some(trusted_date));
    assert_eq!(player.last_cataloged_at, newer.created_at);
}

#[tokio::test]
async fn directory_sort_ties_page_stably_by_steam_id() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    let mut result = analysis(record.id);
    let template = result.players.remove(0);
    result.players = [
        "76561198000000003",
        "76561198000000001",
        "76561198000000002",
    ]
    .into_iter()
    .map(|steam_id| PlayerStats {
        steam_id: steam_id.to_owned(),
        name: "Tie".to_owned(),
        ..template.clone()
    })
    .collect();
    complete(&storage, record.id, result)
        .await
        .expect("complete");
    let query = |page| PlayerDirectoryQuery {
        search: None,
        page,
        page_size: 2,
        sort: PlayerDirectorySort::Kills,
        direction: PlayerSortDirection::Desc,
    };

    let first = storage.list_players(query(1)).await.expect("first page");
    let second = storage.list_players(query(2)).await.expect("second page");
    let repeated = storage
        .list_players(query(1))
        .await
        .expect("repeat first page");

    assert_eq!(first.total, 3);
    assert_eq!(second.total, 3);
    assert_eq!(
        first
            .items
            .iter()
            .map(|player| player.steam_id.as_str())
            .collect::<Vec<_>>(),
        vec!["76561198000000001", "76561198000000002"]
    );
    assert_eq!(second.items[0].steam_id, "76561198000000003");
    assert_eq!(first.items, repeated.items);
}

#[tokio::test]
async fn directory_sorts_the_displayed_kd_and_headshot_rates_before_paging() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let lower_ratio = "76561198000000001";
    let higher_ratio = "76561198000000002";
    for (index, id) in [Uuid::new_v4(), Uuid::new_v4()].into_iter().enumerate() {
        let mut record = demo(id);
        record.path = format!("C:/matches/{id}.dem");
        storage.put_demo(record).await.expect("put demo");
        let mut result = analysis(id);
        let mut first = result.players.remove(0);
        first.steam_id = lower_ratio.to_owned();
        first.name = "Lower displayed ratios".to_owned();
        let mut second = first.clone();
        second.steam_id = higher_ratio.to_owned();
        second.name = "Higher displayed ratios".to_owned();
        if index == 0 {
            first.kills = 100;
            first.deaths = 1;
            first.headshots = 10;
            first.kill_death_ratio = 100.0;
            second.kills = 5;
            second.deaths = 5;
            second.headshots = 5;
            second.kill_death_ratio = 1.0;
        } else {
            first.kills = 0;
            first.deaths = 110;
            first.headshots = 0;
            first.kill_death_ratio = 0.0;
            second.kills = 5;
            second.deaths = 5;
            second.headshots = 0;
            second.kill_death_ratio = 1.0;
        }
        result.players = vec![first, second];
        complete(&storage, id, result).await.expect("complete");
    }
    let query = |sort| PlayerDirectoryQuery {
        search: None,
        page: 1,
        page_size: 1,
        sort,
        direction: PlayerSortDirection::Asc,
    };

    let kd = storage
        .list_players(query(PlayerDirectorySort::Kd))
        .await
        .expect("K/D page");
    let headshots = storage
        .list_players(query(PlayerDirectorySort::Headshots))
        .await
        .expect("headshot-rate page");

    assert_eq!(kd.total, 2);
    assert_eq!(kd.items[0].steam_id, lower_ratio);
    assert_eq!(headshots.total, 2);
    assert_eq!(headshots.items[0].steam_id, lower_ratio);
}

#[tokio::test]
async fn directory_kd_sort_keeps_zero_zero_unknown_after_finite_and_infinite_values() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let mut result = analysis(demo_id);
    let mut unknown = result.players.remove(0);
    unknown.steam_id = "76561198000000001".to_owned();
    unknown.name = "Unknown K/D".to_owned();
    unknown.kills = 0;
    unknown.deaths = 0;
    unknown.kill_death_ratio = 0.0;
    let mut finite = unknown.clone();
    finite.steam_id = "76561198000000002".to_owned();
    finite.name = "Finite K/D".to_owned();
    finite.kills = 1;
    finite.deaths = 2;
    finite.kill_death_ratio = 0.5;
    let mut infinite = unknown.clone();
    infinite.steam_id = "76561198000000003".to_owned();
    infinite.name = "Infinite K/D".to_owned();
    infinite.kills = 1;
    infinite.deaths = 0;
    infinite.kill_death_ratio = 1.0;
    result.players = vec![unknown, finite, infinite];
    complete(&storage, demo_id, result).await.expect("complete");

    let query = |direction| PlayerDirectoryQuery {
        search: None,
        page: 1,
        page_size: 3,
        sort: PlayerDirectorySort::Kd,
        direction,
    };
    let ascending = storage
        .list_players(query(PlayerSortDirection::Asc))
        .await
        .expect("ascending K/D");
    let descending = storage
        .list_players(query(PlayerSortDirection::Desc))
        .await
        .expect("descending K/D");

    assert_eq!(
        ascending
            .items
            .iter()
            .map(|player| player.steam_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "76561198000000002",
            "76561198000000003",
            "76561198000000001",
        ]
    );
    assert_eq!(
        descending
            .items
            .iter()
            .map(|player| player.steam_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "76561198000000003",
            "76561198000000002",
            "76561198000000001",
        ]
    );
}

#[tokio::test]
async fn directory_search_and_sort_use_literal_unicode_keys_across_pages() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let alias_id = "76561198000000001";
    let adjacent_id = "76561198000000002";
    let percent_id = "76561198000000003";
    let underscore_id = "76561198000000004";
    let older_id = Uuid::new_v4();
    let newer_id = Uuid::new_v4();
    let mut older = demo(older_id);
    older.path = format!("C:/matches/{older_id}.dem");
    older.created_at = "2026-08-13T16:51:52Z".parse().unwrap();
    older.updated_at = older.created_at;
    storage.put_demo(older).await.expect("put older");
    let mut old_analysis = analysis(older_id);
    old_analysis.players[0].steam_id = alias_id.to_owned();
    old_analysis.players[0].name = "ÉCLAIR".to_owned();
    complete(&storage, older_id, old_analysis)
        .await
        .expect("complete older");

    let mut newer = demo(newer_id);
    newer.path = format!("C:/matches/{newer_id}.dem");
    newer.created_at = "2026-08-13T16:52:05Z".parse().unwrap();
    newer.updated_at = newer.created_at;
    storage.put_demo(newer).await.expect("put newer");
    let template = analysis(newer_id).players.remove(0);
    let named = [
        (alias_id, "Åcase", "Åteam"),
        (adjacent_id, "äcase", "äteam"),
        (percent_id, "100% literal", "Literal"),
        (underscore_id, "under_score", "Literal"),
    ];
    let mut current = analysis(newer_id);
    current.players = named
        .into_iter()
        .map(|(steam_id, name, team)| PlayerStats {
            steam_id: steam_id.to_owned(),
            name: name.to_owned(),
            team: team.to_owned(),
            ..template.clone()
        })
        .collect();
    complete(&storage, newer_id, current)
        .await
        .expect("complete newer");

    let query = |search: &str, page| PlayerDirectoryQuery {
        search: Some(search.to_owned()),
        page,
        page_size: 1,
        sort: PlayerDirectorySort::Player,
        direction: PlayerSortDirection::Asc,
    };
    let alias = storage
        .list_players(query("éclair", 1))
        .await
        .expect("Unicode alias search");
    assert_eq!(alias.total, 1);
    assert_eq!(alias.items[0].steam_id, alias_id);

    let first = storage
        .list_players(query("case", 1))
        .await
        .expect("first Unicode page");
    let second = storage
        .list_players(query("case", 2))
        .await
        .expect("second Unicode page");
    assert_eq!(first.total, 2);
    assert_eq!(first.items[0].steam_id, adjacent_id);
    assert_eq!(second.items[0].steam_id, alias_id);

    let team_query = |page| PlayerDirectoryQuery {
        search: None,
        page,
        page_size: 1,
        sort: PlayerDirectorySort::Team,
        direction: PlayerSortDirection::Asc,
    };
    let first_team = storage
        .list_players(team_query(3))
        .await
        .expect("first Unicode team page after literal teams");
    let second_team = storage
        .list_players(team_query(4))
        .await
        .expect("second Unicode team page after literal teams");
    assert_eq!(first_team.total, 4);
    assert_eq!(first_team.items[0].steam_id, adjacent_id);
    assert_eq!(second_team.items[0].steam_id, alias_id);

    for (literal, expected) in [("%", percent_id), ("_", underscore_id)] {
        let page = storage
            .list_players(query(literal, 1))
            .await
            .expect("literal search");
        assert_eq!(page.total, 1, "{literal} must not be a SQL wildcard");
        assert_eq!(page.items[0].steam_id, expected);
    }
}

#[tokio::test]
async fn player_responses_bound_recent_aliases_without_narrowing_alias_search() {
    const NAMES: usize = 40;
    let storage = Storage::open_in_memory().await.expect("open storage");
    let base_time = "2026-08-13T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
    for index in 0..NAMES {
        let id = Uuid::new_v4();
        let mut record = demo(id);
        record.created_at = base_time + Duration::seconds(i64::try_from(index).unwrap());
        record.updated_at = record.created_at;
        storage.put_demo(record).await.expect("put alias demo");
        let mut result = analysis(id);
        result.players[0].name = format!("Alias {index:02}");
        complete(&storage, id, result)
            .await
            .expect("complete alias analysis");
    }

    let oldest_alias_search = storage
        .list_players(PlayerDirectoryQuery {
            search: Some("Alias 00".to_owned()),
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::Player,
            direction: PlayerSortDirection::Asc,
        })
        .await
        .expect("oldest alias search");
    let profile = storage
        .get_player(PLAYER_ID.to_owned())
        .await
        .expect("profile")
        .expect("player");

    assert_eq!(oldest_alias_search.total, 1);
    let directory_player = &oldest_alias_search.items[0];
    assert_eq!(directory_player.name, "Alias 39");
    assert_eq!(directory_player.aliases.len(), 32);
    assert_eq!(directory_player.aliases_total, 39);
    assert_eq!(directory_player.aliases.first().unwrap(), "Alias 38");
    assert_eq!(directory_player.aliases.last().unwrap(), "Alias 07");
    assert_eq!(profile.player.aliases, directory_player.aliases);
    assert_eq!(profile.player.aliases_total, directory_player.aliases_total);
}
