use chrono::{DateTime, Utc};
use uuid::Uuid;
use vibe_cs_domain::DemoStatus;

use super::super::{
    PlayerDirectoryQuery, PlayerDirectorySort, PlayerMatchQuery, PlayerSortDirection,
};
use super::{PLAYER_ID, analysis, complete, demo};
use crate::Storage;

#[tokio::test]
async fn duplicate_valid_steam_id_fails_the_completion_transaction_closed() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    let mut result = analysis(record.id);
    let mut duplicate = result.players[0].clone();
    duplicate.name = "duplicate identity".to_owned();
    result.players.push(duplicate);

    let error = complete(&storage, record.id, result)
        .await
        .expect_err("duplicate valid Steam64 must fail closed");

    assert!(
        error
            .to_string()
            .contains("duplicate valid Steam64 identity"),
        "unexpected error: {error}"
    );
    assert!(storage.get_analysis(record.id).await.unwrap().is_none());
    assert_eq!(
        storage.get_demo(record.id).await.unwrap().unwrap().status,
        DemoStatus::Analyzing
    );
    let page = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("projection remains unpublished");
    assert_eq!(page.total, 0);
    assert_eq!(page.coverage.projected_demos, 0);
    assert_eq!(page.coverage.total_analyses, 0);
    assert!(page.coverage.projection_complete);
}

#[tokio::test]
async fn malformed_required_player_metrics_fail_the_completion_transaction_closed() {
    for (adr, kill_death_ratio) in [
        (f64::NAN, 1.0),
        (-0.01, 1.0),
        (78.0, f64::INFINITY),
        (78.0, -0.01),
    ] {
        let storage = Storage::open_in_memory().await.expect("open storage");
        let record = demo(Uuid::new_v4());
        storage.put_demo(record.clone()).await.expect("put demo");
        let mut result = analysis(record.id);
        result.players[0].adr = adr;
        result.players[0].kill_death_ratio = kill_death_ratio;

        let error = complete(&storage, record.id, result)
            .await
            .expect_err("malformed required player metrics must fail closed");

        assert!(
            matches!(error, crate::StorageError::PlayerProjection(_)),
            "unexpected error: {error}"
        );
        assert!(storage.get_analysis(record.id).await.unwrap().is_none());
        assert_eq!(
            storage.get_demo(record.id).await.unwrap().unwrap().status,
            DemoStatus::Analyzing
        );
        let page = storage
            .list_player_matches(PlayerMatchQuery {
                steam_id: PLAYER_ID.to_owned(),
                page: 1,
                page_size: 20,
            })
            .await
            .expect("projection remains unpublished");
        assert_eq!(page.total, 0);
        assert_eq!(page.coverage.projected_demos, 0);
        assert_eq!(page.coverage.total_analyses, 0);
        assert!(page.coverage.projection_complete);
    }
}

#[tokio::test]
async fn zero_valid_players_still_records_a_complete_projection() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    let mut result = analysis(record.id);
    result.players[0].steam_id = "BOT".to_owned();

    complete(&storage, record.id, result)
        .await
        .expect("invalid identities are excluded, not published");

    let page = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("read coverage");
    assert_eq!(page.items.len(), 0);
    assert_eq!(page.total, 0);
    assert_eq!(page.coverage.projected_demos, 1);
    assert_eq!(page.coverage.total_analyses, 1);
    assert!(page.coverage.projection_complete);
}

#[tokio::test]
async fn stale_projection_state_is_incomplete_and_hidden_from_the_directory() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    complete(&storage, record.id, analysis(record.id))
        .await
        .expect("complete");
    storage
        .run(move |connection| {
            connection.execute(
                "UPDATE player_match_projection_state \
                 SET analysis_updated_at = '2000-01-01T00:00:00Z' \
                 WHERE demo_id = ?1",
                [record.id.to_string()],
            )?;
            Ok(())
        })
        .await
        .expect("tamper projection state");

    let page = storage
        .list_players(PlayerDirectoryQuery {
            search: None,
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::Player,
            direction: PlayerSortDirection::Asc,
        })
        .await
        .expect("directory");
    let profile = storage
        .get_player(PLAYER_ID.to_owned())
        .await
        .expect("profile");
    let matches = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("matches");
    let comparison = storage
        .get_players([PLAYER_ID.to_owned(), PLAYER_ID.to_owned()])
        .await
        .expect("comparison");

    assert_eq!(page.coverage.projected_demos, 0);
    assert_eq!(page.coverage.total_analyses, 1);
    assert!(!page.coverage.projection_complete);
    assert_eq!(page.total, 0);
    assert_eq!(page.items.len(), 0);
    assert!(profile.is_none());
    assert_eq!(matches.total, 0);
    assert_eq!(matches.coverage, page.coverage);
    assert_eq!(comparison.players, [None, None]);
    assert_eq!(comparison.coverage, page.coverage);
}

#[tokio::test]
async fn projection_with_missing_items_is_incomplete_and_hidden_from_the_directory() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    complete(&storage, record.id, analysis(record.id))
        .await
        .expect("complete");
    storage
        .run(move |connection| {
            connection.execute(
                "DELETE FROM player_match_items WHERE demo_id = ?1",
                [record.id.to_string()],
            )?;
            Ok(())
        })
        .await
        .expect("delete projected item");

    let page = storage
        .list_players(PlayerDirectoryQuery {
            search: None,
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::Player,
            direction: PlayerSortDirection::Asc,
        })
        .await
        .expect("directory");
    let profile = storage
        .get_player(PLAYER_ID.to_owned())
        .await
        .expect("profile");
    let matches = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("matches");
    let comparison = storage
        .get_players([PLAYER_ID.to_owned(), PLAYER_ID.to_owned()])
        .await
        .expect("comparison");

    assert_eq!(page.coverage.projected_demos, 0);
    assert_eq!(page.coverage.total_analyses, 1);
    assert!(!page.coverage.projection_complete);
    assert_eq!(page.total, 0);
    assert_eq!(page.items.len(), 0);
    assert!(profile.is_none());
    assert_eq!(matches.total, 0);
    assert_eq!(matches.coverage, page.coverage);
    assert_eq!(comparison.players, [None, None]);
    assert_eq!(comparison.coverage, page.coverage);
}

#[tokio::test]
async fn all_public_player_reads_hide_stale_projection_rows() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let valid_id = Uuid::new_v4();
    let stale_id = Uuid::new_v4();
    let mut valid_demo = demo(valid_id);
    valid_demo.created_at = "2026-08-13T16:51:52Z".parse().unwrap();
    valid_demo.updated_at = valid_demo.created_at;
    valid_demo.display_name = "Valid match".to_owned();
    let mut stale_demo = demo(stale_id);
    stale_demo.created_at = "2026-08-13T16:52:05Z".parse().unwrap();
    stale_demo.updated_at = stale_demo.created_at;
    stale_demo.path = format!("C:/matches/{stale_id}.dem");
    stale_demo.display_name = "Stale match".to_owned();
    stale_demo.content_sha256 = Some("b".repeat(64));
    storage.put_demo(valid_demo).await.expect("put valid demo");
    storage.put_demo(stale_demo).await.expect("put stale demo");
    let mut valid_analysis = analysis(valid_id);
    valid_analysis.players[0].name = "Valid FalleN".to_owned();
    complete(&storage, valid_id, valid_analysis)
        .await
        .expect("complete valid");
    let mut stale_analysis = analysis(stale_id);
    stale_analysis.players[0].name = "Stale FalleN".to_owned();
    complete(&storage, stale_id, stale_analysis)
        .await
        .expect("complete stale");
    storage
        .run(move |connection| {
            connection.execute(
                "UPDATE player_match_projection_state \
                 SET analysis_updated_at = '2000-01-01T00:00:00Z' \
                 WHERE demo_id = ?1",
                [stale_id.to_string()],
            )?;
            Ok(())
        })
        .await
        .expect("tamper stale projection state");

    let directory = storage
        .list_players(PlayerDirectoryQuery {
            search: None,
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::Player,
            direction: PlayerSortDirection::Asc,
        })
        .await
        .expect("directory");
    let profile = storage
        .get_player(PLAYER_ID.to_owned())
        .await
        .expect("profile")
        .expect("valid projected player");
    let matches = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("matches");
    let comparison = storage
        .get_players([PLAYER_ID.to_owned(), PLAYER_ID.to_owned()])
        .await
        .expect("comparison");
    let stale_alias = storage
        .list_players(PlayerDirectoryQuery {
            search: Some("Stale FalleN".to_owned()),
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::Player,
            direction: PlayerSortDirection::Asc,
        })
        .await
        .expect("stale alias search");

    assert_eq!(directory.coverage.projected_demos, 1);
    assert_eq!(directory.coverage.total_analyses, 2);
    assert!(!directory.coverage.projection_complete);
    assert_eq!(directory.items[0].name, "Valid FalleN");
    assert_eq!(directory.items[0].aliases.len(), 0);
    assert_eq!(directory.items[0].stats.matches, 1);
    assert_eq!(profile.player.name, "Valid FalleN");
    assert_eq!(profile.player.aliases.len(), 0);
    assert_eq!(profile.player.stats.matches, 1);
    assert_eq!(matches.total, 1);
    assert_eq!(matches.items[0].demo_id, valid_id);
    assert_eq!(comparison.players[0].as_ref().unwrap().name, "Valid FalleN");
    assert_eq!(comparison.players[1].as_ref().unwrap().stats.matches, 1);
    assert_eq!(stale_alias.total, 0);
    assert_eq!(stale_alias.items.len(), 0);
}

#[tokio::test]
async fn directory_aggregates_real_m1_m2_m3_without_inventing_match_dates() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let fixtures = [
        (
            "ee98d419-cf81-4a3a-831f-e0e19882d3b0",
            "M1 Mirage",
            "2026-08-13T16:51:52.817524300Z",
            "de_mirage",
            (9, 14, 6, 6, 1_638, 78.0, 9.0 / 14.0),
        ),
        (
            "70330609-4b7a-44d3-9c03-47336e5e578c",
            "M2 Anubis",
            "2026-08-13T16:51:58.999300400Z",
            "de_anubis",
            (18, 15, 4, 10, 2_550, 121.428_571, 1.2),
        ),
        (
            "c4d1caa5-3d4c-4e71-9df1-3716334ed887",
            "M3 Inferno",
            "2026-08-13T16:52:05.501077Z",
            "de_inferno",
            (10, 15, 7, 5, 1_427, 67.952_381, 10.0 / 15.0),
        ),
    ];
    for (id, display_name, cataloged_at, map_name, stats) in fixtures {
        let id = Uuid::parse_str(id).expect("fixture demo id");
        let cataloged_at = cataloged_at
            .parse::<DateTime<Utc>>()
            .expect("fixture catalog time");
        let mut record = demo(id);
        record.path = format!("C:/matches/{id}.dem");
        record.file_name = format!("{id}.dem");
        record.display_name = display_name.to_owned();
        record.created_at = cataloged_at;
        record.updated_at = cataloged_at;
        storage.put_demo(record).await.expect("put demo");
        let mut result = analysis(id);
        result.map_name = map_name.to_owned();
        let player = &mut result.players[0];
        (
            player.kills,
            player.deaths,
            player.assists,
            player.headshots,
            player.damage,
            player.adr,
            player.kill_death_ratio,
        ) = stats;
        complete(&storage, id, result).await.expect("complete");
    }

    let page = storage
        .list_players(PlayerDirectoryQuery {
            search: Some("FalleN".to_owned()),
            page: 1,
            page_size: 20,
            sort: PlayerDirectorySort::LastMatch,
            direction: PlayerSortDirection::Desc,
        })
        .await
        .expect("directory page");

    assert_eq!(page.total, 1);
    assert_eq!(page.coverage.projected_demos, 3);
    assert_eq!(page.coverage.total_analyses, 3);
    assert!(page.coverage.projection_complete);
    let player = page.items.first().expect("FalleN directory row");
    assert_eq!(player.steam_id, PLAYER_ID);
    assert_eq!(player.name, "FalleN");
    assert_eq!(player.aliases.len(), 0);
    assert_eq!(player.last_team.as_deref(), Some("FURIA"));
    assert_eq!(player.last_match_date, None);
    assert_eq!(
        player.last_cataloged_at,
        "2026-08-13T16:52:05.501077Z"
            .parse::<DateTime<Utc>>()
            .unwrap()
    );
    assert_eq!(player.stats.matches, 3);
    assert_eq!(player.stats.kills, 37);
    assert_eq!(player.stats.deaths, 44);
    assert_eq!(player.stats.assists, 17);
    assert_eq!(player.stats.headshots, 21);
    assert_eq!(player.stats.damage, 5_615);
    assert!(
        (player.stats.average_adr.unwrap() - 89.126_984).abs() < 0.000_001,
        "unexpected average ADR: {:?}",
        player.stats.average_adr
    );
    assert!(
        (player.stats.average_kill_death_ratio.unwrap() - 0.836_507_936_5).abs() < 0.000_000_001,
        "unexpected average K/D: {:?}",
        player.stats.average_kill_death_ratio
    );

    let first_matches = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 2,
        })
        .await
        .expect("first M1/M2/M3 match page");
    let second_matches = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 2,
            page_size: 2,
        })
        .await
        .expect("second M1/M2/M3 match page");
    assert_eq!(first_matches.total, 3);
    assert_eq!(first_matches.steam_id, PLAYER_ID);
    assert_eq!(
        first_matches
            .items
            .iter()
            .map(|item| item.demo_name.as_str())
            .collect::<Vec<_>>(),
        vec!["M3 Inferno", "M2 Anubis"]
    );
    assert!(
        first_matches
            .items
            .iter()
            .all(|item| item.match_date.is_none())
    );
    assert_eq!(second_matches.items[0].demo_name, "M1 Mirage");
    assert!(second_matches.items[0].match_date.is_none());
}
