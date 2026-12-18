use serde_json::json;
use uuid::Uuid;

use crate::{
    EventKind, Highlight, MatchAnalysis, PlayerStats, RoundSummary, TeamSummary, TimelineEvent,
};

fn event(
    id: &str,
    kind: EventKind,
    actor: Option<&str>,
    target: Option<&str>,
    weapon: Option<&str>,
    detail: serde_json::Value,
) -> TimelineEvent {
    TimelineEvent {
        id: id.to_owned(),
        tick: 100,
        seconds: 1.5,
        kind,
        actor: actor.map(str::to_owned),
        target: target.map(str::to_owned),
        weapon: weapon.map(str::to_owned),
        headshot: id.starts_with("headshot"),
        penetrated: false,
        position: None,
        detail,
    }
}

fn analysis(events: Vec<TimelineEvent>) -> MatchAnalysis {
    MatchAnalysis {
        demo_id: Uuid::nil(),
        map_name: "de_test".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 30.0,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::<TeamSummary>::new(),
        players: [("alice", "T"), ("bob", "CT"), ("cara", "T")]
            .into_iter()
            .map(|(id, team)| PlayerStats {
                steam_id: id.to_owned(),
                spectator_slot: None,
                name: id.to_owned(),
                team: team.to_owned(),
                kills: 0,
                deaths: 0,
                assists: 0,
                headshots: 0,
                damage: 0,
                adr: 0.0,
                kill_death_ratio: 0.0,
                score: 0,
            })
            .collect(),
        rounds: vec![RoundSummary {
            number: 1,
            start_tick: 0,
            end_tick: 200,
            winner: "T".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 1,
            team_b_score: 0,
            events,
        }],
        highlights: Vec::<Highlight>::new(),
    }
}

#[test]
fn aggregates_only_explicit_economy_and_utility_evidence() {
    let analysis = analysis(vec![
        event(
            "item_purchase-10-1",
            EventKind::Purchase,
            Some("alice"),
            None,
            Some("weapon_ak47"),
            json!({"price": 2700, "team": 2}),
        ),
        event(
            "item_purchase-11-2",
            EventKind::Purchase,
            Some("alice"),
            None,
            None,
            json!({"team": 2, "item_name": "weapon_smokegrenade"}),
        ),
        event(
            "grenade_thrown-20-3",
            EventKind::Grenade,
            Some("alice"),
            None,
            Some("weapon_smokegrenade"),
            json!({}),
        ),
        event(
            "hegrenade_detonate-30-4",
            EventKind::Grenade,
            Some("alice"),
            None,
            None,
            json!({}),
        ),
        event(
            "player_hurt-31-5",
            EventKind::Damage,
            Some("alice"),
            Some("bob"),
            Some("hegrenade"),
            json!({"dmg_health": 42}),
        ),
        event(
            "player_blind-32-6",
            EventKind::Grenade,
            Some("alice"),
            Some("bob"),
            None,
            json!({"blind_duration": 2.25}),
        ),
    ]);

    let insights = analysis.derived_insights();
    let t = &insights.round_economy[0].teams[1];
    assert_eq!(t.team, "T");
    assert_eq!(t.purchase_count, 2);
    assert_eq!(t.items[0].name, "ak47");
    assert_eq!(t.items[1].name, "smokegrenade");
    assert_eq!(t.spend, None, "partial prices must not be estimated");
    let utility = insights
        .player_utility
        .iter()
        .find(|summary| summary.player_id == "alice")
        .unwrap();
    assert_eq!(utility.throws, 1);
    assert_eq!(utility.detonations, 1);
    assert_eq!(utility.damage, 42);
    assert_eq!(utility.players_flashed, 1);
    assert_eq!(utility.flash_duration_seconds, Some(2.25));
    assert!(insights.availability.purchase_events.available);
    assert!(!insights.availability.purchase_spend.available);
    assert!(insights.availability.flash_effects.available);

    let wire = serde_json::to_value(&analysis).unwrap();
    assert_eq!(wire["insights"]["player_utility"][0]["throws"], 1);
    let round_trip: MatchAnalysis = serde_json::from_value(wire).unwrap();
    assert_eq!(round_trip, analysis);
}

#[test]
fn round_economy_keeps_explicit_sides_across_the_halftime_swap() {
    let mut analysis = analysis(Vec::new());
    analysis.players[0].team = "A".to_owned();
    analysis.players[1].team = "B".to_owned();
    analysis.players[2].team = "A".to_owned();
    analysis.rounds = vec![
        RoundSummary {
            number: 1,
            start_tick: 0,
            end_tick: 99,
            winner: "T".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 1,
            team_b_score: 0,
            events: vec![event(
                "item_purchase-first-half",
                EventKind::Purchase,
                Some("alice"),
                None,
                Some("ak47"),
                json!({"team": "T"}),
            )],
        },
        RoundSummary {
            number: 13,
            start_tick: 1_200,
            end_tick: 1_299,
            winner: "CT".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 7,
            team_b_score: 6,
            events: vec![event(
                "item_purchase-second-half",
                EventKind::Purchase,
                Some("alice"),
                None,
                Some("m4a1"),
                json!({"team": "CT"}),
            )],
        },
    ];

    let economy = analysis.derived_insights().round_economy;

    assert_eq!(
        economy
            .iter()
            .map(|round| round
                .teams
                .iter()
                .map(|team| team.team.as_str())
                .collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        vec![vec!["CT", "T"], vec!["CT", "T"]]
    );
    assert_eq!(economy[0].teams[1].purchase_count, 1);
    assert_eq!(economy[1].teams[0].purchase_count, 1);
}

#[test]
fn produces_directional_player_matchups() {
    let analysis = analysis(vec![
        event(
            "headshot-kill",
            EventKind::Kill,
            Some("alice"),
            Some("bob"),
            Some("ak47"),
            json!({}),
        ),
        event(
            "damage",
            EventKind::Damage,
            Some("alice"),
            Some("bob"),
            Some("ak47"),
            json!({"dmg_health": 88}),
        ),
        event(
            "return-damage",
            EventKind::Damage,
            Some("bob"),
            Some("alice"),
            Some("m4a1"),
            json!({"dmg_health": 31}),
        ),
    ]);

    let insights = analysis.derived_insights();
    let alice = insights
        .matchups
        .iter()
        .find(|summary| summary.player_id == "alice")
        .unwrap();
    assert_eq!(alice.opponent_id, "bob");
    assert_eq!(alice.kills, 1);
    assert_eq!(alice.deaths, 0);
    assert_eq!(alice.headshot_kills, 1);
    assert_eq!(alice.damage_dealt, 88);
    assert_eq!(alice.damage_taken, 31);
}

#[test]
fn missing_event_classes_remain_explicitly_unavailable() {
    let insights = analysis(Vec::new()).derived_insights();

    assert!(!insights.availability.purchase_events.available);
    assert!(!insights.availability.purchase_spend.available);
    assert!(!insights.availability.utility_events.available);
    assert!(!insights.availability.utility_damage.available);
    assert!(!insights.availability.flash_effects.available);
    assert!(!insights.availability.matchups.available);
    assert!(
        insights
            .availability
            .purchase_events
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("item_purchase"))
    );
}
