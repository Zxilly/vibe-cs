use std::collections::BTreeMap;

use vibe_cs_domain::{
    EventKind, Highlight, HighlightKind, PlayerStats, RoundSummary, TimelineEvent,
};

mod round_classifiers;
#[cfg(test)]
mod tests;

use self::round_classifiers::{
    classify_clutch_attempts, classify_multi_kills, classify_special_events,
};

#[derive(Debug, Clone, Copy)]
pub struct HighlightPolicy {
    pub multi_kill_count: usize,
    pub multi_kill_window_ticks: u64,
}

impl Default for HighlightPolicy {
    fn default() -> Self {
        Self {
            multi_kill_count: 2,
            multi_kill_window_ticks: 640,
        }
    }
}

/// Deterministically classifies parsed events. It performs no I/O and does not
/// invent events that were absent from the demo.
#[must_use]
pub fn classify_highlights(rounds: &[RoundSummary], policy: HighlightPolicy) -> Vec<Highlight> {
    classify_highlights_with_players(rounds, &[], policy)
}

/// Classifies parsed events and roster-backed clutch/failure attempts.
///
/// Clutch classification requires stable player/team evidence. When that
/// evidence is absent, the ordinary event classifiers still run and no clutch
/// is guessed.
#[must_use]
pub fn classify_highlights_with_players(
    rounds: &[RoundSummary],
    players: &[PlayerStats],
    policy: HighlightPolicy,
) -> Vec<Highlight> {
    let mut highlights = Vec::new();
    for round in rounds {
        let before = highlights.len();
        classify_special_events(round, &mut highlights);
        classify_multi_kills(round, policy, &mut highlights);
        classify_clutch_attempts(round, players, &mut highlights);
        annotate_round_evidence(round, &mut highlights[before..]);
    }
    classify_cross_round_collections(rounds, &mut highlights);
    highlights.sort_by_key(|highlight| (highlight.start_tick, highlight.id.clone()));
    highlights
}

fn annotate_round_evidence(round: &RoundSummary, highlights: &mut [Highlight]) {
    let score_before_a = round
        .team_a_score
        .saturating_sub(u32::from(round.winner.eq_ignore_ascii_case("A")));
    let score_before_b = round
        .team_b_score
        .saturating_sub(u32::from(round.winner.eq_ignore_ascii_case("B")));
    let match_point = score_before_a == 12 || score_before_b == 12;
    let deciding_round = score_before_a == 12 && score_before_b == 12;
    let economy_upset = evidence_economy_upset(round);

    for highlight in highlights {
        if match_point {
            highlight.tags.push("match_point".to_owned());
        }
        if deciding_round {
            highlight.tags.push("deciding_round".to_owned());
        }
        if economy_upset {
            highlight.tags.push("economy_upset".to_owned());
        }
        for event in round.events.iter().filter(|event| {
            event.kind == EventKind::Kill
                && event.actor.as_deref() == Some(highlight.player_id.as_str())
                && (highlight.start_tick..=highlight.end_tick).contains(&event.tick)
        }) {
            if detail_i64_any(event, &["attacker_health", "health", "health_remaining"])
                .is_some_and(|health| (1..=10).contains(&health))
            {
                highlight.tags.push("low_health".to_owned());
            }
            if detail_f64_any(event, &["distance", "kill_distance"])
                .is_some_and(|distance| distance >= 1_500.0)
            {
                highlight.tags.push("long_distance".to_owned());
            }
            if detail_f64_any(event, &["attacker_speed", "speed", "velocity"])
                .is_some_and(|speed| speed >= 40.0)
            {
                highlight.tags.push("moving_kill".to_owned());
            }
        }
        highlight.tags.sort();
        highlight.tags.dedup();
    }
}

fn evidence_economy_upset(round: &RoundSummary) -> bool {
    if !matches!(round.winner.to_ascii_uppercase().as_str(), "A" | "B") {
        return false;
    }
    let mut totals = BTreeMap::<String, i64>::new();
    for event in round
        .events
        .iter()
        .filter(|event| event.kind == EventKind::Purchase)
    {
        let Some(team) = detail_string_any(event, &["team", "side", "player_team"])
            .and_then(|team| normalize_side_evidence(&team))
        else {
            return false;
        };
        let Some(cost) =
            detail_i64_any(event, &["cost", "price", "value"]).filter(|cost| *cost >= 0)
        else {
            return false;
        };
        *totals.entry(team).or_default() += cost;
    }
    let winner = round.winner.to_ascii_uppercase();
    let loser = if winner == "A" { "B" } else { "A" };
    totals
        .get(&winner)
        .zip(totals.get(loser))
        .is_some_and(|(won, lost)| {
            *won > 0 && *lost > 0 && won.saturating_mul(3) < lost.saturating_mul(2)
        })
}

fn normalize_side_evidence(value: &str) -> Option<String> {
    match value.trim().to_ascii_uppercase().as_str() {
        "A" | "T" | "TERRORIST" | "2" => Some("A".to_owned()),
        "B" | "CT" | "COUNTER-TERRORIST" | "COUNTERTERRORIST" | "3" => Some("B".to_owned()),
        _ => None,
    }
}

fn classify_cross_round_collections(rounds: &[RoundSummary], output: &mut Vec<Highlight>) {
    let mut kills = BTreeMap::<String, Vec<&TimelineEvent>>::new();
    let mut deaths = BTreeMap::<String, Vec<&TimelineEvent>>::new();
    let mut matchups = BTreeMap::<(String, String), Vec<&TimelineEvent>>::new();
    for event in rounds
        .iter()
        .flat_map(|round| &round.events)
        .filter(|event| event.kind == EventKind::Kill)
    {
        let (Some(actor), Some(target)) = (event.actor.as_ref(), event.target.as_ref()) else {
            continue;
        };
        kills.entry(actor.clone()).or_default().push(event);
        deaths.entry(target.clone()).or_default().push(event);
        matchups
            .entry((actor.clone(), target.clone()))
            .or_default()
            .push(event);
    }
    for (player, events) in kills.iter().filter(|(_, events)| events.len() >= 2) {
        push_timeline_collection(
            output,
            rounds,
            player,
            events,
            "kill_reel",
            "Full-match elimination reel",
            HighlightKind::Timeline,
        );
    }
    for (player, events) in deaths.iter().filter(|(_, events)| events.len() >= 2) {
        push_timeline_collection(
            output,
            rounds,
            player,
            events,
            "death_reel",
            "Full-match death reel",
            HighlightKind::Fail,
        );
    }
    for ((killer, victim), events) in matchups.into_iter().filter(|(_, events)| events.len() >= 3) {
        for (index, event) in events.iter().enumerate() {
            output.push(Highlight {
                id: format!("timeline:{killer}:{victim}:nemesis:{}", event.id),
                player_id: killer.clone(),
                round: round_for_tick(rounds, event.tick),
                start_tick: event.tick.saturating_sub(96),
                end_tick: event.tick.saturating_add(160),
                kind: HighlightKind::Timeline,
                title: format!("Nemesis matchup · {}/{}", index + 1, events.len()),
                description: format!("Decoded elimination against {victim}"),
                score: 0.65,
                tags: vec![
                    "timeline".to_owned(),
                    "nemesis".to_owned(),
                    format!("collection:nemesis:{killer}:{victim}"),
                ],
                victims: vec![victim.clone()],
            });
        }
    }
}

fn push_timeline_collection(
    output: &mut Vec<Highlight>,
    rounds: &[RoundSummary],
    player: &str,
    events: &[&TimelineEvent],
    tag: &str,
    title: &str,
    kind: HighlightKind,
) {
    for (index, event) in events.iter().enumerate() {
        output.push(Highlight {
            id: format!("timeline:{player}:{tag}:{}", event.id),
            player_id: player.to_owned(),
            round: round_for_tick(rounds, event.tick),
            start_tick: event.tick.saturating_sub(96),
            end_tick: event.tick.saturating_add(160),
            kind,
            title: format!("{title} · {}/{}", index + 1, events.len()),
            description:
                "Decoded event retained as an individual clip in the chronological collection"
                    .to_owned(),
            score: 0.5,
            tags: vec![
                "timeline".to_owned(),
                tag.to_owned(),
                format!("collection:{tag}:{player}"),
            ],
            victims: (tag == "kill_reel")
                .then(|| event.target.clone())
                .flatten()
                .into_iter()
                .collect(),
        });
    }
}

fn round_for_tick(rounds: &[RoundSummary], tick: u64) -> u32 {
    rounds
        .iter()
        .find(|round| (round.start_tick..=round.end_tick).contains(&tick))
        .map_or(0, |round| round.number)
}

fn detail_bool(event: &TimelineEvent, key: &str) -> bool {
    event
        .detail
        .get(key)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn detail_i64(event: &TimelineEvent, key: &str) -> Option<i64> {
    event.detail.get(key).and_then(serde_json::Value::as_i64)
}

fn detail_i64_any(event: &TimelineEvent, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|key| detail_i64(event, key))
}

fn detail_f64_any(event: &TimelineEvent, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| event.detail.get(*key)?.as_f64())
        .filter(|value| value.is_finite())
}

fn detail_string_any(event: &TimelineEvent, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| event.detail.get(*key)?.as_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}
