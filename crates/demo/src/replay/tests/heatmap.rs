use serde_json::{Value, json};
use vibe_cs_domain::{EventKind, ReplayFrame, ReplayPlayer, RoundSummary};

use super::event;
use crate::{
    DemoError,
    entity_replay::{attach_entity_replay, embedded_entity_replay},
    replay::{heatmap::movement_heat_points, heatmap_from_events, heatmap_from_rounds},
};

#[test]
fn heatmap_requires_real_coordinates() {
    let mut event = event(EventKind::Kill, 10, None);
    event.detail = Value::Null;
    let error = heatmap_from_events(&[event]).unwrap_err();
    assert!(matches!(
        error,
        DemoError::Unavailable {
            capability: "heat map",
            ref reason,
        } if reason == "the selected events contain no world coordinates"
    ));
}

#[test]
fn combat_heatmap_uses_the_target_position() {
    let mut damage = event(EventKind::Damage, 10, Some([100.0, 200.0, 300.0]));
    damage.detail = json!({
        "user_X": 1.0,
        "user_Y": 2.0,
        "user_Z": 3.0,
        "attacker_X": 100.0,
        "attacker_Y": 200.0,
        "attacker_Z": 300.0
    });

    let points = heatmap_from_events(&[damage]).expect("target heat point");

    assert_eq!(points[0].player_id.as_deref(), Some("victim"));
    assert!((points[0].x - 1.0).abs() < f64::EPSILON);
    assert!((points[0].y - 2.0).abs() < f64::EPSILON);
}

#[test]
fn kill_heatmap_exposes_distinct_attacker_kill_and_victim_death_evidence() {
    let mut kill = event(EventKind::Kill, 10, Some([100.0, 200.0, 300.0]));
    kill.detail = json!({
        "user_X": 1.0,
        "user_Y": 2.0,
        "user_Z": 3.0,
        "user_team": "CT",
        "attacker_X": 100.0,
        "attacker_Y": 200.0,
        "attacker_Z": 300.0,
        "attacker_team": "T"
    });

    let points = heatmap_from_events(&[kill]).expect("kill and death heat points");

    assert_eq!(points.len(), 2);
    assert!(points.iter().any(|point| {
        point.event_kind.as_deref() == Some("kill")
            && point.player_id.as_deref() == Some("attacker")
            && point.side.as_deref() == Some("T")
            && (point.x - 100.0).abs() < f64::EPSILON
            && (point.y - 200.0).abs() < f64::EPSILON
    }));
    assert!(points.iter().any(|point| {
        point.event_kind.as_deref() == Some("death")
            && point.player_id.as_deref() == Some("victim")
            && point.side.as_deref() == Some("CT")
            && (point.x - 1.0).abs() < f64::EPSILON
            && (point.y - 2.0).abs() < f64::EPSILON
    }));
}

#[test]
fn round_heatmap_exposes_stable_identity_round_tick_player_and_side() {
    let mut kill = event(EventKind::Kill, 640, Some([100.0, 200.0, 300.0]));
    kill.detail = json!({
        "user_X": 1.0,
        "user_Y": 2.0,
        "user_Z": 3.0,
        "user_team": "CT",
        "attacker_X": 100.0,
        "attacker_Y": 200.0,
        "attacker_Z": 300.0,
        "attacker_team": "T"
    });
    let rounds = vec![RoundSummary {
        number: 7,
        start_tick: 600,
        end_tick: 700,
        winner: "T".to_owned(),
        reason: String::new(),
        team_a_score: 4,
        team_b_score: 3,
        events: vec![kill],
    }];

    let points = heatmap_from_rounds(&rounds).expect("round-scoped heat evidence");

    assert_eq!(points.len(), 2);
    let kill = points
        .iter()
        .find(|point| point.kind == "kill")
        .expect("killer evidence");
    assert_eq!(kill.id, "round:7/event:event-640/kill:attacker");
    assert_eq!(kill.round, Some(7));
    assert_eq!(kill.tick, 640);
    assert_eq!(kill.player_id.as_deref(), Some("attacker"));
    assert_eq!(kill.side.as_deref(), Some("T"));
    let death = points
        .iter()
        .find(|point| point.kind == "death")
        .expect("victim evidence");
    assert_eq!(death.id, "round:7/event:event-640/death:victim");
    assert_eq!(death.round, Some(7));
    assert_eq!(death.tick, 640);
    assert_eq!(death.player_id.as_deref(), Some("victim"));
    assert_eq!(death.side.as_deref(), Some("CT"));
}

#[test]
fn heatmap_side_evidence_accepts_the_canonical_parser_team_fields() {
    let mut kill = event(EventKind::Kill, 640, Some([10.0, 20.0, 30.0]));
    kill.detail = json!({
        "user_X": 10.0,
        "user_Y": 20.0,
        "user_Z": 30.0,
        "userteam": 3,
        "attacker_X": 100.0,
        "attacker_Y": 200.0,
        "attacker_Z": 300.0,
        "attackerteam": 2
    });

    let points = heatmap_from_events(&[kill]).expect("side-scoped heat evidence");

    assert_eq!(
        points
            .iter()
            .find(|point| point.kind == "kill")
            .and_then(|point| point.side.as_deref()),
        Some("T")
    );
    assert_eq!(
        points
            .iter()
            .find(|point| point.kind == "death")
            .and_then(|point| point.side.as_deref()),
        Some("CT")
    );
}

#[test]
fn heatmap_uses_each_rounds_real_t_ct_roster_when_event_team_fields_are_absent() {
    let mut round_start = event(EventKind::RoundStart, 1, None);
    round_start.actor = None;
    round_start.target = None;
    round_start.detail = json!({
        "_round_roster": {
            "attacker": "T",
            "victim": "CT"
        }
    });
    let mut kill = event(EventKind::Kill, 10, Some([100.0, 200.0, 300.0]));
    kill.detail = json!({
        "user_X": 1.0,
        "user_Y": 2.0,
        "user_Z": 3.0,
        "attacker_X": 100.0,
        "attacker_Y": 200.0,
        "attacker_Z": 300.0
    });

    let points = heatmap_from_events(&[round_start, kill]).expect("roster-bound heat points");

    assert_eq!(
        points
            .iter()
            .find(|point| point.event_kind.as_deref() == Some("kill"))
            .and_then(|point| point.side.as_deref()),
        Some("T")
    );
    assert_eq!(
        points
            .iter()
            .find(|point| point.event_kind.as_deref() == Some("death"))
            .and_then(|point| point.side.as_deref()),
        Some("CT")
    );
}

#[test]
fn heatmap_side_filter_evidence_follows_the_round_roster_across_a_side_swap() {
    let round = |number: u32, attacker_side: &str, victim_side: &str| {
        let mut round_start = event(EventKind::RoundStart, u64::from(number) * 100, None);
        round_start.actor = None;
        round_start.target = None;
        round_start.detail = json!({
            "_round_roster": {
                "attacker": attacker_side,
                "victim": victim_side
            }
        });
        let mut kill = event(
            EventKind::Kill,
            u64::from(number) * 100 + 10,
            Some([1.0, 2.0, 3.0]),
        );
        kill.detail = json!({
            "user_X": 1.0,
            "user_Y": 2.0,
            "user_Z": 3.0,
            "attacker_X": 100.0,
            "attacker_Y": 200.0,
            "attacker_Z": 300.0
        });
        RoundSummary {
            number,
            start_tick: u64::from(number) * 100,
            end_tick: u64::from(number) * 100 + 99,
            winner: attacker_side.to_owned(),
            reason: String::new(),
            team_a_score: number,
            team_b_score: 0,
            events: vec![round_start, kill],
        }
    };

    let points = heatmap_from_rounds(&[round(1, "T", "CT"), round(2, "CT", "T")])
        .expect("side-swap heat evidence");
    let attacker_sides = points
        .iter()
        .filter(|point| point.kind == "kill")
        .map(|point| (point.round, point.side.as_deref()))
        .collect::<Vec<_>>();

    assert_eq!(
        attacker_sides,
        vec![(Some(1), Some("T")), (Some(2), Some("CT"))]
    );
    assert!(points.iter().all(|point| {
        point
            .side
            .as_deref()
            .is_none_or(|side| matches!(side, "T" | "CT"))
    }));
}

#[test]
fn embedded_entity_frames_drive_movement_heatmap() {
    let mut round_start = event(EventKind::RoundStart, 10, None);
    round_start.actor = None;
    round_start.target = None;
    let mut rounds = vec![RoundSummary {
        number: 1,
        start_tick: 10,
        end_tick: 20,
        winner: "T".to_owned(),
        reason: String::new(),
        team_a_score: 1,
        team_b_score: 0,
        events: vec![round_start],
    }];
    attach_entity_replay(
        &mut rounds,
        &[ReplayFrame {
            weapon_fires: Vec::new(),
            tick: 12,
            players: vec![ReplayPlayer {
                pitch: 0.0,
                id: "76561198000000001".to_owned(),
                name: "Player".to_owned(),
                team: "T".to_owned(),
                position: [128.0, 256.0, 64.0],
                yaw: 45.0,
                health: 100,
                armor: 50,
                alive: true,
                weapon: "CWeaponAK47".to_owned(),
                input: None,
                side: Some(vibe_cs_domain::ReplaySide::T),
                character: Some(5036),
                duck: 0.0,
                weapon_item: Some(7),
                weapon_paint: None,
                pose: None,
                view: None,
                motion: None,
                inventory: None,
            }],
            projectiles: Vec::new(),
            bomb: None,
        }],
        None,
    );

    let frames = embedded_entity_replay(&rounds[0].events).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].players[0].id, "76561198000000001");
    assert_eq!(frames[0].players[0].health, 100);
    let mut repeated_frames = frames.clone();
    let mut repeated = frames[0].clone();
    repeated.tick = 13;
    repeated_frames.push(repeated);
    assert_eq!(movement_heat_points(&repeated_frames, Some(1)).len(), 1);
    let heatmap = heatmap_from_events(&rounds[0].events).unwrap();
    assert_eq!(heatmap.len(), 1);
    assert_eq!(heatmap[0].kind, "movement");
    assert!((heatmap[0].x - 128.0).abs() < f64::EPSILON);
}
