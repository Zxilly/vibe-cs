use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, DemoRecord, DemoStatus, MatchAnalysis, PlayerStats,
    ReviewMetadataUpdate, ReviewTagCreate, RoundSummary,
};

use crate::Storage;

const PLAYER_ID: &str = "76561197960690195";

fn demo(id: Uuid) -> DemoRecord {
    let now = Utc::now();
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
        content_sha256: Some("a".repeat(64)),
        file_size: 512,
        created_at: now,
        updated_at: now,
    }
}

fn analysis(demo_id: Uuid) -> MatchAnalysis {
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
            team: "A".to_owned(),
            kills: 9,
            deaths: 14,
            assists: 6,
            headshots: 6,
            damage: 1_638,
            adr: 78.0,
            kill_death_ratio: 9.0 / 14.0,
            score: 20,
        }],
        rounds: vec![RoundSummary {
            number: 13,
            start_tick: 100_000,
            end_tick: 110_004,
            winner: "A".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 7,
            team_b_score: 6,
            events: Vec::new(),
        }],
        highlights: Vec::new(),
    }
}

async fn complete(storage: &Storage, demo_id: Uuid) {
    let current = storage
        .get_demo(demo_id)
        .await
        .expect("read Demo")
        .expect("Demo before completion");
    let fingerprint = AnalysisInputFingerprint {
        sha256: current.content_sha256.expect("Demo fingerprint"),
        size: current.file_size,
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
        .expect("revalidation started");
    storage
        .mark_analysis_projection_started(run_id)
        .await
        .expect("projection started");
    storage
        .complete_analysis_run(run_id, analysis(demo_id), fingerprint)
        .await
        .expect("complete analysis");
}

#[tokio::test]
async fn player_and_source_bound_round_share_the_review_tag_catalog() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    complete(&storage, record.id).await;

    let tag = storage
        .create_review_tag(ReviewTagCreate {
            name: "Retake".to_owned(),
            color: "#2563eb".to_owned(),
        })
        .await
        .expect("create shared review tag");
    let update = ReviewMetadataUpdate {
        comment: "Review utility timing".to_owned(),
        tag_ids: vec![tag.id],
    };

    let player = storage
        .update_player_review_metadata(PLAYER_ID.to_owned(), update.clone())
        .await
        .expect("update player")
        .expect("projected player");
    let round = storage
        .update_round_review_metadata(record.id, 13, update)
        .await
        .expect("update round")
        .expect("current round");

    assert_eq!(player.steam_id, PLAYER_ID);
    assert_eq!(player.tags, vec![tag.clone()]);
    assert_eq!(round.demo_id, record.id);
    assert_eq!(round.source_sha256, "a".repeat(64));
    assert_eq!(round.round, 13);
    assert_eq!(round.tags, vec![tag]);
}

#[tokio::test]
async fn round_review_follows_source_hash_while_player_review_follows_steam64() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let record = demo(Uuid::new_v4());
    storage.put_demo(record.clone()).await.expect("put demo");
    complete(&storage, record.id).await;

    let tag = storage
        .create_review_tag(ReviewTagCreate {
            name: "Major".to_owned(),
            color: "#16a34a".to_owned(),
        })
        .await
        .expect("create tag");
    let update = ReviewMetadataUpdate {
        comment: "Old source review".to_owned(),
        tag_ids: vec![tag.id],
    };
    storage
        .update_player_review_metadata(PLAYER_ID.to_owned(), update.clone())
        .await
        .expect("player update");
    storage
        .update_round_review_metadata(record.id, 13, update)
        .await
        .expect("round update");

    let mut replacement = storage
        .get_demo(record.id)
        .await
        .expect("read current Demo")
        .expect("current Demo");
    replacement.content_sha256 = Some("b".repeat(64));
    replacement.file_size = 640;
    replacement.status = DemoStatus::Discovered;
    replacement.updated_at = Utc::now();
    storage
        .replace_demo_content(replacement)
        .await
        .expect("replace content atomically");
    complete(&storage, record.id).await;

    let round = storage
        .get_round_review_metadata(record.id, 13)
        .await
        .expect("read replacement round")
        .expect("replacement round");
    assert_eq!(round.source_sha256, "b".repeat(64));
    assert_eq!(round.comment, "");
    assert_eq!(round.tags.len(), 0);

    let player = storage
        .get_player_review_metadata(PLAYER_ID.to_owned())
        .await
        .expect("read player metadata")
        .expect("same Steam64");
    assert_eq!(player.comment, "Old source review");
    assert_eq!(player.tags, vec![tag]);
}
