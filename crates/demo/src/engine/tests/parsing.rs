use std::{
    collections::{BTreeSet, HashMap},
    io::Write as _,
};

use serde_json::json;
use source2_demo::prelude::Parser;
use source2_demo::proto::{CDemoFileInfo, CMsgPlayerInfo};
use uuid::Uuid;
use vibe_cs_domain::EventKind;

use super::raw;
use crate::{
    DemoError, ParseCancellation,
    demoparser_backend::analyze_fast,
    engine::{
        DemoEngineConfig, DemoParserBackend, analyze_blocking, analyze_source2_blocking,
        identities::{normalize_team_side, register_player_info, team_side},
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
        register_player_info(
            &mut identities,
            &CMsgPlayerInfo {
                name: Some(name.to_owned()),
                userid: Some(user_id),
                steamid: Some(steam_id),
                ..CMsgPlayerInfo::default()
            },
        );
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
fn parser_backend_uses_only_current_names_and_requires_an_explicit_cooperative_override() {
    assert_eq!(
        DemoEngineConfig::default().backend,
        DemoParserBackend::Cooperative
    );
    assert_eq!(
        DemoParserBackend::from_environment_value(None),
        DemoParserBackend::Fast
    );
    assert_eq!(
        DemoParserBackend::from_environment_value(Some("unknown")),
        DemoParserBackend::Fast
    );
    assert_eq!(
        DemoParserBackend::from_environment_value(Some(" COOPERATIVE ")),
        DemoParserBackend::Cooperative
    );
    assert_eq!(
        DemoParserBackend::from_environment_value(Some(" FAST ")),
        DemoParserBackend::Fast
    );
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
fn fast_backend_returns_its_own_error_without_retrying_another_parser() {
    let mut demo = tempfile::Builder::new().suffix(".dem").tempfile().unwrap();
    demo.write_all(b"PBDEMS2\0abcdefgh").unwrap();
    let config = DemoEngineConfig {
        backend: DemoParserBackend::Fast,
        ..DemoEngineConfig::default()
    };
    let cancellation = ParseCancellation::default();
    let fast_error = analyze_fast(demo.path(), Uuid::nil(), config, &cancellation)
        .expect_err("incomplete demo must fail in the selected fast parser");
    assert!(matches!(
        fast_error,
        DemoError::Parse(_) | DemoError::MetadataUnavailable(_)
    ));

    let selected_error = analyze_blocking(
        demo.path(),
        Uuid::nil(),
        config,
        &ParseCancellation::default(),
    )
    .expect_err("selected fast parser must report its own failure");

    assert_eq!(selected_error.to_string(), fast_error.to_string());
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

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR pointing at the local Major final demos"]
fn cooperative_parser_persists_authoritative_total_ticks_for_the_real_major_final() {
    let directory = std::path::PathBuf::from(
        std::env::var("VIBE_CS_REAL_DEMO_DIR").expect("VIBE_CS_REAL_DEMO_DIR"),
    );
    for (file, expected_total_ticks) in [
        ("furia-vs-falcons-m1-mirage.dem", 189_316),
        ("furia-vs-falcons-m2-anubis.dem", 211_707),
        ("furia-vs-falcons-m3-inferno.dem", 216_279),
    ] {
        let analysis = analyze_source2_blocking(
            &directory.join(file),
            Uuid::nil(),
            DemoEngineConfig::default(),
            &ParseCancellation::default(),
        )
        .unwrap_or_else(|error| panic!("cooperative parser should parse {file}: {error}"));
        let verified_total_ticks = analysis
            .verified_total_ticks
            .unwrap_or_else(|| panic!("{file} must persist replay_info.playback_ticks"));
        let spectator_slots = analysis
            .players
            .iter()
            .map(|player| {
                player.spectator_slot.unwrap_or_else(|| {
                    panic!(
                        "{file}: {} has no parser-observed spectator slot",
                        player.steam_id
                    )
                })
            })
            .collect::<BTreeSet<_>>();

        assert_eq!(verified_total_ticks, expected_total_ticks, "{file}");
        assert_eq!(analysis.players.len(), 10, "{file}");
        assert_eq!(spectator_slots.len(), 10, "{file}");
        assert!(
            spectator_slots.iter().all(|slot| (1..=64).contains(slot)),
            "{file}"
        );
        assert!(
            u64::from(verified_total_ticks)
                >= analysis
                    .rounds
                    .last()
                    .expect("last competitive round")
                    .end_tick,
            "{file}"
        );
    }
}
