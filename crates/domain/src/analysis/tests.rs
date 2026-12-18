use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::{PlayerStats, TeamSummary};

fn minimal_analysis(players: Vec<PlayerStats>) -> MatchAnalysis {
    MatchAnalysis {
        demo_id: Uuid::nil(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 120.0,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players,
        rounds: Vec::new(),
        highlights: Vec::new(),
    }
}

fn player_with_spectator_slot(spectator_slot: Option<u8>) -> PlayerStats {
    PlayerStats {
        steam_id: "76561198000000001".to_owned(),
        spectator_slot,
        name: "Player One".to_owned(),
        team: "T".to_owned(),
        kills: 1,
        deaths: 0,
        assists: 0,
        headshots: 1,
        damage: 100,
        adr: 100.0,
        kill_death_ratio: 1.0,
        score: 2,
    }
}

#[test]
fn analysis_without_current_total_ticks_contract_is_rejected() {
    let mut incomplete =
        serde_json::to_value(minimal_analysis(Vec::new())).expect("current analysis JSON");
    incomplete
        .as_object_mut()
        .expect("analysis is an object")
        .remove("verified_total_ticks");

    assert!(serde_json::from_value::<MatchAnalysis>(incomplete).is_err());
}

#[test]
fn analysis_without_current_spectator_slot_contract_is_rejected() {
    let mut incomplete =
        serde_json::to_value(minimal_analysis(vec![player_with_spectator_slot(Some(8))]))
            .expect("current analysis JSON");
    incomplete["players"][0]
        .as_object_mut()
        .expect("player is an object")
        .remove("spectator_slot");

    assert!(serde_json::from_value::<MatchAnalysis>(incomplete).is_err());
}

#[test]
fn analysis_rejects_retired_fields_inside_typed_round_evidence() {
    let mut analysis = minimal_analysis(Vec::new());
    analysis.rounds = vec![RoundSummary {
        number: 1,
        start_tick: 100,
        end_tick: 200,
        winner: "T".to_owned(),
        reason: "target_bombed".to_owned(),
        team_a_score: 1,
        team_b_score: 0,
        events: vec![TimelineEvent {
            id: "round_start-1".to_owned(),
            tick: 100,
            seconds: 1.562_5,
            kind: EventKind::RoundStart,
            actor: None,
            target: None,
            weapon: None,
            headshot: false,
            penetrated: false,
            position: None,
            detail: json!({"retired_field": "allowed inside open event detail"}),
        }],
    }];
    let current = serde_json::to_value(&analysis).expect("current analysis JSON");
    serde_json::from_value::<MatchAnalysis>(current.clone())
        .expect("open detail remains part of the current wire");

    let mut retired_round = current.clone();
    retired_round["rounds"][0]["retired_field"] = json!(true);
    assert!(serde_json::from_value::<MatchAnalysis>(retired_round).is_err());

    let mut retired_event = current;
    retired_event["rounds"][0]["events"][0]["retired_field"] = json!(true);
    assert!(serde_json::from_value::<MatchAnalysis>(retired_event).is_err());

    for field in ["actor", "target", "weapon", "position"] {
        let mut missing = serde_json::to_value(&analysis).expect("current analysis JSON");
        missing["rounds"][0]["events"][0]
            .as_object_mut()
            .expect("timeline event")
            .remove(field);
        assert!(
            serde_json::from_value::<MatchAnalysis>(missing).is_err(),
            "missing nullable timeline field {field} must be rejected"
        );
    }
}

#[test]
fn analysis_rejects_retired_fields_inside_typed_team_and_highlight_records() {
    let mut analysis = minimal_analysis(Vec::new());
    analysis.teams = vec![TeamSummary {
        name: "Team A".to_owned(),
        side: "A".to_owned(),
        score: 1,
        players: Vec::new(),
    }];
    analysis.highlights = vec![Highlight {
        id: "highlight-1".to_owned(),
        player_id: "76561198000000000".to_owned(),
        round: 1,
        start_tick: 100,
        end_tick: 200,
        kind: HighlightKind::OneTap,
        title: "One tap".to_owned(),
        description: "Evidence-backed kill".to_owned(),
        score: 0.9,
        tags: vec!["one_tap".to_owned()],
        victims: vec!["76561198000000001".to_owned()],
    }];
    let current = serde_json::to_value(&analysis).expect("current analysis JSON");

    let mut retired_team = current.clone();
    retired_team["teams"][0]["retired_field"] = json!(true);
    assert!(serde_json::from_value::<MatchAnalysis>(retired_team).is_err());

    let mut retired_highlight = current;
    retired_highlight["highlights"][0]["retired_field"] = json!(true);
    assert!(serde_json::from_value::<MatchAnalysis>(retired_highlight).is_err());
}

#[test]
fn analysis_rejects_retired_fields_inside_derived_insights() {
    let mut analysis = minimal_analysis(Vec::new());
    analysis.rounds = vec![RoundSummary {
        number: 1,
        start_tick: 100,
        end_tick: 200,
        winner: "T".to_owned(),
        reason: "target_bombed".to_owned(),
        team_a_score: 1,
        team_b_score: 0,
        events: vec![
            TimelineEvent {
                id: "item_purchase-1".to_owned(),
                tick: 120,
                seconds: 1.875,
                kind: EventKind::Purchase,
                actor: Some("76561198000000000".to_owned()),
                target: None,
                weapon: Some("ak47".to_owned()),
                headshot: false,
                penetrated: false,
                position: None,
                detail: json!({"price": 2700, "team": "T"}),
            },
            TimelineEvent {
                id: "grenade_thrown-2".to_owned(),
                tick: 130,
                seconds: 2.031_25,
                kind: EventKind::Grenade,
                actor: Some("76561198000000000".to_owned()),
                target: None,
                weapon: Some("smokegrenade".to_owned()),
                headshot: false,
                penetrated: false,
                position: None,
                detail: json!({}),
            },
        ],
    }];
    let current = serde_json::to_value(&analysis).expect("current analysis JSON");

    let mut retired_insights = current.clone();
    retired_insights["insights"]["retired_field"] = json!(true);
    assert!(serde_json::from_value::<MatchAnalysis>(retired_insights).is_err());

    let mut retired_availability = current.clone();
    retired_availability["insights"]["availability"]["matchups"]["retired_field"] = json!(true);
    assert!(serde_json::from_value::<MatchAnalysis>(retired_availability).is_err());

    let mut retired_economy = current;
    retired_economy["insights"]["round_economy"][0]["teams"][1]["items"][0]["retired_field"] =
        json!(true);
    assert!(serde_json::from_value::<MatchAnalysis>(retired_economy).is_err());

    for path in [
        &["insights", "round_economy", "0", "teams", "1", "spend"][..],
        &["insights", "player_utility", "0", "flash_duration_seconds"][..],
        &["insights", "availability", "matchups", "reason"][..],
    ] {
        let mut missing = serde_json::to_value(&analysis).expect("current analysis JSON");
        let (parent, field) = path.split_at(path.len() - 1);
        let mut node = &mut missing;
        for segment in parent {
            node = if let Ok(index) = segment.parse::<usize>() {
                &mut node[index]
            } else {
                &mut node[*segment]
            };
        }
        node.as_object_mut()
            .expect("typed insight object")
            .remove(field[0]);
        assert!(
            serde_json::from_value::<MatchAnalysis>(missing).is_err(),
            "missing nullable insight field at {path:?} must be rejected"
        );
    }
}

#[test]
fn heat_point_accepts_only_the_complete_current_typed_shape() {
    let current = serde_json::to_value(HeatPoint {
        id: "kill-1".to_owned(),
        round: None,
        tick: 100,
        x: 1.0,
        y: 2.0,
        weight: 1.0,
        floor: 0,
        kind: "kill".to_owned(),
        player_id: None,
        side: None,
        event_kind: None,
    })
    .expect("current heat point");

    for field in ["round", "player_id", "side", "event_kind"] {
        let mut missing = current.clone();
        missing
            .as_object_mut()
            .expect("heat point object")
            .remove(field);
        assert!(
            serde_json::from_value::<HeatPoint>(missing).is_err(),
            "missing nullable field {field} must be rejected"
        );
    }

    let mut retired = current;
    retired["retired_field"] = json!(true);
    assert!(serde_json::from_value::<HeatPoint>(retired).is_err());
}

#[test]
fn parser_observed_spectator_slot_round_trips_through_analysis_json() {
    let wire = serde_json::to_value(minimal_analysis(vec![player_with_spectator_slot(Some(8))]))
        .expect("current analysis JSON");
    let analysis: MatchAnalysis = serde_json::from_value(wire).expect("analysis with slot");

    assert_eq!(analysis.players[0].spectator_slot, Some(8));
    assert_eq!(
        serde_json::to_value(&analysis).expect("analysis wire json")["players"][0]["spectator_slot"],
        json!(8)
    );
}

#[test]
fn verified_total_ticks_round_trips_in_the_current_wire_shape() {
    let mut analysis = minimal_analysis(Vec::new());
    assert!(
        serde_json::to_value(&analysis).expect("current JSON")["verified_total_ticks"].is_null()
    );

    analysis.verified_total_ticks = Some(7_680);
    let json = serde_json::to_value(&analysis).expect("analysis JSON");
    assert_eq!(json["verified_total_ticks"], 7_680);
    assert_eq!(
        serde_json::from_value::<MatchAnalysis>(json)
            .expect("round-tripped analysis")
            .verified_total_ticks,
        Some(7_680)
    );
}
