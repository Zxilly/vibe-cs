use std::collections::HashMap;

use serde_json::{Value, json};
use vibe_cs_domain::EventKind;

use super::{
    ParsedEvent, PlayerIdentities, PlayerIdentity, build_rounds_and_players, build_teams,
    identities::{canonical_player_id, resolved_spectator_slots},
    spectator_slot_from_userid, timeline_event,
};

mod parsing;

pub(super) fn insert_player(
    identities: &mut PlayerIdentities,
    user_id: i32,
    steam_id: u64,
    name: &str,
    spectator_slot: Option<u8>,
    spectator_slot_conflicted: bool,
) {
    let stable_id = steam_id.to_string();
    let identity = PlayerIdentity {
        stable_id: stable_id.clone(),
        name: name.to_owned(),
        spectator_slot,
        spectator_slot_conflicted,
    };
    identities.insert(stable_id, identity.clone());
    let low_user_id = user_id & 0xff;
    identities.insert(low_user_id.to_string(), identity.clone());
    identities.insert(format!("userid:{low_user_id}"), identity);
}

fn raw(tick: u64, name: &str, fields: &Value) -> ParsedEvent {
    ParsedEvent {
        sequence: tick,
        tick,
        name: name.to_owned(),
        fields: fields.as_object().unwrap().clone(),
    }
}

#[test]
fn maps_actual_round_events_and_player_stats() {
    let mut identities = HashMap::new();
    for (user_id, steam_id, name) in [
        (7, 76_561_198_000_000_007, "Alice"),
        (8, 76_561_198_000_000_008, "Bob"),
        (9, 76_561_198_000_000_009, "Charlie"),
    ] {
        insert_player(
            &mut identities,
            user_id,
            steam_id,
            name,
            spectator_slot_from_userid(user_id),
            false,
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
    insert_player(
        &mut identities,
        42,
        76_561_198_000_000_123,
        "Player One",
        spectator_slot_from_userid(42),
        false,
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
    insert_player(
        &mut identities,
        0x12_0007,
        76_561_198_000_000_123,
        "Player One",
        spectator_slot_from_userid(0x12_0007),
        false,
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
    insert_player(
        &mut identities,
        7,
        76_561_198_000_000_001,
        "conflict",
        None,
        true,
    );
    insert_player(
        &mut identities,
        7,
        76_561_198_000_000_002,
        "76561198000000002",
        spectator_slot_from_userid(7),
        false,
    );
    let slots = resolved_spectator_slots(&identities);

    assert_eq!(slots.get("76561198000000001"), None);
    assert_eq!(slots.get("76561198000000002"), Some(&8));

    let mut shared = HashMap::new();
    for steam_id in [76_561_198_000_000_001, 76_561_198_000_000_002] {
        insert_player(
            &mut shared,
            7,
            steam_id,
            &steam_id.to_string(),
            spectator_slot_from_userid(7),
            false,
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
