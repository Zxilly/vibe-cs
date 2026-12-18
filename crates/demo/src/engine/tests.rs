use std::collections::HashMap;

use serde_json::{Value, json};
use source2_demo::prelude::*;
use source2_demo::proto::CMsgPlayerInfo;
use vibe_cs_domain::EventKind;

use super::{
    ParsedEvent, build_rounds_and_players, build_teams,
    identities::{canonical_player_id, register_player_info, resolved_spectator_slots},
    observer::{
        GameRulesRoundCapture, GameRulesRoundRecord, GameRulesRoundSnapshot,
        map_name_from_demo_message, map_name_from_net_message, map_name_from_svc_message,
    },
    spectator_slot_from_userid, timeline_event,
};

mod parsing;

fn raw(tick: u64, name: &str, fields: &Value) -> ParsedEvent {
    ParsedEvent {
        sequence: tick,
        tick,
        name: name.to_owned(),
        fields: fields.as_object().unwrap().clone(),
    }
}

#[test]
fn extracts_map_name_from_trusted_protocol_metadata() {
    let header = source2_demo::proto::CDemoFileHeader {
        demo_file_stamp: "PBDEMS2".to_owned(),
        map_name: Some("de_mirage".to_owned()),
        ..Default::default()
    };
    let signon = source2_demo::proto::CNetMsgSignonState {
        map_name: Some("de_anubis".to_owned()),
        ..Default::default()
    };
    let cleared = source2_demo::proto::CSvcMsgClearAllStringTables {
        mapname: Some("de_inferno".to_owned()),
        ..Default::default()
    };

    assert_eq!(
        map_name_from_demo_message(EDemoCommands::DemFileHeader, &header.encode_to_vec())
            .as_deref(),
        Some("de_mirage")
    );
    assert_eq!(
        map_name_from_net_message(NetMessages::NetSignonState, &signon.encode_to_vec()).as_deref(),
        Some("de_anubis")
    );
    assert_eq!(
        map_name_from_svc_message(
            SvcMessages::SvcClearAllStringTables,
            &cleared.encode_to_vec()
        )
        .as_deref(),
        Some("de_inferno")
    );
    assert_eq!(map_name_from_net_message(NetMessages::NetTick, &[]), None);
    assert_eq!(map_name_from_svc_message(SvcMessages::SvcPrint, &[]), None);
    assert_eq!(
        map_name_from_demo_message(EDemoCommands::DemStop, &[]),
        None
    );
}

#[test]
fn game_rules_round_state_emits_once_per_completed_round() {
    let mut capture = GameRulesRoundCapture::default();
    capture.observe(
        1,
        GameRulesRoundSnapshot {
            total_rounds_played: 0,
            round_start_number: 0,
            winner_team: 3,
            end_reason: 12,
            end_message: "#SFUI_Notice_Target_Saved".to_owned(),
        },
    );
    capture.observe(
        4_041,
        GameRulesRoundSnapshot {
            total_rounds_played: 1,
            round_start_number: 0,
            winner_team: 3,
            end_reason: 8,
            end_message: "#SFUI_Notice_CTs_Win".to_owned(),
        },
    );
    capture.observe(
        4_042,
        GameRulesRoundSnapshot {
            total_rounds_played: 1,
            round_start_number: 0,
            winner_team: 3,
            end_reason: 8,
            end_message: "#SFUI_Notice_CTs_Win".to_owned(),
        },
    );
    capture.observe(
        4_361,
        GameRulesRoundSnapshot {
            total_rounds_played: 1,
            round_start_number: 1,
            winner_team: 3,
            end_reason: 8,
            end_message: "#SFUI_Notice_CTs_Win".to_owned(),
        },
    );
    capture.observe(
        9_461,
        GameRulesRoundSnapshot {
            total_rounds_played: 2,
            round_start_number: 1,
            winner_team: 2,
            end_reason: 1,
            end_message: "#SFUI_Notice_Target_Bombed".to_owned(),
        },
    );

    assert_eq!(
        capture.into_records(),
        vec![
            GameRulesRoundRecord {
                number: 1,
                start_tick: 1,
                end_tick: 4_041,
                winner_team: 3,
                end_reason: 8,
                end_message: "#SFUI_Notice_CTs_Win".to_owned(),
            },
            GameRulesRoundRecord {
                number: 2,
                start_tick: 4_361,
                end_tick: 9_461,
                winner_team: 2,
                end_reason: 1,
                end_message: "#SFUI_Notice_Target_Bombed".to_owned(),
            },
        ]
    );
}

#[test]
fn maps_actual_round_events_and_player_stats() {
    let mut identities = HashMap::new();
    for (user_id, steam_id, name) in [
        (7, 76_561_198_000_000_007, "Alice"),
        (8, 76_561_198_000_000_008, "Bob"),
        (9, 76_561_198_000_000_009, "Charlie"),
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
    let events = vec![
        raw(1, "player_team", &json!({"userid": 7, "team": 2})),
        raw(2, "player_team", &json!({"userid": 8, "team": 3})),
        raw(3, "player_team", &json!({"userid": 9, "team": 3})),
        raw(10, "round_start", &json!({})),
        raw(
            15,
            "weapon_fire",
            &json!({"userid": 7, "weapon": "weapon_ak47"}),
        ),
        raw(16, "weapon_fire", &json!({"userid": 7, "weapon": "knife"})),
        raw(
            17,
            "weapon_fire",
            &json!({"user_steamid": "76561198000000007", "weapon": "ak47"}),
        ),
        raw(
            20,
            "player_death",
            &json!({"attacker": 7, "userid": 8, "weapon": "ak47", "headshot": true}),
        ),
        raw(
            30,
            "player_hurt",
            &json!({"attacker": 7, "userid": 9, "dmg_health": 37}),
        ),
        raw(
            40,
            "bomb_planted",
            &json!({"userid": 7, "x": 1.0, "y": 2.0, "z": 3.0}),
        ),
        raw(
            50,
            "round_end",
            &json!({"winner": 2, "reason": "target_bombed"}),
        ),
        raw(52, "weapon_fire", &json!({"userid":7,"weapon":"ak47"})),
    ];
    let timeline = super::collect_timeline_events(&events, 64.0, &identities);
    let (rounds, players) = build_rounds_and_players(&events, 64.0, &identities).unwrap();
    assert_eq!(timeline["76561198000000007"].shots, [15, 17, 52]);
    assert_eq!(timeline["76561198000000007"].kills, [20]);
    assert_eq!(timeline["76561198000000008"].deaths, [20]);
    assert_eq!(rounds.len(), 1);
    assert_eq!(rounds[0].events.len(), 5);
    assert_eq!(rounds[0].winner, "T");
    let attacker = players
        .iter()
        .find(|player| player.steam_id == "76561198000000007")
        .unwrap();
    assert_eq!(attacker.name, "Alice");
    assert_eq!(attacker.team, "T");
    assert_eq!(attacker.kills, 1);
    assert_eq!(attacker.damage, 37);

    let teams = build_teams(&players, &rounds);
    assert_eq!(teams[0].name, "T");
    assert_eq!(teams[0].side, "T");
    assert_eq!(teams[0].players, ["76561198000000007"]);
    assert_eq!(teams[1].name, "CT");
    assert_eq!(teams[1].side, "CT");
}

#[test]
fn userinfo_identity_maps_event_userid_to_steam64() {
    let mut identities = HashMap::new();
    register_player_info(
        &mut identities,
        &CMsgPlayerInfo {
            name: Some("Player One".to_owned()),
            xuid: Some(76_561_198_000_000_123),
            userid: Some(42),
            steamid: Some(76_561_198_000_000_123),
            ..CMsgPlayerInfo::default()
        },
    );

    assert_eq!(
        canonical_player_id(Some("42"), &identities).as_deref(),
        Some("76561198000000123")
    );
    assert_eq!(identities["42"].name, "Player One");
    assert_eq!(canonical_player_id(Some("0"), &identities), None);
    assert_eq!(canonical_player_id(Some("65535"), &identities), None);
}

#[test]
fn source2_userinfo_low_byte_becomes_one_based_spectator_slot() {
    let mut identities = HashMap::new();
    register_player_info(
        &mut identities,
        &CMsgPlayerInfo {
            name: Some("Player One".to_owned()),
            xuid: Some(76_561_198_000_000_123),
            userid: Some(0x12_0007),
            steamid: Some(76_561_198_000_000_123),
            ..CMsgPlayerInfo::default()
        },
    );
    let events = vec![
        raw(10, "round_start", &json!({})),
        raw(
            20,
            "player_death",
            &json!({"attacker": 7, "userid": 0, "weapon": "world"}),
        ),
        raw(30, "round_end", &json!({"winner": 2})),
    ];

    let (_, players) =
        build_rounds_and_players(&events, 64.0, &identities).expect("one competitive round");
    let player = players
        .iter()
        .find(|player| player.steam_id == "76561198000000123")
        .expect("userinfo player");

    assert_eq!(player.spectator_slot, Some(8));
}

#[test]
fn conflicting_or_shared_source2_userinfo_slots_are_unavailable() {
    let mut identities = HashMap::new();
    for (steam_id, user_id) in [(76_561_198_000_000_001, 7), (76_561_198_000_000_002, 7)] {
        register_player_info(
            &mut identities,
            &CMsgPlayerInfo {
                name: Some(steam_id.to_string()),
                userid: Some(user_id),
                steamid: Some(steam_id),
                ..CMsgPlayerInfo::default()
            },
        );
    }
    register_player_info(
        &mut identities,
        &CMsgPlayerInfo {
            name: Some("conflict".to_owned()),
            userid: Some(8),
            steamid: Some(76_561_198_000_000_001),
            ..CMsgPlayerInfo::default()
        },
    );
    let slots = resolved_spectator_slots(&identities);

    assert_eq!(slots.get("76561198000000001"), None);
    assert_eq!(slots.get("76561198000000002"), Some(&8));

    let mut shared = HashMap::new();
    for steam_id in [76_561_198_000_000_001, 76_561_198_000_000_002] {
        register_player_info(
            &mut shared,
            &CMsgPlayerInfo {
                userid: Some(7),
                steamid: Some(steam_id),
                ..CMsgPlayerInfo::default()
            },
        );
    }
    assert_eq!(resolved_spectator_slots(&shared).len(), 0);
}

#[test]
fn source2_userinfo_slots_outside_cs2_range_are_unavailable() {
    assert_eq!(spectator_slot_from_userid(63), Some(64));
    assert_eq!(spectator_slot_from_userid(64), None);
    assert_eq!(spectator_slot_from_userid(255), None);
}

#[test]
fn unknown_short_event_id_is_explicitly_a_userid() {
    let identities = HashMap::new();
    let event = timeline_event(
        &raw(
            64,
            "player_death",
            &json!({"attacker": 7, "userid": 0, "weapon": "world"}),
        ),
        EventKind::Kill,
        64.0,
        &identities,
    );

    assert_eq!(event.actor.as_deref(), Some("userid:7"));
    assert_eq!(event.target, None);
    assert!((event.seconds - 1.0).abs() < f64::EPSILON);
}
