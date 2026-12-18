use std::collections::BTreeMap;

use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::{PlayerStats, TeamSummary};

#[test]
fn stable_team_continuity_follows_rosters_across_the_side_swap() {
    let team_a = ["a1", "a2", "a3", "a4", "a5"];
    let team_b = ["b1", "b2", "b3", "b4", "b5"];
    let mut analysis = MatchAnalysis {
        demo_id: Uuid::new_v4(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 2_958.062_5,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: vec![
            team_summary("T", 3, &team_b),
            team_summary("CT", 1, &team_a),
        ],
        players: team_a
            .iter()
            .map(|id| player(id, "CT"))
            .chain(team_b.iter().map(|id| player(id, "T")))
            .collect(),
        rounds: vec![
            round(1, "CT", roster(&team_a, "T", &team_b, "CT")),
            round(2, "T", roster(&team_a, "T", &team_b, "CT")),
            round(3, "T", roster(&team_a, "CT", &team_b, "T")),
            round(4, "T", roster(&team_a, "CT", &team_b, "T")),
        ],
        highlights: vec![],
    };

    assert!(analysis.normalize_team_continuity());

    assert_eq!(analysis.teams[0], team_summary("A", 1, &team_a));
    assert_eq!(analysis.teams[1], team_summary("B", 3, &team_b));
    assert!(
        analysis.players[..5]
            .iter()
            .all(|player| player.team == "A")
    );
    assert!(
        analysis.players[5..]
            .iter()
            .all(|player| player.team == "B")
    );
    assert_eq!(
        analysis
            .rounds
            .iter()
            .map(|round| (
                round.winner.as_str(),
                round.team_a_score,
                round.team_b_score
            ))
            .collect::<Vec<_>>(),
        vec![("B", 0, 1), ("A", 1, 1), ("B", 1, 2), ("B", 1, 3)]
    );
}

#[test]
fn incomplete_round_rosters_never_create_claimed_team_scores() {
    let team_a = ["a1", "a2", "a3", "a4", "a5"];
    let team_b = ["b1", "b2", "b3", "b4", "b5"];
    let mut incomplete_roster = roster(&team_a, "T", &team_b, "CT");
    incomplete_roster.remove("b5");
    let mut analysis = MatchAnalysis {
        demo_id: Uuid::new_v4(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 120.0,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: vec![
            team_summary("T", 1, &team_a),
            team_summary("CT", 0, &team_b),
        ],
        players: team_a
            .iter()
            .map(|id| player(id, "T"))
            .chain(team_b.iter().map(|id| player(id, "CT")))
            .collect(),
        rounds: vec![round(1, "T", incomplete_roster)],
        highlights: vec![],
    };
    let original = analysis.clone();

    assert!(!analysis.normalize_team_continuity());
    assert_eq!(analysis, original);
}

#[test]
fn normalized_team_continuity_is_idempotent() {
    let team_a = ["a1", "a2", "a3", "a4", "a5"];
    let team_b = ["b1", "b2", "b3", "b4", "b5"];
    let mut analysis = MatchAnalysis {
        demo_id: Uuid::new_v4(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 120.0,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: vec![
            team_summary("T", 1, &team_a),
            team_summary("CT", 1, &team_b),
        ],
        players: team_a
            .iter()
            .map(|id| player(id, "T"))
            .chain(team_b.iter().map(|id| player(id, "CT")))
            .collect(),
        rounds: vec![
            round(1, "T", roster(&team_a, "T", &team_b, "CT")),
            round(2, "T", roster(&team_a, "CT", &team_b, "T")),
        ],
        highlights: vec![],
    };
    assert!(analysis.normalize_team_continuity());
    let normalized = analysis.clone();

    assert!(analysis.normalize_team_continuity());
    assert_eq!(analysis, normalized);
}

#[test]
fn major_final_mirage_round_evidence_reconstructs_eight_to_thirteen() {
    let furia = ["FalleN", "molodoy", "KSCERATO", "yuurih", "YEKINDAR"];
    let falcons = ["karrigan", "TeSeS", "NiKo", "m0NESY", "kyousuke"];
    let winners = [
        "CT", "CT", "CT", "CT", "CT", "CT", "CT", "CT", "T", "T", "T", "T", "T", "CT", "T", "T",
        "T", "CT", "CT", "CT", "T",
    ];
    let rounds = winners
        .iter()
        .enumerate()
        .map(|(index, winner)| {
            let number = u32::try_from(index + 1).expect("fixture round number");
            let roster = if number <= 12 {
                roster(&furia, "T", &falcons, "CT")
            } else {
                roster(&furia, "CT", &falcons, "T")
            };
            round(number, winner, roster)
        })
        .collect();
    let mut analysis = MatchAnalysis {
        demo_id: Uuid::new_v4(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 2_958.062_5,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: vec![
            team_summary("T", 9, &falcons),
            team_summary("CT", 12, &furia),
        ],
        players: furia
            .iter()
            .map(|id| player(id, "CT"))
            .chain(falcons.iter().map(|id| player(id, "T")))
            .collect(),
        rounds,
        highlights: vec![],
    };

    assert!(analysis.normalize_team_continuity());
    assert_eq!(analysis.teams[0].score, 8);
    assert_eq!(analysis.teams[1].score, 13);
    assert_eq!(
        analysis.rounds.last().map(|round| (
            round.winner.as_str(),
            round.team_a_score,
            round.team_b_score
        )),
        Some(("B", 8, 13))
    );
}

#[test]
fn verified_local_lineups_use_only_the_exact_five_player_rosters() {
    let team_a = [
        "76561198000000001",
        "76561198000000002",
        "76561198000000003",
        "76561198000000004",
        "76561198000000005",
    ];
    let team_b = [
        "76561198000000006",
        "76561198000000007",
        "76561198000000008",
        "76561198000000009",
        "76561198000000010",
    ];
    let analysis = MatchAnalysis {
        demo_id: Uuid::new_v4(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 120.0,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: vec![team_summary("A", 1, &team_a), team_summary("B", 2, &team_b)],
        players: team_a
            .iter()
            .map(|id| player(id, "A"))
            .chain(team_b.iter().map(|id| player(id, "B")))
            .collect(),
        rounds: vec![
            round(1, "A", roster(&team_a, "T", &team_b, "CT")),
            round(2, "B", roster(&team_a, "T", &team_b, "CT")),
            round(3, "B", roster(&team_a, "CT", &team_b, "T")),
        ],
        highlights: vec![],
    };

    let lineups = analysis.verified_local_lineups().expect("verified lineups");
    assert_eq!(lineups.len(), 2);
    assert_eq!(lineups[0].members, team_a.map(str::to_owned));
    assert_eq!(lineups[0].rounds_for, 1);
    assert_eq!(lineups[0].rounds_against, 2);
    assert_eq!(lineups[0].opponent_lineup_id, lineups[1].lineup_id);
    assert_eq!(lineups[0].lineup_id.len(), 64);
}

fn roster(
    anchor: &[&str; 5],
    anchor_side: &str,
    opponent: &[&str; 5],
    opponent_side: &str,
) -> BTreeMap<String, String> {
    anchor
        .iter()
        .map(|id| ((*id).to_owned(), anchor_side.to_owned()))
        .chain(
            opponent
                .iter()
                .map(|id| ((*id).to_owned(), opponent_side.to_owned())),
        )
        .collect()
}

#[allow(clippy::needless_pass_by_value)] // The fixture JSON owns the roster value.
fn round(number: u32, winner: &str, roster: BTreeMap<String, String>) -> RoundSummary {
    RoundSummary {
        number,
        start_tick: u64::from(number) * 100,
        end_tick: u64::from(number) * 100 + 99,
        winner: winner.to_owned(),
        reason: String::new(),
        team_a_score: 0,
        team_b_score: 0,
        events: vec![TimelineEvent {
            id: format!("round-{number}-start"),
            tick: u64::from(number) * 100,
            seconds: f64::from(number),
            kind: EventKind::RoundStart,
            actor: None,
            target: None,
            weapon: None,
            headshot: false,
            penetrated: false,
            position: None,
            detail: json!({ "_round_roster": roster }),
        }],
    }
}

fn player(id: &str, side: &str) -> PlayerStats {
    PlayerStats {
        steam_id: id.to_owned(),
        spectator_slot: None,
        name: id.to_owned(),
        team: side.to_owned(),
        kills: 0,
        deaths: 0,
        assists: 0,
        headshots: 0,
        damage: 0,
        adr: 0.0,
        kill_death_ratio: 0.0,
        score: 0,
    }
}

fn team_summary(side: &str, score: u32, players: &[&str; 5]) -> TeamSummary {
    TeamSummary {
        name: format!("Team {side}"),
        side: side.to_owned(),
        score,
        players: players.iter().map(|id| (*id).to_owned()).collect(),
    }
}
