use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::PlayerStats;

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
fn parser_observed_spectator_slot_round_trips_through_analysis_json() {
    let wire = serde_json::to_value(minimal_analysis(vec![player_with_spectator_slot(Some(8))]))
        .expect("current analysis JSON");
    assert!(wire.get("insights").is_some());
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
