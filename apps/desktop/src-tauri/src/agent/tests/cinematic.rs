use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::{
    HlaeCameraStyle, RoundReplayArtifact, RoundReplayFieldAvailability, RoundReplayFields,
    RoundReplayFrame, RoundReplayMetadata, RoundReplayPlayer,
};

use super::story_input;
use crate::agent::{
    cinematic::{CinematicHighlight, canonical_highlight_id, cinematic_scene_from_replay},
    evidence::series_evidence_analysis,
    story::StoryCameraIntent,
};

fn replay_artifact(frame_count: usize) -> RoundReplayArtifact {
    RoundReplayArtifact {
        dynamic_props: Vec::new(),
        he_detonations: Vec::new(),
        bullet_traces: Vec::new(),
        hurt_events: Vec::new(),
        death_events: Vec::new(),
        grenade_throw_events: Vec::new(),
        metadata: RoundReplayMetadata {
            producer_run_id: Uuid::from_u128(1),
            demo_id: Uuid::from_u128(2),
            input_sha256: "a".repeat(64),
            input_size: 1,
            round: 7,
            start_tick: 100,
            end_tick: 200,
            tick_rate: 64.0,
            sampling_contract_version: 1,
            sample_interval_ticks: 8,
            requested_tick_count: 101,
            accepted_tick_count: u32::try_from(frame_count).expect("bounded frames"),
            event_tick_count: 0,
            freeze_end_tick: None,
            players_per_frame: 1,
            fields: RoundReplayFields {
                pitch: vibe_cs_domain::RoundReplayFieldAvailability::Required,
                position: RoundReplayFieldAvailability::Required,
                yaw: RoundReplayFieldAvailability::Required,
                health: RoundReplayFieldAvailability::Required,
                armor: RoundReplayFieldAvailability::Required,
                life_state: RoundReplayFieldAvailability::Required,
                money: RoundReplayFieldAvailability::Required,
                current_equipment_value: RoundReplayFieldAvailability::Required,
                round_start_equipment_value: RoundReplayFieldAvailability::Required,
                has_helmet: RoundReplayFieldAvailability::Required,
                active_weapon_name: RoundReplayFieldAvailability::Nullable,
            },
        },
        frames: (0..frame_count)
            .map(|index| RoundReplayFrame {
                projectiles: Vec::new(),
                bomb: None,
                weapon_fires: Vec::new(),
                tick: 110 + u64::try_from(index).expect("bounded index") * 10,
                players: vec![RoundReplayPlayer {
                    pitch: 0.0,
                    steam_id: "76561198041683378".to_owned(),
                    name: "NiKo".to_owned(),
                    team: "B".to_owned(),
                    side: "CT".to_owned(),
                    position: [
                        f64::from(u32::try_from(index).expect("bounded index")),
                        2.0,
                        3.0,
                    ],
                    yaw: 90.0,
                    health: 100,
                    armor: 100,
                    life_state: 0,
                    alive: true,
                    money: 1_000,
                    current_equipment_value: 4_000,
                    round_start_equipment_value: 4_000,
                    has_helmet: true,
                    active_weapon_name: Some("ak47".to_owned()),
                    motion: vibe_cs_domain::ReplayMotion::default(),
                }],
            })
            .collect(),
    }
}

#[test]
fn cinematic_context_reports_non_pov_camera_feasibility() {
    let highlight = CinematicHighlight {
        id: "demo:highlight".to_owned(),
        round: 7,
        start_tick: 100,
        end_tick: 180,
        player_id: "76561198041683378".to_owned(),
        engagements: Vec::new(),
    };
    let scene = cinematic_scene_from_replay(&highlight, &replay_artifact(3));

    assert_eq!(
        scene.pointer("/cameraFeasibility/highlightSpatialFrameCount"),
        Some(&json!(3))
    );
    assert_eq!(
        scene.pointer("/cameraFeasibility/nonPovSupportedWithoutWiderHandles"),
        Some(&json!(false))
    );
    assert_eq!(
        scene.pointer("/cameraFeasibility/recommendedCameraStyle"),
        Some(&json!("pov"))
    );
    for count in [3, 4] {
        let recommendation = cinematic_scene_from_replay(&highlight, &replay_artifact(count));
        let camera = &recommendation["cameraFeasibility"];
        let style: HlaeCameraStyle =
            serde_json::from_value(camera["recommendedCameraStyle"].clone()).unwrap();
        let intents: Vec<StoryCameraIntent> =
            serde_json::from_value(camera["recommendedCameraIntents"].clone())
                .expect("recommended style must disclose legal intents");
        assert_ne!(intents.len(), 0);
        for intent in intents {
            let mut input = story_input();
            input.camera_style = style;
            input.camera_intent = intent;
            input
                .validate_camera_design()
                .expect("recommended pair must pass the actual validator");
        }
    }
}

#[test]
fn series_highlight_id_is_canonicalized_before_capture() {
    let demo_id = Uuid::from_u128(42);
    assert_eq!(
        canonical_highlight_id(demo_id, &format!("{demo_id}:7:defuse")),
        "7:defuse"
    );
    assert_eq!(canonical_highlight_id(demo_id, "7:defuse"), "7:defuse");
}

#[test]
fn targeted_series_evidence_filters_before_any_global_highlight_cap() {
    let demo_id = Uuid::from_u128(42);
    let highlights = (0..200)
        .map(|index| {
            json!({
                "id":format!("h-{index}"),
                "player_id":if index >= 190 { "niko" } else { "other" },
                "kind":"one_tap",
                "score":0.9,
                "start_tick":index,
                "captureBounds":{"roundStartTick":index,"roundEndTick":index+10,"playerDeathTick":null},
            })
        })
        .collect::<Vec<_>>();
    let series = vec![(
        demo_id,
        json!({"id":demo_id}),
        json!({
            "map_name":"de_mirage",
            "tick_rate":64.0,
            "duration_seconds":100.0,
            "players":[{"steam_id":"niko","name":"NiKo"},{"steam_id":"other","name":"Other"}],
            "highlights":highlights,
        }),
    )];

    let evidence = series_evidence_analysis(&series);
    let result = vibe_cs_agent::query_demo_evidence(
        &evidence,
        &json!({"playerName":"NiKo","kinds":["one_tap"],"maximumHighlights":64}),
    )
    .expect("targeted raw evidence");

    assert_eq!(result["highlights"].as_array().map(Vec::len), Some(10));
    assert_eq!(result["evidence_query"]["matched_highlight_count"], 10);
    assert!(
        result["highlights"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["captureBounds"]["roundStartTick"] == item["start_tick"])
    );
    assert!(
        result["highlights"]
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item["id"]
                .as_str()
                .is_some_and(|id| id.starts_with(&demo_id.to_string()))))
    );
}
