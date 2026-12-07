use std::collections::BTreeMap;

use ahash::AHashMap;
use demoparser::{
    first_pass::prop_controller::TICK_ID,
    second_pass::{
        game_events::{EventField, GameEvent},
        parser_settings::PlayerEndMetaData,
        variants::{PropColumn, VarVec, Variant},
    },
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    analyze_fast, collect_player_identities, convert_event,
    events::{canonical_round_reason, competitive_events, complete_competitive_roster},
    rosters::{round_freeze_ends, selected_tick_player_states},
};
use crate::{
    ParseCancellation,
    engine::{DemoEngineConfig, ParsedEvent, build_rounds_and_players},
};

#[test]
fn fast_userinfo_evidence_becomes_a_player_spectator_slot() {
    let steam_id = 76_561_198_000_000_001_u64;
    let player_md = vec![PlayerEndMetaData {
        steamid: Some(steam_id),
        name: Some("Player One".to_owned()),
        team_number: Some(2),
    }];
    let player_userids = BTreeMap::from([(steam_id, Some(9))]);
    let identities = collect_player_identities(&player_md, &[], &[], &player_userids);
    let parsed = vec![
        ParsedEvent {
            sequence: 0,
            tick: 10,
            name: "round_start".to_owned(),
            fields: Map::new(),
        },
        ParsedEvent {
            sequence: 1,
            tick: 20,
            name: "player_death".to_owned(),
            fields: serde_json::json!({
                "attacker_steamid": steam_id,
                "user_steamid": 0,
                "weapon": "world"
            })
            .as_object()
            .expect("object")
            .clone(),
        },
        ParsedEvent {
            sequence: 2,
            tick: 30,
            name: "round_end".to_owned(),
            fields: serde_json::json!({"winner": 2})
                .as_object()
                .expect("object")
                .clone(),
        },
    ];

    let (_, players) =
        build_rounds_and_players(&parsed, 64.0, &identities).expect("one competitive round");

    assert_eq!(players[0].steam_id, steam_id.to_string());
    assert_eq!(players[0].spectator_slot, Some(10));
}

#[test]
fn converts_demoparser_event_values_without_losing_identity_or_position() {
    let event = GameEvent {
        name: "player_death".to_owned(),
        tick: 640,
        fields: vec![
            EventField {
                name: "attacker_steamid".to_owned(),
                data: Some(Variant::U64(76_561_198_000_000_001)),
            },
            EventField {
                name: "attacker_X".to_owned(),
                data: Some(Variant::F32(12.5)),
            },
            EventField {
                name: "attacker_Y".to_owned(),
                data: Some(Variant::F32(13.5)),
            },
            EventField {
                name: "attacker_Z".to_owned(),
                data: Some(Variant::F32(14.5)),
            },
            EventField {
                name: "user_X".to_owned(),
                data: Some(Variant::F32(22.5)),
            },
            EventField {
                name: "user_Y".to_owned(),
                data: Some(Variant::F32(23.5)),
            },
            EventField {
                name: "user_Z".to_owned(),
                data: Some(Variant::F32(24.5)),
            },
            EventField {
                name: "headshot".to_owned(),
                data: Some(Variant::Bool(true)),
            },
        ],
    };

    let converted = convert_event(7, event);

    assert_eq!(converted.sequence, 7);
    assert_eq!(converted.tick, 640);
    assert_eq!(converted.name, "player_death");
    assert_eq!(
        converted.fields["attacker_steamid"],
        json!(76_561_198_000_000_001_u64)
    );
    assert_eq!(converted.fields["attacker_X"], json!(12.5));
    assert_eq!(converted.fields["x"], json!(22.5));
    assert_eq!(converted.fields["y"], json!(23.5));
    assert_eq!(converted.fields["z"], json!(24.5));
    assert_eq!(converted.fields["headshot"], json!(true));
}

#[test]
fn pairs_rounds_by_total_rounds_and_rejects_a_phantom_end() {
    let event = |sequence, tick, name: &str, fields: Value| ParsedEvent {
        sequence,
        tick,
        name: name.to_owned(),
        fields: fields.as_object().expect("object fixture").clone(),
    };
    let events = vec![
        event(0, 1, "round_end", json!({"total_rounds_played": 0})),
        event(1, 100, "round_start", json!({"total_rounds_played": 0})),
        event(2, 120, "player_death", json!({"total_rounds_played": 0})),
        event(
            3,
            200,
            "round_end",
            json!({"total_rounds_played": 1, "winner": "CT"}),
        ),
    ];

    let selected = competitive_events(events).expect("one competitive round");

    assert_eq!(
        selected
            .iter()
            .map(|event| event.name.as_str())
            .collect::<Vec<_>>(),
        ["round_start", "player_death", "round_end"]
    );
}

#[test]
fn normalizes_round_end_reasons_to_the_existing_product_vocabulary() {
    assert_eq!(
        canonical_round_reason("time_ran_out"),
        Some("#SFUI_Notice_Target_Saved")
    );
    assert_eq!(canonical_round_reason("unknown_future_reason"), None);
}

#[test]
fn partial_round_rosters_are_explicitly_unavailable() {
    let partial = (0..9)
        .map(|index| {
            (
                format!("7656119800000000{index}"),
                if index < 5 { "T" } else { "CT" }.to_owned(),
            )
        })
        .collect();

    assert_eq!(complete_competitive_roster(partial), None);
}

#[test]
fn selected_tick_columns_form_exact_steam_rosters() {
    let team_prop_id = 1_234;
    let equipment_prop_id = 1_235;
    let money_prop_id = 1_236;
    let mut per_player = AHashMap::new();
    per_player.insert(
        76_561_198_000_000_001,
        AHashMap::from_iter([
            (
                TICK_ID,
                PropColumn {
                    data: Some(VarVec::I32(vec![Some(100), Some(200)])),
                    num_nones: 0,
                },
            ),
            (
                team_prop_id,
                PropColumn {
                    data: Some(VarVec::U32(vec![Some(2), Some(3)])),
                    num_nones: 0,
                },
            ),
            (
                money_prop_id,
                PropColumn {
                    data: Some(VarVec::I32(vec![Some(800), Some(-1)])),
                    num_nones: 0,
                },
            ),
            (
                equipment_prop_id,
                PropColumn {
                    data: Some(VarVec::I32(vec![Some(5_200), Some(-1)])),
                    num_nones: 0,
                },
            ),
        ]),
    );

    let states = selected_tick_player_states(
        &per_player,
        team_prop_id,
        Some(equipment_prop_id),
        Some(money_prop_id),
    );

    assert_eq!(states[&100]["76561198000000001"].side, "T");
    assert_eq!(states[&200]["76561198000000001"].side, "CT");
    assert_eq!(
        states[&100]["76561198000000001"].equipment_value,
        Some(5_200)
    );
    assert_eq!(states[&200]["76561198000000001"].equipment_value, None);
    assert_eq!(states[&100]["76561198000000001"].money, Some(800));
    assert_eq!(states[&200]["76561198000000001"].money, None);
    let missing = selected_tick_player_states(&per_player, team_prop_id, None, None);
    assert_eq!(missing[&100]["76561198000000001"].equipment_value, None);
    assert_eq!(missing[&100]["76561198000000001"].money, None);
}

#[test]
fn freeze_end_sampling_requires_one_tick_in_a_complete_round() {
    let events = [
        ("round_freeze_end", 10),
        ("round_start", 100),
        ("round_freeze_end", 120),
        ("round_end", 200),
        ("round_start", 300),
        ("round_freeze_end", 320),
        ("round_freeze_end", 330),
        ("round_end", 400),
        ("round_start", 500),
        ("round_end", 600),
        ("round_start", 700),
        ("round_freeze_end", 720),
        ("round_freeze_end", 720),
        ("round_end", 800),
        ("round_start", 900),
        ("round_freeze_end", 920),
    ]
    .into_iter()
    .enumerate()
    .map(|(sequence, (name, tick))| ParsedEvent {
        sequence: u64::try_from(sequence).unwrap(),
        tick,
        name: name.to_owned(),
        fields: Map::new(),
    })
    .collect::<Vec<_>>();
    assert_eq!(
        round_freeze_ends(&events),
        BTreeMap::from([(100, 120), (700, 720)])
    );
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR pointing at the local Major final demos"]
fn real_major_final_matches_the_verified_summary_oracles() {
    let directory = std::path::PathBuf::from(
        std::env::var("VIBE_CS_REAL_DEMO_DIR").expect("VIBE_CS_REAL_DEMO_DIR"),
    );
    for (file, map, kills, expected_total_ticks) in [
        (
            "furia-vs-falcons-m1-mirage.dem",
            "de_mirage",
            133_usize,
            189_316,
        ),
        ("furia-vs-falcons-m2-anubis.dem", "de_anubis", 139, 211_707),
        (
            "furia-vs-falcons-m3-inferno.dem",
            "de_inferno",
            135,
            216_279,
        ),
    ] {
        let analysis = analyze_fast(
            &directory.join(file),
            Uuid::nil(),
            DemoEngineConfig::default(),
            &ParseCancellation::default(),
        )
        .unwrap_or_else(|error| panic!("fast backend should parse {file}: {error}"));

        assert_eq!(analysis.map_name, map, "{file}");
        assert_eq!(analysis.rounds.len(), 21, "{file}");
        assert_eq!(analysis.players.len(), 10, "{file}");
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
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(spectator_slots.len(), 10, "{file}");
        assert!(
            spectator_slots.iter().all(|slot| (1..=64).contains(slot)),
            "{file}"
        );
        let verified_total_ticks = analysis
            .verified_total_ticks
            .unwrap_or_else(|| panic!("{file} must persist replay_info.playback_ticks"));
        assert_eq!(verified_total_ticks, expected_total_ticks, "{file}");
        assert!(
            u64::from(verified_total_ticks)
                >= analysis
                    .rounds
                    .last()
                    .expect("last competitive round")
                    .end_tick,
            "{file}"
        );
        assert!(
            analysis.rounds.iter().all(|round| {
                round
                    .events
                    .first()
                    .and_then(|event| event.detail.get("_round_roster"))
                    .and_then(Value::as_object)
                    .is_some_and(|roster| roster.len() == 10)
            }),
            "{file} must have a complete selected-tick roster for every round"
        );
        assert_eq!(
            analysis
                .rounds
                .iter()
                .flat_map(|round| &round.events)
                .filter(|event| event.kind == vibe_cs_domain::EventKind::Kill)
                .count(),
            kills,
            "{file}"
        );
        assert_eq!(
            analysis.teams.iter().map(|team| team.score).sum::<u32>(),
            21,
            "{file}"
        );
        let clutches = analysis
            .highlights
            .iter()
            .filter(|highlight| highlight.tags.iter().any(|tag| tag == "clutch"))
            .collect::<Vec<_>>();
        if file.contains("m2-") {
            assert_eq!(clutches.len(), 1, "{file}");
            assert_eq!(clutches[0].round, 16, "{file}");
            assert_eq!(clutches[0].player_id, "76561198074762801", "{file}");
            assert_eq!(clutches[0].title, "1v2 clutch", "{file}");
        } else {
            assert!(clutches.is_empty(), "{file}");
        }
        let mut normalized = analysis;
        assert!(normalized.normalize_team_continuity(), "{file}");
        let economy = normalized.derived_insights().round_economy;
        assert_eq!(economy.len(), 21, "{file}");
        for (round, row) in normalized.rounds.iter().zip(economy) {
            let freeze = row.freeze_end_tick.expect("observed freeze-end tick");
            assert!(
                (round.start_tick..=round.end_tick).contains(&freeze),
                "{file}"
            );
            assert_eq!(row.team_equipment.len(), 2, "{file} R{}", round.number);
            assert!(
                row.team_equipment
                    .iter()
                    .all(|team| team.equipment_value.is_some()),
                "{file} R{} equipment must be complete",
                round.number
            );
            for team in &row.team_equipment {
                assert!(
                    team.buy_type.is_some(),
                    "{file} R{} {} buy type",
                    round.number,
                    team.team
                );
                assert_eq!(
                    team.buy_type == Some(vibe_cs_domain::EquipmentBuyType::Pistol),
                    matches!(round.number, 1 | 13),
                    "{file} R{} {} pistol round",
                    round.number,
                    team.team
                );
            }
        }
    }
}
