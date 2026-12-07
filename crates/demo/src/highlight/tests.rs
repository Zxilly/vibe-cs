use serde_json::json;

use super::*;

fn event(id: &str, tick: u64, weapon: &str, headshot: bool, penetrated: bool) -> TimelineEvent {
    TimelineEvent {
        id: id.to_owned(),
        tick,
        seconds: f64::from(u32::try_from(tick).unwrap_or(u32::MAX)) / 64.0,
        kind: EventKind::Kill,
        actor: Some("alice".to_owned()),
        target: Some(format!("victim-{id}")),
        weapon: Some(weapon.to_owned()),
        headshot,
        penetrated,
        position: None,
        detail: json!({"dmg_health": 110}),
    }
}

fn round(events: Vec<TimelineEvent>) -> RoundSummary {
    RoundSummary {
        number: 3,
        start_tick: 0,
        end_tick: 1_000,
        winner: String::new(),
        reason: String::new(),
        team_a_score: 0,
        team_b_score: 0,
        events,
    }
}

fn player(id: &str, team: &str) -> PlayerStats {
    PlayerStats {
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
    }
}

fn elimination(id: &str, tick: u64, actor: &str, target: &str) -> TimelineEvent {
    TimelineEvent {
        id: id.to_owned(),
        tick,
        seconds: f64::from(u32::try_from(tick).unwrap_or(u32::MAX)) / 64.0,
        kind: EventKind::Kill,
        actor: Some(actor.to_owned()),
        target: Some(target.to_owned()),
        weapon: Some("ak47".to_owned()),
        headshot: false,
        penetrated: false,
        position: None,
        detail: json!({}),
    }
}

#[test]
fn tags_multi_kill_and_one_tap() {
    let highlights = classify_highlights(
        &[round(vec![
            event("one", 100, "ak47", true, false),
            event("two", 180, "ak47", false, false),
        ])],
        HighlightPolicy::default(),
    );
    assert!(
        highlights
            .iter()
            .any(|item| item.kind == HighlightKind::OneTap)
    );
    let multi = highlights
        .iter()
        .find(|item| item.kind == HighlightKind::MultiKill)
        .unwrap();
    assert!(multi.tags.contains(&"multi_kill".to_owned()));
    assert!(multi.tags.contains(&"2k".to_owned()));
}

#[test]
fn labels_wallbang_knife_and_no_scope() {
    let mut no_scope = event("scope", 300, "awp", false, false);
    no_scope.detail = json!({"noscope": true});
    let highlights = classify_highlights(
        &[round(vec![
            event("wall", 100, "m4a1", false, true),
            event("knife", 900, "weapon_knife", false, false),
            no_scope,
        ])],
        HighlightPolicy::default(),
    );
    assert!(
        highlights
            .iter()
            .any(|item| item.kind == HighlightKind::Wallbang)
    );
    assert!(
        highlights
            .iter()
            .any(|item| item.kind == HighlightKind::Knife)
    );
    assert!(
        highlights
            .iter()
            .any(|item| item.kind == HighlightKind::NoScope)
    );
}

#[test]
fn classifies_roster_backed_clutch_and_failure_without_guessing() {
    let players = vec![
        player("a1", "T"),
        player("a2", "T"),
        player("a3", "T"),
        player("b1", "CT"),
        player("b2", "CT"),
        player("b3", "CT"),
    ];
    let mut won_round = round(vec![
        elimination("k1", 100, "b1", "a2"),
        elimination("k2", 120, "b2", "a3"),
        elimination("k3", 160, "a1", "b1"),
        elimination("k4", 180, "a1", "b2"),
        elimination("k5", 200, "a1", "b3"),
    ]);
    won_round.winner = "T".to_owned();
    won_round.end_tick = 220;
    let won = classify_highlights_with_players(&[won_round], &players, HighlightPolicy::default());
    let clutch = won
        .iter()
        .find(|item| item.kind == HighlightKind::Clutch)
        .expect("clutch");
    assert_eq!(clutch.player_id, "a1");
    assert_eq!(clutch.victims, ["b1", "b2", "b3"]);
    assert!(clutch.tags.contains(&"1v3".to_owned()));

    let mut lost_round = round(vec![
        elimination("l1", 100, "b1", "a2"),
        elimination("l2", 120, "b2", "a3"),
        elimination("l3", 160, "b3", "a1"),
    ]);
    lost_round.winner = "CT".to_owned();
    lost_round.end_tick = 180;
    let lost =
        classify_highlights_with_players(&[lost_round], &players, HighlightPolicy::default());
    assert!(
        lost.iter()
            .any(|item| item.kind == HighlightKind::Fail && item.player_id == "a1")
    );

    let no_roster = classify_highlights(
        &[round(vec![elimination("n1", 100, "a1", "b1")])],
        HighlightPolicy::default(),
    );
    assert!(
        !no_roster
            .iter()
            .any(|item| matches!(item.kind, HighlightKind::Clutch | HighlightKind::Fail))
    );
}

#[test]
fn clutch_uses_round_roster_instead_of_final_post_halftime_sides() {
    let final_players = vec![
        player("a1", "CT"),
        player("a2", "CT"),
        player("a3", "CT"),
        player("b1", "T"),
        player("b2", "T"),
        player("b3", "T"),
    ];
    let mut round = round(vec![
        TimelineEvent {
            id: "round-start".to_owned(),
            tick: 0,
            seconds: 0.0,
            kind: EventKind::RoundStart,
            actor: None,
            target: None,
            weapon: None,
            headshot: false,
            penetrated: false,
            position: None,
            detail: json!({
                "_round_roster": {
                    "a1": "T", "a2": "T", "a3": "T",
                    "b1": "CT", "b2": "CT", "b3": "CT"
                }
            }),
        },
        elimination("k1", 100, "b1", "a2"),
        elimination("k2", 120, "b2", "a3"),
        elimination("k3", 160, "a1", "b1"),
        elimination("k4", 180, "a1", "b2"),
        elimination("k5", 200, "a1", "b3"),
    ]);
    round.winner = "T".to_owned();
    round.end_tick = 220;

    let highlights =
        classify_highlights_with_players(&[round], &final_players, HighlightPolicy::default());
    let clutch = highlights
        .iter()
        .find(|item| item.kind == HighlightKind::Clutch)
        .expect("round-backed clutch");
    assert_eq!(clutch.player_id, "a1");
    assert!(clutch.tags.contains(&"1v3".to_owned()));
}

#[test]
fn adds_only_evidence_backed_context_and_cross_round_collections() {
    let mut first = round(vec![
        elimination("k1", 100, "alice", "bob"),
        elimination("k2", 140, "alice", "bob"),
    ]);
    first.number = 1;
    first.winner = "A".to_owned();
    first.team_a_score = 13;
    first.team_b_score = 12;
    first.events[0].detail = json!({"attacker_health": 7, "distance": 1700.0});

    let mut second = round(vec![elimination("k3", 1_100, "alice", "bob")]);
    second.number = 2;
    second.start_tick = 1_000;
    second.end_tick = 1_200;
    second.winner = "A".to_owned();

    let highlights = classify_highlights(&[first, second], HighlightPolicy::default());
    let contextual = highlights
        .iter()
        .find(|item| item.tags.contains(&"low_health".to_owned()))
        .expect("explicit low-health evidence");
    assert!(contextual.tags.contains(&"long_distance".to_owned()));
    assert!(contextual.tags.contains(&"match_point".to_owned()));
    assert!(!contextual.tags.contains(&"economy_upset".to_owned()));
    assert_eq!(
        highlights
            .iter()
            .filter(|item| item.kind == HighlightKind::Timeline
                && item.tags.contains(&"nemesis".to_owned())
                && item.victims == ["bob"])
            .count(),
        3
    );
}
