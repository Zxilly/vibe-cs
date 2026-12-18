use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value};
use vibe_cs_domain::{
    EventKind, PlayerStats, PlayerTimelineEvents, RoundSummary, TeamSummary, TimelineEvent,
};

use super::{
    ParsedEvent, PlayerIdentities,
    identities::{
        canonical_player_id, collect_identities, field_bool, field_f64, field_i64, field_string,
        normalize_team_side, resolved_spectator_slots, team_side,
    },
};
use crate::{DemoError, DemoResult};

#[derive(Debug, Default)]
struct PlayerAccumulator {
    id: String,
    name: String,
    team: String,
    kills: u32,
    deaths: u32,
    assists: u32,
    headshots: u32,
    damage: u32,
}

type MatchEvents = BTreeMap<String, PlayerTimelineEvents>;

// Recordings can extend past round_end. Index before filtering competitive rounds.
pub(crate) fn collect_timeline_events(
    parsed: &[ParsedEvent],
    tick_rate: f64,
    observed_identities: &PlayerIdentities,
) -> MatchEvents {
    let identities = collect_identities(parsed, observed_identities);
    let mut timeline = MatchEvents::new();
    for raw in parsed {
        // Shots are indexed without copying their full raw payload into the match feed.
        if raw.name == "weapon_fire" {
            if field_string(&raw.fields, &["weapon"])
                .as_deref()
                .and_then(crate::replay_weapon_fire::firearm)
                .is_some()
                && let Some(player) = canonical_player_id(
                    field_string(
                        &raw.fields,
                        &["user_steamid", "user_xuid", "userid", "user_id"],
                    )
                    .as_deref(),
                    &identities,
                )
            {
                timeline.entry(player).or_default().shots.push(raw.tick);
            }
            continue;
        }
        if raw.name == "player_death" {
            let event = timeline_event(raw, EventKind::Kill, tick_rate, &identities);
            if let Some(victim) = &event.target {
                timeline
                    .entry(victim.clone())
                    .or_default()
                    .deaths
                    .push(event.tick);
            }
            if let Some(attacker) = &event.actor
                && event.actor != event.target
            {
                timeline
                    .entry(attacker.clone())
                    .or_default()
                    .kills
                    .push(event.tick);
            }
        }
    }
    for events in timeline.values_mut() {
        events.shots.sort_unstable();
        events.kills.sort_unstable();
        events.deaths.sort_unstable();
    }
    timeline
}

pub(crate) fn build_rounds_and_players(
    parsed: &[ParsedEvent],
    tick_rate: f64,
    observed_identities: &PlayerIdentities,
) -> DemoResult<(Vec<RoundSummary>, Vec<PlayerStats>)> {
    let identities = collect_identities(parsed, observed_identities);
    let mut players: BTreeMap<String, PlayerAccumulator> = BTreeMap::new();
    let mut current_teams = HashMap::new();
    let mut rounds = Vec::new();
    let mut current: Option<RoundSummary> = None;
    let mut t_score = 0_u32;
    let mut ct_score = 0_u32;

    for raw in parsed {
        update_team_assignment(raw, &identities, &mut current_teams, &mut players);
        if raw.name == "round_start" {
            if let Some(previous) = current.take() {
                rounds.push(previous);
            }
            current = Some(RoundSummary {
                number: u32::try_from(rounds.len() + 1).unwrap_or(u32::MAX),
                start_tick: raw.tick,
                end_tick: raw.tick,
                winner: String::new(),
                reason: String::new(),
                team_a_score: t_score,
                team_b_score: ct_score,
                events: vec![timeline_event(
                    raw,
                    EventKind::RoundStart,
                    tick_rate,
                    &identities,
                )],
            });
            continue;
        }
        let Some(round) = current.as_mut() else {
            continue;
        };
        let kind = match raw.name.as_str() {
            "round_end" => EventKind::RoundEnd,
            "player_death" => EventKind::Kill,
            "player_hurt" => EventKind::Damage,
            "bomb_planted" => EventKind::BombPlant,
            "bomb_defused" => EventKind::BombDefuse,
            "bomb_exploded" => EventKind::BombExplode,
            "item_purchase" => EventKind::Purchase,
            "grenade_thrown"
            | "hegrenade_detonate"
            | "flashbang_detonate"
            | "smokegrenade_detonate"
            | "smokegrenade_expired"
            | "decoy_started"
            | "decoy_detonate"
            | "inferno_startburn"
            | "inferno_expire"
            | "player_blind" => EventKind::Grenade,
            _ => continue,
        };
        let event = timeline_event(raw, kind, tick_rate, &identities);
        update_players(
            &mut players,
            &event,
            &raw.fields,
            &identities,
            &mut current_teams,
        );
        round.end_tick = raw.tick;
        if kind == EventKind::RoundEnd {
            let winner_code = field_i64(&raw.fields, &["winner", "winner_team"]);
            let winner = winner_code
                .and_then(team_side)
                .or_else(|| {
                    field_string(&raw.fields, &["winner_name"])
                        .as_deref()
                        .and_then(normalize_team_side)
                })
                .unwrap_or_default();
            winner.clone_into(&mut round.winner);
            round.reason = field_string(&raw.fields, &["reason", "message"]).unwrap_or_default();
            match round.winner.as_str() {
                "T" => t_score = t_score.saturating_add(1),
                "CT" => ct_score = ct_score.saturating_add(1),
                _ => {}
            }
            round.team_a_score = t_score;
            round.team_b_score = ct_score;
        }
        round.events.push(event);
        if kind == EventKind::RoundEnd {
            rounds.push(current.take().expect("round exists"));
        }
    }
    if let Some(round) = current {
        rounds.push(round);
    }
    if rounds.is_empty() {
        return Err(DemoError::Parse(
            "no competitive rounds were decoded".to_owned(),
        ));
    }
    let round_count = u32::try_from(rounds.len()).unwrap_or(u32::MAX).max(1);
    let spectator_slots = resolved_spectator_slots(&identities);
    let players = players
        .into_values()
        .map(|player| PlayerStats {
            spectator_slot: spectator_slots.get(&player.id).copied(),
            steam_id: player.id,
            name: player.name,
            team: player.team,
            kills: player.kills,
            deaths: player.deaths,
            assists: player.assists,
            headshots: player.headshots,
            damage: player.damage,
            adr: f64::from(player.damage) / f64::from(round_count),
            kill_death_ratio: f64::from(player.kills) / f64::from(player.deaths.max(1)),
            score: i32::try_from(player.kills.saturating_mul(2)).unwrap_or(i32::MAX)
                - i32::try_from(player.deaths).unwrap_or(i32::MAX),
        })
        .collect();
    Ok((rounds, players))
}

pub(crate) fn timeline_event(
    raw: &ParsedEvent,
    kind: EventKind,
    tick_rate: f64,
    identities: &PlayerIdentities,
) -> TimelineEvent {
    let actor_keys: &[&str] =
        if matches!(kind, EventKind::Kill | EventKind::Damage) || raw.name == "player_blind" {
            &[
                "attacker_steamid",
                "attacker_xuid",
                "attacker",
                "attackerid",
            ]
        } else {
            &[
                "steamid",
                "xuid",
                "user_steamid",
                "user_xuid",
                "userid",
                "user_id",
                "player",
            ]
        };
    let target_keys: &[&str] =
        if matches!(kind, EventKind::Kill | EventKind::Damage) || raw.name == "player_blind" {
            &[
                "victim_steamid",
                "victim_xuid",
                "user_steamid",
                "user_xuid",
                "userid",
                "user_id",
                "victim",
            ]
        } else {
            &[]
        };
    let raw_actor = field_string(&raw.fields, actor_keys);
    let raw_target = field_string(&raw.fields, target_keys);
    let actor = canonical_player_id(raw_actor.as_deref(), identities);
    let target = canonical_player_id(raw_target.as_deref(), identities);
    let position = match (
        field_f64(&raw.fields, &["x", "pos_x"]),
        field_f64(&raw.fields, &["y", "pos_y"]),
        field_f64(&raw.fields, &["z", "pos_z"]),
    ) {
        (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => {
            Some([x, y, z])
        }
        _ => None,
    };
    let weapon_keys: &[&str] = if kind == EventKind::Purchase {
        &["item_name", "weapon", "weapon_name"]
    } else {
        &["weapon", "weapon_name"]
    };
    TimelineEvent {
        id: format!("{}-{}-{}", raw.name, raw.tick, raw.sequence),
        tick: raw.tick,
        seconds: f64::from(u32::try_from(raw.tick).unwrap_or(u32::MAX)) / tick_rate,
        kind,
        actor,
        target,
        weapon: field_string(&raw.fields, weapon_keys),
        headshot: field_bool(&raw.fields, &["headshot"]),
        penetrated: field_bool(&raw.fields, &["penetrated"])
            || field_i64(&raw.fields, &["penetrated"]).is_some_and(|value| value > 0),
        position,
        detail: Value::Object(raw.fields.clone()),
    }
}

fn update_players(
    players: &mut BTreeMap<String, PlayerAccumulator>,
    event: &TimelineEvent,
    fields: &Map<String, Value>,
    identities: &PlayerIdentities,
    current_teams: &mut HashMap<String, String>,
) {
    if let Some(actor) = event.actor.as_ref() {
        let player = player_entry(players, actor, identities);
        if let Some(team) = field_i64(
            fields,
            &["attackerteam", "attacker_team", "attacker_team_num"],
        )
        .and_then(team_side)
        {
            team.clone_into(&mut player.team);
            current_teams.insert(actor.clone(), team.to_owned());
        } else if let Some(team) = current_teams.get(actor) {
            player.team.clone_from(team);
        }
        match event.kind {
            EventKind::Kill => {
                player.kills = player.kills.saturating_add(1);
                if event.headshot {
                    player.headshots = player.headshots.saturating_add(1);
                }
            }
            EventKind::Damage => {
                let damage = field_i64(fields, &["dmg_health", "damage"])
                    .and_then(|value| u32::try_from(value.max(0)).ok())
                    .unwrap_or(0);
                player.damage = player.damage.saturating_add(damage);
            }
            _ => {}
        }
    }
    if event.kind == EventKind::Kill {
        if let Some(target) = event.target.as_ref() {
            let player = player_entry(players, target, identities);
            if let Some(team) = field_i64(
                fields,
                &["userteam", "victimteam", "user_team_num", "victim_team_num"],
            )
            .and_then(team_side)
            {
                team.clone_into(&mut player.team);
                current_teams.insert(target.clone(), team.to_owned());
            } else if let Some(team) = current_teams.get(target) {
                player.team.clone_from(team);
            }
            player.deaths = player.deaths.saturating_add(1);
        }
        let raw_assister = field_string(fields, &["assister_steamid", "assister_xuid", "assister"]);
        if let Some(assister) = canonical_player_id(raw_assister.as_deref(), identities) {
            let player = player_entry(players, &assister, identities);
            if let Some(team) =
                field_i64(fields, &["assisterteam", "assister_team_num"]).and_then(team_side)
            {
                team.clone_into(&mut player.team);
                current_teams.insert(assister.clone(), team.to_owned());
            } else if let Some(team) = current_teams.get(&assister) {
                player.team.clone_from(team);
            }
            player.assists = player.assists.saturating_add(1);
        }
    }
}

fn update_team_assignment(
    event: &ParsedEvent,
    identities: &PlayerIdentities,
    current_teams: &mut HashMap<String, String>,
    players: &mut BTreeMap<String, PlayerAccumulator>,
) {
    if !matches!(event.name.as_str(), "player_team" | "player_spawn") {
        return;
    }
    let raw_player_id = field_string(
        &event.fields,
        &["steamid", "xuid", "userid", "user_id", "player"],
    );
    let Some(player_id) = canonical_player_id(raw_player_id.as_deref(), identities) else {
        return;
    };
    let Some(team_number) = field_i64(&event.fields, &["team", "teamid", "team_num", "teamnum"])
    else {
        return;
    };
    if let Some(team) = team_side(team_number) {
        current_teams.insert(player_id.clone(), team.to_owned());
        team.clone_into(&mut player_entry(players, &player_id, identities).team);
    } else {
        current_teams.remove(&player_id);
        if let Some(player) = players.get_mut(&player_id) {
            player.team.clear();
        }
    }
}

fn player_entry<'a>(
    players: &'a mut BTreeMap<String, PlayerAccumulator>,
    id: &str,
    identities: &PlayerIdentities,
) -> &'a mut PlayerAccumulator {
    players
        .entry(id.to_owned())
        .or_insert_with(|| PlayerAccumulator {
            id: id.to_owned(),
            name: identities
                .get(id)
                .map_or_else(|| id.to_owned(), |identity| identity.name.clone()),
            ..PlayerAccumulator::default()
        })
}

pub(crate) fn build_teams(players: &[PlayerStats], rounds: &[RoundSummary]) -> Vec<TeamSummary> {
    let (t_score, ct_score) = rounds
        .last()
        .map_or((0, 0), |round| (round.team_a_score, round.team_b_score));
    [("T", "T", t_score), ("CT", "CT", ct_score)]
        .into_iter()
        .map(|(name, side, score)| TeamSummary {
            name: name.to_owned(),
            side: side.to_owned(),
            score,
            players: players
                .iter()
                .filter(|player| player.team == name)
                .map(|player| player.steam_id.clone())
                .collect(),
        })
        .collect()
}
