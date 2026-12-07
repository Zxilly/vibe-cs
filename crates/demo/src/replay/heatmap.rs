use std::collections::HashMap;

use vibe_cs_domain::{EventKind, HeatPoint, ReplayFrame, RoundSummary, TimelineEvent};

use super::detail_f64;
use crate::{
    DemoError, DemoResult,
    entity_replay::{embedded_entity_replay, entity_replay_unavailable_reason},
};

fn detail_position(event: &TimelineEvent, role: &str) -> Option<[f64; 3]> {
    let position = [
        detail_f64(event, &[&format!("{role}_X")])?,
        detail_f64(event, &[&format!("{role}_Y")])?,
        detail_f64(event, &[&format!("{role}_Z")])?,
    ];
    position
        .iter()
        .all(|coordinate| coordinate.is_finite())
        .then_some(position)
}

fn combat_target_position(event: &TimelineEvent, generic: [f64; 3]) -> Option<[f64; 3]> {
    detail_position(event, "user").or_else(|| {
        let has_attacker_position = ["attacker_X", "attacker_Y", "attacker_Z"]
            .into_iter()
            .any(|key| event.detail.get(key).is_some());
        (!has_attacker_position).then_some(generic)
    })
}

/// Builds an evidence-based heat map from event coordinates only.
///
/// # Errors
///
/// Returns an unavailable error when no event contains world coordinates.
pub fn heatmap_from_events(events: &[TimelineEvent]) -> DemoResult<Vec<HeatPoint>> {
    let points = heat_points_from_events(events, None)?;
    require_heat_points(points, events)
}

/// Builds round-scoped heat evidence while retaining the authoritative round
/// number carried by the stored analysis.
///
/// # Errors
///
/// Returns an unavailable error when no round contains trustworthy world
/// coordinates, or when embedded entity evidence is invalid.
pub fn heatmap_from_rounds(rounds: &[RoundSummary]) -> DemoResult<Vec<HeatPoint>> {
    let mut points = Vec::new();
    for round in rounds {
        points.extend(heat_points_from_events(&round.events, Some(round.number))?);
    }
    let events = rounds
        .iter()
        .flat_map(|round| round.events.iter())
        .cloned()
        .collect::<Vec<_>>();
    require_heat_points(points, &events)
}

fn heat_points_from_events(
    events: &[TimelineEvent],
    round_number: Option<u32>,
) -> DemoResult<Vec<HeatPoint>> {
    let entity_frames =
        embedded_entity_replay(events).map_err(|reason| DemoError::Unavailable {
            capability: "heat map",
            reason,
        })?;
    let mut points = movement_heat_points(&entity_frames, round_number);
    let mut ordered_events = events.iter().collect::<Vec<_>>();
    ordered_events.sort_by_key(|event| event.tick);
    let mut round_roster = HashMap::new();
    for event in ordered_events {
        if event.kind == EventKind::RoundStart {
            round_roster = event_round_roster(event).unwrap_or_default();
        }
        points.extend(event_heat_points(event, round_number, &round_roster));
    }
    Ok(points)
}

fn require_heat_points(
    points: Vec<HeatPoint>,
    events: &[TimelineEvent],
) -> DemoResult<Vec<HeatPoint>> {
    if points.is_empty() {
        let reason = entity_replay_unavailable_reason(events).map_or_else(
            || "the selected events contain no world coordinates".to_owned(),
            |entity_reason| {
                format!(
                    "entity snapshots are unavailable ({entity_reason}); the selected events contain no world coordinates"
                )
            },
        );
        Err(DemoError::Unavailable {
            capability: "heat map",
            reason,
        })
    } else {
        Ok(points)
    }
}

fn event_heat_points(
    event: &TimelineEvent,
    round_number: Option<u32>,
    round_roster: &HashMap<String, String>,
) -> Vec<HeatPoint> {
    if event.kind == EventKind::Kill {
        let mut points = Vec::with_capacity(2);
        if let (Some(player_id), Some([x, y, z])) =
            (event.actor.as_deref(), detail_position(event, "attacker"))
        {
            points.push(HeatPoint {
                id: heat_point_id(round_number, event, "kill", Some(player_id)),
                round: round_number,
                tick: event.tick,
                x,
                y,
                weight: 1.0,
                floor: floor_index(z),
                kind: "kill".to_owned(),
                player_id: Some(player_id.to_owned()),
                side: detail_team(
                    event,
                    &[
                        "actor_team",
                        "attacker_team",
                        "attackerteam",
                        "attacker_team_num",
                    ],
                )
                .or_else(|| roster_team(round_roster, event.actor.as_deref())),
                event_kind: Some("kill".to_owned()),
            });
        }
        if let (Some(player_id), Some([x, y, z])) = (
            event.target.as_deref(),
            event
                .position
                .and_then(|generic| combat_target_position(event, generic)),
        ) {
            points.push(HeatPoint {
                id: heat_point_id(round_number, event, "death", Some(player_id)),
                round: round_number,
                tick: event.tick,
                x,
                y,
                weight: 1.0,
                floor: floor_index(z),
                kind: "death".to_owned(),
                player_id: Some(player_id.to_owned()),
                side: detail_team(
                    event,
                    &[
                        "target_team",
                        "victim_team",
                        "user_team",
                        "userteam",
                        "victimteam",
                        "user_team_num",
                        "victim_team_num",
                    ],
                )
                .or_else(|| roster_team(round_roster, event.target.as_deref())),
                event_kind: Some("death".to_owned()),
            });
        }
        return points;
    }

    let Some(generic) = event.position else {
        return Vec::new();
    };
    let Some([x, y, z]) = (match event.kind {
        EventKind::Damage => combat_target_position(event, generic),
        _ => Some(generic),
    }) else {
        return Vec::new();
    };
    let weight = match event.kind {
        EventKind::Damage => 0.35,
        EventKind::BombPlant | EventKind::BombDefuse | EventKind::BombExplode => 0.8,
        EventKind::Grenade => 0.45,
        _ => 0.15,
    };
    let player_id = match event.kind {
        EventKind::Kill | EventKind::Damage => event.target.clone(),
        _ => event.actor.clone(),
    };
    if event.kind == EventKind::Damage && player_id.is_none() {
        return Vec::new();
    }
    let event_kind = format!("{:?}", event.kind).to_ascii_lowercase();
    vec![HeatPoint {
        id: heat_point_id(round_number, event, &event_kind, player_id.as_deref()),
        round: round_number,
        tick: event.tick,
        x,
        y,
        weight,
        floor: floor_index(z),
        kind: event_kind.clone(),
        player_id,
        side: match event.kind {
            EventKind::Kill | EventKind::Damage => detail_team(
                event,
                &[
                    "target_team",
                    "victim_team",
                    "user_team",
                    "userteam",
                    "victimteam",
                    "user_team_num",
                    "victim_team_num",
                    "team",
                ],
            )
            .or_else(|| roster_team(round_roster, event.target.as_deref())),
            _ => detail_team(
                event,
                &[
                    "actor_team",
                    "attacker_team",
                    "attackerteam",
                    "attacker_team_num",
                    "user_team",
                    "userteam",
                    "user_team_num",
                    "team",
                ],
            )
            .or_else(|| roster_team(round_roster, event.actor.as_deref())),
        },
        event_kind: Some(event_kind),
    }]
}

fn heat_point_id(
    round_number: Option<u32>,
    event: &TimelineEvent,
    role: &str,
    player_id: Option<&str>,
) -> String {
    let round = round_number.map_or_else(|| "unknown".to_owned(), |value| value.to_string());
    player_id.map_or_else(
        || format!("round:{round}/event:{}/{role}", event.id),
        |player_id| format!("round:{round}/event:{}/{role}:{player_id}", event.id),
    )
}

fn event_round_roster(event: &TimelineEvent) -> Option<HashMap<String, String>> {
    event
        .detail
        .get("_round_roster")?
        .as_object()?
        .iter()
        .filter_map(|(player, side)| {
            normalized_team(side.as_str()?).map(|side| (player.clone(), side.to_owned()))
        })
        .collect::<HashMap<_, _>>()
        .into()
}

fn roster_team(round_roster: &HashMap<String, String>, player_id: Option<&str>) -> Option<String> {
    player_id.and_then(|player_id| round_roster.get(player_id).cloned())
}

pub(super) fn movement_heat_points(
    frames: &[ReplayFrame],
    round_number: Option<u32>,
) -> Vec<HeatPoint> {
    let mut last_positions = HashMap::<String, [f64; 3]>::new();
    let mut points = Vec::new();
    for frame in frames {
        for player in &frame.players {
            if !player.alive {
                last_positions.remove(&player.id);
                continue;
            }
            let moved = last_positions.get(&player.id).is_none_or(|previous| {
                previous
                    .iter()
                    .zip(player.position)
                    .map(|(previous, current)| (current - previous).powi(2))
                    .sum::<f64>()
                    > 0.25
            });
            last_positions.insert(player.id.clone(), player.position);
            if moved {
                let round =
                    round_number.map_or_else(|| "unknown".to_owned(), |value| value.to_string());
                points.push(HeatPoint {
                    id: format!("round:{round}/frame:{}/movement:{}", frame.tick, player.id),
                    round: round_number,
                    tick: frame.tick,
                    x: player.position[0],
                    y: player.position[1],
                    weight: 0.2,
                    floor: floor_index(player.position[2]),
                    kind: "movement".to_owned(),
                    player_id: Some(player.id.clone()),
                    side: normalized_team(&player.team).map(str::to_owned),
                    event_kind: Some("movement".to_owned()),
                });
            }
        }
    }
    points
}

#[allow(clippy::cast_possible_truncation)]
fn floor_index(z: f64) -> i32 {
    (z / 256.0)
        .floor()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

fn detail_team(event: &TimelineEvent, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        let value = event.detail.get(*key)?;
        let raw = value
            .as_str()
            .map(str::to_owned)
            .or_else(|| value.as_i64().map(|number| number.to_string()))?;
        normalized_team(&raw).map(str::to_owned)
    })
}

fn normalized_team(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "2" | "T" | "TERRORIST" | "TERRORISTS" => Some("T"),
        "3" | "CT" | "COUNTER-TERRORIST" | "COUNTER-TERRORISTS" | "COUNTERTERRORIST" => Some("CT"),
        _ => None,
    }
}
