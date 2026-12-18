mod directory;
mod projection_integrity;
mod scale_and_lifecycle;

use chrono::{TimeZone as _, Utc};
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, DemoRecord, DemoStatus, EventKind, MatchAnalysis, PlayerStats,
    RoundSummary, TimelineEvent,
};

use super::{
    PlayerAggregateStats, PlayerHeatmapKind, PlayerHeatmapQuery, PlayerMapQuery, PlayerMatchQuery,
    ProjectedPlayerMap, ProjectedPlayerMatch,
};
use crate::Storage;

pub(super) const PLAYER_ID: &str = "76561197960690195";

pub(super) fn demo(id: Uuid) -> DemoRecord {
    let id_hex = id.simple().to_string();
    let cataloged_at = Utc
        .with_ymd_and_hms(2026, 8, 13, 16, 51, 52)
        .single()
        .expect("cataloged time");
    DemoRecord {
        id,
        path: format!("C:/matches/{id}.dem"),
        file_name: format!("{id}.dem"),
        display_name: "M1 Mirage".to_owned(),
        source: "local".to_owned(),
        status: DemoStatus::Discovered,
        map_name: None,
        match_date: None,
        duration_seconds: None,
        total_rounds: None,
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: Vec::new(),
        remark: String::new(),
        content_sha256: Some(format!("{id_hex}{id_hex}")),
        file_size: 512,
        created_at: cataloged_at,
        updated_at: cataloged_at,
    }
}

pub(super) fn analysis(demo_id: Uuid) -> MatchAnalysis {
    MatchAnalysis {
        demo_id,
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 90.0,
        verified_total_ticks: Some(5_760),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: vec![PlayerStats {
            steam_id: PLAYER_ID.to_owned(),
            spectator_slot: Some(1),
            name: "FalleN".to_owned(),
            team: "FURIA".to_owned(),
            kills: 9,
            deaths: 14,
            assists: 6,
            headshots: 6,
            damage: 1_638,
            adr: 78.0,
            kill_death_ratio: 9.0 / 14.0,
            score: 20,
        }],
        rounds: Vec::new(),
        highlights: Vec::new(),
    }
}

pub(super) async fn complete(
    storage: &Storage,
    demo_id: Uuid,
    analysis: MatchAnalysis,
) -> crate::Result<()> {
    let record = storage
        .get_demo(demo_id)
        .await?
        .expect("demo before completion");
    let fingerprint = AnalysisInputFingerprint {
        sha256: record.content_sha256.expect("demo content fingerprint"),
        size: record.file_size,
    };
    let run_id = storage
        .start_analysis_run(demo_id)
        .await
        .expect("start")
        .run
        .id;
    storage
        .bind_analysis_run_input(run_id, fingerprint.clone())
        .await
        .expect("bind");
    storage
        .mark_analysis_parser_started(run_id)
        .await
        .expect("parser started");
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await
        .expect("input revalidation started");
    storage
        .mark_analysis_projection_started(run_id)
        .await
        .expect("projection started");
    storage
        .complete_analysis_run(run_id, analysis, fingerprint)
        .await?;
    Ok(())
}

pub(super) fn explain_plan<P: rusqlite::Params>(
    connection: &rusqlite::Connection,
    sql: &str,
    values: P,
) -> crate::Result<Vec<String>> {
    let explained = format!("EXPLAIN QUERY PLAN {sql}");
    let mut statement = connection.prepare(&explained)?;
    Ok(statement
        .query_map(values, |row| row.get::<_, String>(3))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

#[tokio::test]
async fn completed_analysis_publishes_nullable_match_truth_and_catalog_time() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    complete(&storage, record.id, analysis(record.id))
        .await
        .expect("complete");

    let page = storage
        .list_player_matches(PlayerMatchQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("list projected matches");

    assert_eq!(page.total, 1);
    assert_eq!(page.coverage.projected_demos, 1);
    assert_eq!(page.coverage.total_analyses, 1);
    assert!(page.coverage.projection_complete);
    assert_eq!(
        page.items,
        vec![ProjectedPlayerMatch {
            demo_id: record.id,
            demo_name: "M1 Mirage".to_owned(),
            map_name: Some("de_mirage".to_owned()),
            match_date: None,
            cataloged_at: record.created_at,
            team: Some("FURIA".to_owned()),
            kills: 9,
            deaths: 14,
            assists: 6,
            headshots: 6,
            damage: 1_638,
            adr: Some(78.0),
            kill_death_ratio: Some(9.0 / 14.0),
        }]
    );
}

#[tokio::test]
async fn completed_analyses_publish_exact_per_map_player_aggregates() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    for (map_name, kills, deaths, assists, headshots, damage, adr, kd) in [
        ("de_mirage", 9, 14, 6, 6, 1_638, 78.0, 9.0 / 14.0),
        ("de_mirage", 18, 10, 4, 9, 2_100, 100.0, 1.8),
        ("de_anubis", 12, 12, 5, 4, 1_700, 81.0, 1.0),
    ] {
        let record = demo(Uuid::new_v4());
        storage.put_demo(record.clone()).await.expect("put demo");
        let mut result = analysis(record.id);
        result.map_name = map_name.to_owned();
        let player = &mut result.players[0];
        player.kills = kills;
        player.deaths = deaths;
        player.assists = assists;
        player.headshots = headshots;
        player.damage = damage;
        player.adr = adr;
        player.kill_death_ratio = kd;
        complete(&storage, record.id, result)
            .await
            .expect("complete analysis");
    }

    let page = storage
        .list_player_maps(PlayerMapQuery {
            steam_id: PLAYER_ID.to_owned(),
            page: 1,
            page_size: 20,
        })
        .await
        .expect("list map aggregates");

    assert_eq!(page.total, 2);
    assert_eq!(page.coverage.projected_demos, 3);
    assert_eq!(page.coverage.total_analyses, 3);
    assert!(page.coverage.projection_complete);
    assert_eq!(
        page.items,
        vec![
            ProjectedPlayerMap {
                map_name: Some("de_mirage".to_owned()),
                stats: PlayerAggregateStats {
                    matches: 2,
                    kills: 27,
                    deaths: 24,
                    assists: 10,
                    headshots: 15,
                    damage: 3_738,
                    average_adr: Some(89.0),
                    average_kill_death_ratio: Some(f64::midpoint(9.0 / 14.0, 1.8)),
                },
            },
            ProjectedPlayerMap {
                map_name: Some("de_anubis".to_owned()),
                stats: PlayerAggregateStats {
                    matches: 1,
                    kills: 12,
                    deaths: 12,
                    assists: 5,
                    headshots: 4,
                    damage: 1_700,
                    average_adr: Some(81.0),
                    average_kill_death_ratio: Some(1.0),
                },
            },
        ]
    );
}

#[tokio::test]
async fn player_heatmap_aggregates_exact_kill_and_death_coordinates_across_matching_maps() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    for (map_name, event_id, player_is_actor, x) in [
        ("de_mirage", "kill-one", true, 100.0),
        ("de_mirage", "death-two", false, 200.0),
        ("de_anubis", "other-map", true, 300.0),
    ] {
        let record = demo(Uuid::new_v4());
        storage.put_demo(record.clone()).await.expect("put demo");
        let mut result = analysis(record.id);
        result.map_name = map_name.to_owned();
        result.rounds = vec![RoundSummary {
            number: 7,
            start_tick: 400,
            end_tick: 800,
            winner: "A".to_owned(),
            reason: "target_saved".to_owned(),
            team_a_score: 4,
            team_b_score: 3,
            events: vec![TimelineEvent {
                id: event_id.to_owned(),
                tick: 640,
                seconds: 10.0,
                kind: EventKind::Kill,
                actor: Some(
                    if player_is_actor {
                        PLAYER_ID
                    } else {
                        "76561198000000002"
                    }
                    .to_owned(),
                ),
                target: Some(
                    if player_is_actor {
                        "76561198000000002"
                    } else {
                        PLAYER_ID
                    }
                    .to_owned(),
                ),
                weapon: Some("ak47".to_owned()),
                headshot: false,
                penetrated: false,
                position: Some([x, x + 1.0, 64.0]),
                detail: serde_json::json!({
                    "attacker_X": x + 10.0,
                    "attacker_Y": x + 11.0,
                    "attacker_Z": 320.0,
                    "user_X": x,
                    "user_Y": x + 1.0,
                    "user_Z": 64.0
                }),
            }],
        }];
        complete(&storage, record.id, result)
            .await
            .expect("complete analysis");
    }

    let heatmap = storage
        .player_heatmap(PlayerHeatmapQuery {
            steam_id: PLAYER_ID.to_owned(),
            map_name: "de_mirage".to_owned(),
            kind: PlayerHeatmapKind::All,
        })
        .await
        .expect("cross-match heatmap");

    assert_eq!(heatmap.steam_id, PLAYER_ID);
    assert_eq!(heatmap.map_name, "de_mirage");
    assert_eq!(heatmap.total, 2);
    assert!(heatmap.complete);
    assert_eq!(heatmap.coverage.projected_demos, 3);
    assert!(heatmap.coverage.projection_complete);
    assert_eq!(heatmap.points[0].kind, PlayerHeatmapKind::Kills);
    assert_eq!((heatmap.points[0].x, heatmap.points[0].y), (110.0, 111.0));
    assert_eq!(heatmap.points[1].kind, PlayerHeatmapKind::Deaths);
    assert_eq!((heatmap.points[1].x, heatmap.points[1].y), (200.0, 201.0));
    assert!(
        heatmap
            .points
            .iter()
            .all(|point| point.round == 7 && point.tick == 640)
    );
    assert!(
        heatmap
            .points
            .iter()
            .all(|point| point.evidence_id.contains("/event:"))
    );
}
