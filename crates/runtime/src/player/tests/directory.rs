use std::sync::atomic::Ordering;

use chrono::{Duration, Utc};
use tempfile::TempDir;
use vibe_cs_application::{
    PlayerDirectoryQuery, PlayerDirectorySort, PlayerDirectorySortDirection, PlayerHeatmapKind,
    PlayerHeatmapQuery, PlayerMatchQuery, PlayerPort, SteamProfileState,
};
use vibe_cs_domain::{
    DomainError, EventKind, MatchAnalysis, PlayerStats, RoundSummary, TimelineEvent,
};

use super::{
    PLAYER_ID, RuntimePlayerPort, fixture, persist_completed_analysis, put_match, put_player_match,
};

#[tokio::test]
async fn local_directory_aggregates_stable_ids_and_player_matches() {
    let (port, backend, _temporary) = fixture(false).await;
    let page = port
        .list(PlayerDirectoryQuery {
            search: Some("old name".to_owned()),
            page: Some(1),
            page_size: Some(10),
            sort: PlayerDirectorySort::LastMatch,
            direction: PlayerDirectorySortDirection::Desc,
        })
        .await
        .expect("directory");

    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].aliases_total, 1);
    assert_eq!(page.coverage.projected_demos, 2);
    assert_eq!(page.coverage.total_analyses, 2);
    assert!(page.coverage.projection_complete);
    assert_eq!(page.items[0].name, "New Name");
    assert_eq!(page.items[0].stats.matches, 2);
    assert_eq!(page.items[0].stats.kills, 30);
    assert_eq!(page.items[0].steam.state, SteamProfileState::NotConfigured);
    assert_eq!(backend.summary_calls.load(Ordering::SeqCst), 0);
    let profile = port.get(PLAYER_ID.to_owned()).await.expect("profile");
    assert_eq!(profile.player.stats.matches, 2);
    let matches = port
        .matches(
            PLAYER_ID.to_owned(),
            PlayerMatchQuery {
                page: 1,
                page_size: 20,
            },
        )
        .await
        .expect("matches");
    assert_eq!(matches.items.len(), 2);
    assert!(matches.items[0].match_date > matches.items[1].match_date);
}

#[tokio::test]
async fn exact_player_heatmap_returns_source_bound_evidence_links() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let demo_id = put_player_match(&storage, Utc::now(), PLAYER_ID, "FalleN", 1).await;
    storage
        .delete_analysis(demo_id)
        .await
        .expect("replace fixture analysis");
    let mut replacement = MatchAnalysis {
        demo_id,
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 60.0,
        verified_total_ticks: Some(1_000),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: vec![PlayerStats {
            steam_id: PLAYER_ID.to_owned(),
            spectator_slot: None,
            name: "FalleN".to_owned(),
            team: "A".to_owned(),
            kills: 1,
            deaths: 0,
            assists: 0,
            headshots: 1,
            damage: 100,
            adr: 100.0,
            kill_death_ratio: 1.0,
            score: 1,
        }],
        rounds: vec![RoundSummary {
            number: 7,
            start_tick: 600,
            end_tick: 700,
            winner: "A".to_owned(),
            reason: "target_saved".to_owned(),
            team_a_score: 4,
            team_b_score: 3,
            events: vec![TimelineEvent {
                id: "kill-640".to_owned(),
                tick: 640,
                seconds: 10.0,
                kind: EventKind::Kill,
                actor: Some(PLAYER_ID.to_owned()),
                target: Some("76561198000000002".to_owned()),
                weapon: Some("ak47".to_owned()),
                headshot: true,
                penetrated: false,
                position: Some([20.0, 30.0, 40.0]),
                detail: serde_json::json!({
                    "attacker_X": 100.0,
                    "attacker_Y": 200.0,
                    "attacker_Z": 300.0,
                    "user_X": 20.0,
                    "user_Y": 30.0,
                    "user_Z": 40.0
                }),
            }],
        }],
        highlights: Vec::new(),
    };
    replacement.normalize_team_continuity();
    persist_completed_analysis(&storage, replacement)
        .await
        .expect("replacement analysis");
    let temporary = TempDir::new().expect("temp dir");
    let port = RuntimePlayerPort::new(storage, temporary.path().join("avatar-cache"));

    let heatmap = port
        .heatmap(
            PLAYER_ID.to_owned(),
            PlayerHeatmapQuery {
                map: "de_mirage".to_owned(),
                kind: PlayerHeatmapKind::All,
            },
        )
        .await
        .expect("player heatmap");

    assert_eq!(heatmap.points.len(), 1);
    assert_eq!(heatmap.points[0].kind, PlayerHeatmapKind::Kills);
    assert!(heatmap.points[0].analysis_href.contains("tab=rounds"));
    assert!(heatmap.points[0].analysis_href.contains("evidence=demo%3A"));
    assert!(heatmap.points[0].replay_href.contains("tab=replay"));
    assert!(heatmap.coverage.projection_complete);
}

#[tokio::test]
async fn player_matches_page_is_windowed_by_the_complete_projection() {
    let (port, _, _temporary) = fixture(false).await;
    let newest = Utc::now();
    for index in 0..23 {
        put_match(
            &port.storage,
            newest - Duration::minutes(i64::from(index)),
            "Current Name",
            30 + index,
        )
        .await;
    }

    let page = port
        .matches(
            PLAYER_ID.to_owned(),
            PlayerMatchQuery {
                page: 2,
                page_size: 20,
            },
        )
        .await
        .expect("second player match page");

    assert_eq!(page.total, 25);
    assert_eq!(page.steam_id, PLAYER_ID);
    assert_eq!(page.page, 2);
    assert_eq!(page.page_size, 20);
    assert_eq!(page.items.len(), 5);
    assert_eq!(
        page.items.iter().map(|item| item.kills).collect::<Vec<_>>(),
        vec![50, 51, 52, 20, 10]
    );
    assert_eq!(page.coverage.projected_demos, 25);
    assert_eq!(page.coverage.total_analyses, 25);
    assert!(page.coverage.projection_complete);
}

#[tokio::test]
async fn player_matches_reject_invalid_input_and_a_projection_missing_player() {
    let (port, _, _temporary) = fixture(false).await;
    let query = || PlayerMatchQuery {
        page: 1,
        page_size: 20,
    };

    assert!(matches!(
        port.matches("not-a-steam-id".to_owned(), query()).await,
        Err(DomainError::InvalidInput(_))
    ));
    assert!(matches!(
        port.matches(
            PLAYER_ID.to_owned(),
            PlayerMatchQuery {
                page: 0,
                page_size: 20,
            },
        )
        .await,
        Err(DomainError::InvalidInput(_))
    ));
    assert!(matches!(
        port.matches("76561198000000999".to_owned(), query()).await,
        Err(DomainError::NotFound(resource)) if resource == "player"
    ));
}
