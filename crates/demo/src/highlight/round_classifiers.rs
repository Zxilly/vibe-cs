use std::collections::{BTreeMap, BTreeSet};

use vibe_cs_domain::{
    EventKind, Highlight, HighlightKind, PlayerStats, RoundSummary, TimelineEvent,
};

use super::{HighlightPolicy, detail_bool, detail_i64};

#[derive(Debug, Clone)]
struct ClutchCandidate {
    player_id: String,
    team: String,
    opponents_at_start: usize,
    start_tick: u64,
}

pub(super) fn classify_clutch_attempts(
    round: &RoundSummary,
    players: &[PlayerStats],
    output: &mut Vec<Highlight>,
) {
    let player_teams = round_player_teams(round, players);
    let teams = player_teams
        .values()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if teams.len() != 2 {
        return;
    }

    let mut alive = teams
        .iter()
        .map(|team| {
            let members = player_teams
                .iter()
                .filter_map(|(player, player_team)| {
                    (player_team == team).then_some(player.as_str())
                })
                .collect::<BTreeSet<_>>();
            (*team, members)
        })
        .collect::<BTreeMap<_, _>>();
    if alive.values().any(|members| members.len() < 2) {
        return;
    }

    let mut candidates = BTreeMap::<&str, ClutchCandidate>::new();
    let mut kills = round
        .events
        .iter()
        .filter(|event| event.kind == EventKind::Kill)
        .collect::<Vec<_>>();
    kills.sort_by_key(|event| event.tick);

    for event in &kills {
        if let Some(target) = event.target.as_deref()
            && let Some(team) = player_teams.get(target).map(String::as_str)
            && let Some(members) = alive.get_mut(team)
        {
            members.remove(target);
        }

        for team in &teams {
            if candidates.contains_key(team) {
                continue;
            }
            let Some(team_alive) = alive.get(team) else {
                continue;
            };
            if team_alive.len() != 1 {
                continue;
            }
            let opponents = alive
                .iter()
                .filter(|(other, _)| *other != team)
                .map(|(_, members)| members.len())
                .sum::<usize>();
            if opponents < 2 {
                continue;
            }
            let Some(player_id) = team_alive.first() else {
                continue;
            };
            candidates.insert(
                team,
                ClutchCandidate {
                    player_id: (*player_id).to_owned(),
                    team: (*team).to_owned(),
                    opponents_at_start: opponents,
                    start_tick: event.tick,
                },
            );
        }
    }

    for candidate in candidates.into_values() {
        let won = round.winner.eq_ignore_ascii_case(&candidate.team);
        let victims = kills
            .iter()
            .filter(|event| {
                event.tick >= candidate.start_tick
                    && event.actor.as_deref() == Some(candidate.player_id.as_str())
            })
            .filter_map(|event| event.target.clone())
            .collect::<Vec<_>>();
        if won && victims.is_empty() {
            continue;
        }
        let kind = if won {
            HighlightKind::Clutch
        } else {
            HighlightKind::Fail
        };
        let outcome = if won { "clutch" } else { "attempt" };
        let title = format!("1v{} {outcome}", candidate.opponents_at_start);
        let mut tags = vec![
            if won { "clutch" } else { "failure" }.to_owned(),
            format!("1v{}", candidate.opponents_at_start),
        ];
        if !won {
            tags.push("clutch_attempt".to_owned());
        }
        let opponent_score =
            f64::from(u32::try_from(candidate.opponents_at_start).unwrap_or(u32::MAX));
        output.push(Highlight {
            id: format!(
                "{}:{}:{}-{}",
                round.number, candidate.player_id, candidate.start_tick, outcome
            ),
            player_id: candidate.player_id,
            round: round.number,
            start_tick: candidate.start_tick.saturating_sub(128),
            end_tick: round.end_tick.saturating_add(96),
            kind,
            title,
            description: if won {
                format!(
                    "Won a 1v{} situation with {} elimination(s)",
                    candidate.opponents_at_start,
                    victims.len()
                )
            } else {
                format!(
                    "Reached a 1v{} situation but did not win the round",
                    candidate.opponents_at_start
                )
            },
            score: if won {
                (0.72 + opponent_score * 0.055).min(1.0)
            } else {
                (0.45 + opponent_score * 0.035).min(0.7)
            },
            tags,
            victims,
        });
    }
}

fn round_player_teams(round: &RoundSummary, players: &[PlayerStats]) -> BTreeMap<String, String> {
    if let Some(value) = round
        .events
        .iter()
        .find_map(|event| event.detail.get("_round_roster"))
    {
        let Some(roster) = value.as_object() else {
            return BTreeMap::new();
        };
        let teams = roster
            .iter()
            .filter_map(|(player, team)| {
                let team = team.as_str()?;
                (!player.trim().is_empty() && matches!(team, "T" | "CT"))
                    .then(|| (player.clone(), team.to_owned()))
            })
            .collect::<BTreeMap<_, _>>();
        return if teams.len() == roster.len() && teams.len() == players.len() {
            teams
        } else {
            BTreeMap::new()
        };
    }
    players
        .iter()
        .filter(|player| !player.steam_id.trim().is_empty() && !player.team.trim().is_empty())
        .map(|player| (player.steam_id.clone(), player.team.clone()))
        .collect()
}

pub(super) fn classify_special_events(round: &RoundSummary, output: &mut Vec<Highlight>) {
    for event in &round.events {
        let Some(player_id) = event.actor.as_ref() else {
            continue;
        };
        let weapon = event
            .weapon
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (kind, title, score, mut tags) = match event.kind {
            EventKind::Kill
                if event.target.as_ref() == Some(player_id) || detail_bool(event, "suicide") =>
            {
                (
                    HighlightKind::Fail,
                    "Self elimination",
                    0.62,
                    vec!["failure", "self_elimination"],
                )
            }
            EventKind::Kill if detail_bool(event, "teamkill") => (
                HighlightKind::Fail,
                "Team elimination",
                0.66,
                vec!["failure", "team_elimination"],
            ),
            EventKind::Kill if weapon.contains("knife") || weapon.contains("bayonet") => (
                HighlightKind::Knife,
                "Knife elimination",
                0.82,
                vec!["kill", "knife"],
            ),
            EventKind::Kill
                if weapon.contains("taser") || weapon == "zeus" || weapon == "weapon_taser" =>
            {
                (
                    HighlightKind::Taser,
                    "Taser elimination",
                    0.78,
                    vec!["kill", "taser"],
                )
            }
            EventKind::Kill if event.penetrated => (
                HighlightKind::Wallbang,
                "Wallbang",
                0.80,
                vec!["kill", "wallbang"],
            ),
            EventKind::Kill if detail_bool(event, "noscope") => (
                HighlightKind::NoScope,
                "No-scope elimination",
                0.84,
                vec!["kill", "no_scope"],
            ),
            EventKind::Kill
                if event.headshot
                    && detail_i64(event, "dmg_health").is_some_and(|damage| damage >= 100) =>
            {
                (
                    HighlightKind::OneTap,
                    "One-tap",
                    0.88,
                    vec!["kill", "headshot", "one_tap"],
                )
            }
            EventKind::BombDefuse => (
                HighlightKind::Defuse,
                "Bomb defused",
                0.72,
                vec!["objective", "defuse"],
            ),
            _ => continue,
        };
        if event.headshot && !tags.contains(&"headshot") {
            tags.push("headshot");
        }
        output.push(Highlight {
            id: format!("{}:{}:{:?}", round.number, event.id, kind).to_ascii_lowercase(),
            player_id: player_id.clone(),
            round: round.number,
            start_tick: event.tick.saturating_sub(96),
            end_tick: event.tick.saturating_add(160),
            kind,
            title: title.to_owned(),
            description: event.target.as_ref().map_or_else(
                || title.to_owned(),
                |target| format!("{title} against {target}"),
            ),
            score,
            tags: tags.into_iter().map(str::to_owned).collect(),
            victims: event.target.clone().into_iter().collect(),
        });
    }
}

pub(super) fn classify_multi_kills(
    round: &RoundSummary,
    policy: HighlightPolicy,
    output: &mut Vec<Highlight>,
) {
    if policy.multi_kill_count < 2 {
        return;
    }
    let mut by_actor: BTreeMap<&str, Vec<&TimelineEvent>> = BTreeMap::new();
    for event in &round.events {
        if event.kind == EventKind::Kill
            && let Some(actor) = event.actor.as_deref()
        {
            by_actor.entry(actor).or_default().push(event);
        }
    }
    for (actor, mut kills) in by_actor {
        kills.sort_by_key(|event| event.tick);
        let mut start = 0;
        for end in 0..kills.len() {
            while kills[end].tick.saturating_sub(kills[start].tick) > policy.multi_kill_window_ticks
            {
                start += 1;
            }
            let count = end - start + 1;
            if count < policy.multi_kill_count {
                continue;
            }
            // Emit only the maximal window ending before a gap or at the final kill.
            let next_extends = kills.get(end + 1).is_some_and(|next| {
                next.tick.saturating_sub(kills[start].tick) <= policy.multi_kill_window_ticks
            });
            if next_extends {
                continue;
            }
            let victims = kills[start..=end]
                .iter()
                .filter_map(|event| event.target.clone())
                .collect::<Vec<_>>();
            output.push(Highlight {
                id: format!("{}:{}:{}-multikill", round.number, actor, kills[start].tick),
                player_id: actor.to_owned(),
                round: round.number,
                start_tick: kills[start].tick.saturating_sub(128),
                end_tick: kills[end].tick.saturating_add(192),
                kind: HighlightKind::MultiKill,
                title: format!("{count}K sequence"),
                description: format!("{count} eliminations in a short interval"),
                score: (0.65 + (f64::from(u32::try_from(count).unwrap_or(u32::MAX)) * 0.07))
                    .min(1.0),
                tags: vec![
                    "kill".to_owned(),
                    "multi_kill".to_owned(),
                    format!("{count}k"),
                ],
                victims,
            });
        }
    }
}
