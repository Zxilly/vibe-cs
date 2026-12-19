use std::{collections::HashMap, io::Write as _};

use serde_json::json;
use source2_demo::prelude::Parser;
use source2_demo::proto::CDemoFileInfo;
use uuid::Uuid;
use vibe_cs_domain::EventKind;

use super::{insert_player, raw};
use crate::{
    DemoError, ParseCancellation,
    demoparser_backend::analyze_fast,
    engine::{
        DemoEngineConfig,
        identities::{normalize_team_side, team_side},
        timeline_event, verified_replay_metadata,
    },
};

#[test]
fn position_requires_complete_finite_coordinates() {
    let identities = HashMap::new();
    let positioned = timeline_event(
        &raw(
            128,
            "hegrenade_detonate",
            &json!({"userid": 7, "x": 1.0, "y": 2.0, "z": 3.0}),
        ),
        EventKind::Grenade,
        64.0,
        &identities,
    );
    let partial = timeline_event(
        &raw(
            129,
            "hegrenade_detonate",
            &json!({"userid": 7, "x": 1.0, "y": 2.0}),
        ),
        EventKind::Grenade,
        64.0,
        &identities,
    );

    assert_eq!(positioned.tick, 128);
    assert!((positioned.seconds - 2.0).abs() < f64::EPSILON);
    assert_eq!(positioned.position, Some([1.0, 2.0, 3.0]));
    assert_eq!(partial.position, None);
}

#[test]
fn purchase_preserves_the_vendored_item_name_as_event_evidence() {
    let identities = HashMap::new();
    let purchase = timeline_event(
        &raw(
            128,
            "item_purchase",
            &json!({
                "steamid": "76561198000000007",
                "item_name": "weapon_ak47",
                "user_X": 1.0,
                "user_Y": 2.0,
                "user_Z": 3.0,
                "x": 1.0,
                "y": 2.0,
                "z": 3.0
            }),
        ),
        EventKind::Purchase,
        64.0,
        &identities,
    );

    assert_eq!(purchase.weapon.as_deref(), Some("weapon_ak47"));
    assert_eq!(purchase.position, Some([1.0, 2.0, 3.0]));
}

#[test]
fn blind_event_preserves_thrower_target_and_duration() {
    let mut identities = HashMap::new();
    for (user_id, steam_id, name) in [
        (7, 76_561_198_000_000_007, "Thrower"),
        (8, 76_561_198_000_000_008, "Target"),
    ] {
        insert_player(&mut identities, user_id, steam_id, name, None, false);
    }
    let event = timeline_event(
        &raw(
            160,
            "player_blind",
            &json!({"attacker": 7, "userid": 8, "blind_duration": 2.5}),
        ),
        EventKind::Grenade,
        64.0,
        &identities,
    );

    assert_eq!(event.actor.as_deref(), Some("76561198000000007"));
    assert_eq!(event.target.as_deref(), Some("76561198000000008"));
    assert_eq!(event.detail["blind_duration"], json!(2.5));
}

#[test]
fn team_aliases_normalize_to_consistent_side_labels() {
    assert_eq!(team_side(2), Some("T"));
    assert_eq!(team_side(3), Some("CT"));
    assert_eq!(team_side(1), None);
    assert_eq!(normalize_team_side("TERRORIST"), Some("T"));
    assert_eq!(normalize_team_side("counter-terrorist"), Some("CT"));
    assert_eq!(normalize_team_side("spectator"), None);
}

#[test]
fn replay_metadata_keeps_header_ticks_instead_of_reconstructing_them_from_time() {
    let replay_info = CDemoFileInfo {
        playback_ticks: Some(7_681),
        playback_time: Some(120.0),
        ..CDemoFileInfo::default()
    };

    let (verified_total_ticks, duration_seconds, tick_rate) =
        verified_replay_metadata(&replay_info).expect("valid replay metadata");

    assert_eq!(verified_total_ticks, 7_681);
    assert!((duration_seconds - 120.0).abs() < f64::EPSILON);
    assert!((tick_rate - (7_681.0 / 120.0)).abs() < f64::EPSILON);
}

#[test]
fn fast_backend_returns_its_own_error_on_incomplete_demo() {
    let mut demo = tempfile::Builder::new().suffix(".dem").tempfile().unwrap();
    demo.write_all(b"PBDEMS2\0abcdefgh").unwrap();
    let config = DemoEngineConfig::default();
    let cancellation = ParseCancellation::default();
    let fast_error = analyze_fast(demo.path(), Uuid::nil(), config, &cancellation)
        .expect_err("incomplete demo must fail in the parser");
    assert!(matches!(
        fast_error,
        DemoError::Parse(_) | DemoError::MetadataUnavailable(_)
    ));
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR pointing at the local Major final demos"]
fn real_major_replay_headers_report_authoritative_total_ticks() {
    let directory = std::path::PathBuf::from(
        std::env::var("VIBE_CS_REAL_DEMO_DIR").expect("VIBE_CS_REAL_DEMO_DIR"),
    );
    for (file, expected_total_ticks) in [
        ("furia-vs-falcons-m1-mirage.dem", 189_316),
        ("furia-vs-falcons-m2-anubis.dem", 211_707),
        ("furia-vs-falcons-m3-inferno.dem", 216_279),
    ] {
        let bytes = std::fs::read(directory.join(file)).expect("read real demo");
        let parser = Parser::new(&bytes).expect("read authoritative replay header");
        let playback_ticks = parser.replay_info().playback_ticks();
        assert_eq!(playback_ticks, expected_total_ticks, "{file}");
    }
}
