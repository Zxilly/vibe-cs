use std::collections::{BTreeMap, HashMap, VecDeque};

use vibe_cs_domain::{
    EventKind, HeatPoint, ReplayBomb, ReplayFrame, ReplayProjectile, RoundSummary, TimelineEvent,
};

use crate::entity_replay::{embedded_entity_replay, entity_replay_unavailable_reason};
use crate::replay_projectiles::{InfernoFlames, SmokeEvidence, SmokeVolumes};
use crate::{DemoError, DemoResult};

const MAXIMUM_REPLAY_EFFECTS_PER_FRAME: usize = 512;
const MAXIMUM_REPLAY_EFFECT_RECORDS: usize = vibe_cs_domain::REPLAY_MAX_EFFECT_RECORDS;

fn checked_record_total(
    current: usize,
    additional: usize,
    resource: &'static str,
    limit: usize,
) -> DemoResult<usize> {
    let actual = current.saturating_add(additional);
    if actual > limit {
        Err(DemoError::ParserResourceLimit {
            resource: resource.to_owned(),
            limit,
            actual,
        })
    } else {
        Ok(actual)
    }
}

#[derive(Debug, Clone)]
struct EffectInterval {
    id: String,
    owner_id: Option<String>,
    kind: String,
    position: [f64; 3],
    start_tick: u64,
    end_tick: u64,
    radius: Option<f64>,
    masks_vision: bool,
    /// Entity index of the effect's networked entity (`CInferno` for fire).
    entity: Option<u64>,
    inferno_serial: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
enum EffectSignal {
    PersistentStart(&'static str),
    PersistentEnd(&'static str),
    Instant(&'static str, f64),
    Ignore,
    Exact,
}

pub(crate) fn apply_replay_state(
    frames: &mut [ReplayFrame],
    events: &[TimelineEvent],
    inferno_flames: &InfernoFlames,
    smoke_evidence: &SmokeEvidence,
) -> DemoResult<()> {
    frames.sort_by_key(|frame| frame.tick);
    apply_projectile_lifecycles(frames, events, inferno_flames, smoke_evidence)?;
    apply_bomb_state(frames, events);
    Ok(())
}

fn apply_projectile_lifecycles(
    frames: &mut [ReplayFrame],
    events: &[TimelineEvent],
    inferno_flames: &InfernoFlames,
    smoke_evidence: &SmokeEvidence,
) -> DemoResult<()> {
    let mut intervals = effect_intervals(events);
    retain_network_smoke(&mut intervals, &smoke_evidence.volumes);
    retain_network_inferno(&mut intervals, frames, inferno_flames);
    intervals.sort_by_key(|effect| effect.start_tick);
    let mut next = 0;
    let mut active = Vec::<EffectInterval>::new();
    let mut effect_records = 0;
    for frame in frames {
        while next < intervals.len() && intervals[next].start_tick <= frame.tick {
            active.push(intervals[next].clone());
            next += 1;
        }
        active.retain(|effect| effect.end_tick >= frame.tick);
        if active.len() + frame.projectiles.len() > MAXIMUM_REPLAY_EFFECTS_PER_FRAME {
            return Err(DemoError::ParserResourceLimit {
                resource: "replay_effects_per_frame".to_owned(),
                limit: MAXIMUM_REPLAY_EFFECTS_PER_FRAME,
                actual: active.len() + frame.projectiles.len(),
            });
        }
        effect_records = checked_record_total(
            effect_records,
            active.len() + frame.projectiles.len(),
            "replay_effect_records",
            MAXIMUM_REPLAY_EFFECT_RECORDS,
        )?;
        let tick = frame.tick;
        frame.projectiles.extend(active.iter().filter_map(|effect| {
            let smoke_entity = effect.entity.filter(|_| effect.kind == "smoke");
            let smoke = smoke_entity
                .and_then(|entity| smoke_evidence.volumes.get(&entity))
                .and_then(|volumes| volumes.range(effect.start_tick..=tick).next_back())
                .map(|(_, volume)| volume);
            let inferno = effect
                .entity
                .filter(|_| effect.kind == "inferno")
                .and_then(|entity| inferno_flames.get(&(tick, entity)));
            if effect.inferno_serial.is_some_and(|serial| {
                inferno.is_none_or(|sample| {
                    sample.serial != serial
                        || sample
                            .start_tick
                            .is_some_and(|start| start != effect.start_tick)
                })
            }) {
                return None;
            }
            Some(ReplayProjectile {
                id: effect.id.clone(),
                owner_id: effect.owner_id.clone(),
                phase: vibe_cs_domain::ReplayProjectilePhase::Effect,
                start_tick: effect.start_tick,
                end_tick: effect.end_tick,
                kind: match inferno.and_then(|sample| sample.incendiary) {
                    Some(false) => "molotov".to_owned(),
                    Some(true) => "incendiary".to_owned(),
                    None => effect.kind.clone(),
                },
                position: smoke.map_or(effect.position, |volume| volume.origin),
                active: true,
                radius: effect.radius.or(match effect.kind.as_str() {
                    "smoke" => Some(144.0),
                    "inferno" => Some(150.0),
                    _ => None,
                }),
                masks_vision: effect.masks_vision,
                flames: inferno.map_or_else(Vec::new, |sample| sample.positions.clone()),
                smoke_field: smoke.and_then(|volume| volume.field.clone()),
                smoke_color: smoke_entity
                    .and_then(|entity| smoke_evidence.colors.get(&(tick, entity)))
                    .copied(),
            })
        }));
        frame.projectiles.sort_by(|left, right| {
            left.kind
                .cmp(&right.kind)
                .then_with(|| left.position[0].total_cmp(&right.position[0]))
                .then_with(|| left.position[1].total_cmp(&right.position[1]))
        });
    }
    Ok(())
}

/// Round ranges and interrupted demos can omit the expiry event. A live
/// projectile with recorded smoke journal data identifies those samples.
fn retain_network_smoke(intervals: &mut Vec<EffectInterval>, volumes: &SmokeVolumes) {
    for (&entity, samples) in volumes {
        let mut groups: Vec<(&u64, &crate::replay_projectiles::SmokeVolume, u64)> = Vec::new();
        for (tick, volume) in samples {
            if let Some((_, first, end)) = groups.last_mut()
                && first.serial == volume.serial
            {
                *end = volume.observed_until;
            } else {
                groups.push((tick, volume, volume.observed_until));
            }
        }
        for (&tick, volume, end_tick) in groups {
            if intervals.iter().any(|effect| {
                effect.kind == "smoke"
                    && effect.entity == Some(entity)
                    && effect.start_tick <= tick
                    && tick <= effect.end_tick
            }) {
                continue;
            }
            if let Some(effect) = intervals
                .iter_mut()
                .filter(|effect| {
                    effect.kind == "smoke_event"
                        && effect.entity == Some(entity)
                        && (effect.start_tick..=effect.start_tick.saturating_add(128))
                            .contains(&tick)
                })
                .max_by_key(|effect| effect.start_tick)
            {
                "smoke".clone_into(&mut effect.kind);
                effect.end_tick = end_tick;
                effect.masks_vision = true;
            } else {
                intervals.push(EffectInterval {
                    id: format!("smoke-volume:{entity}:{}", volume.serial),
                    owner_id: volume.owner.clone(),
                    kind: "smoke".to_owned(),
                    position: volume.origin,
                    start_tick: tick,
                    end_tick,
                    radius: Some(144.0),
                    masks_vision: true,
                    entity: Some(entity),
                    inferno_serial: None,
                });
            }
        }
    }
}

struct ObservedInferno {
    first_tick: u64,
    first_run_end: u64,
    first_run_end_index: usize,
    last_tick: u64,
    position: [f64; 3],
}

/// A fire may still burn during a round transition without a usable event
/// pair. Restore only its first contiguous run of positive selected samples,
/// with a native ignition as the lifetime anchor.
fn retain_network_inferno(
    intervals: &mut Vec<EffectInterval>,
    frames: &[ReplayFrame],
    burning_samples: &InfernoFlames,
) {
    if burning_samples.is_empty() {
        return;
    }
    let mut observed = BTreeMap::new();
    for (sample_index, frame) in frames.iter().enumerate() {
        let tick = frame.tick;
        for (&(_, entity), fire) in burning_samples.range((tick, 0)..=(tick, u64::MAX)) {
            let run = observed
                .entry((entity, fire.serial, fire.start_tick))
                .or_insert_with(|| ObservedInferno {
                    first_tick: tick,
                    first_run_end: tick,
                    first_run_end_index: sample_index,
                    last_tick: tick,
                    position: fire.positions[0],
                });
            if run.first_run_end_index + 1 == sample_index {
                run.first_run_end_index = sample_index;
                run.first_run_end = tick;
            }
            run.last_tick = tick;
        }
    }
    let event_intervals = intervals.len();
    for ((entity, serial, native_start), run) in observed {
        let existing = &mut intervals[..event_intervals];
        if let Some(paired) = existing.iter_mut().find(|effect| {
            effect.kind == "inferno"
                && effect.entity == Some(entity)
                && effect
                    .inferno_serial
                    .is_none_or(|previous| previous == serial)
                && native_start.map_or(
                    effect.start_tick <= run.last_tick && run.first_tick <= effect.end_tick,
                    |start| start == effect.start_tick,
                )
        }) {
            paired.inferno_serial = Some(serial);
            continue;
        }
        let Some(start_tick) = native_start else {
            continue;
        };
        let mut fire = EffectInterval {
            id: format!("inferno-volume:{entity}:{serial}"),
            owner_id: None,
            kind: "inferno".to_owned(),
            position: run.position,
            start_tick,
            end_tick: run.first_run_end,
            radius: None,
            masks_vision: false,
            entity: Some(entity),
            inferno_serial: Some(serial),
        };
        if let Some(start) = existing.iter_mut().find(|effect| {
            effect.kind == "inferno_event"
                && effect.entity == Some(entity)
                && effect.start_tick == start_tick
        }) {
            fire.owner_id = start.owner_id.take();
            fire.position = start.position;
            fire.radius = start.radius;
            *start = fire;
        } else {
            intervals.push(fire);
        }
    }
}

fn effect_intervals(events: &[TimelineEvent]) -> Vec<EffectInterval> {
    let tick_rate = evidence_tick_rate(events);
    let mut ordered = events.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|event| (event.tick, event.kind != EventKind::RoundStart));

    let mut pending = HashMap::<(String, String), VecDeque<&TimelineEvent>>::new();
    let mut intervals = Vec::new();
    for event in ordered {
        if event.kind == EventKind::RoundStart {
            drain_pending_effects(&mut pending, &mut intervals);
            continue;
        }
        if event.kind != EventKind::Grenade {
            continue;
        }
        match effect_signal(event) {
            EffectSignal::PersistentStart(kind) => {
                if let Some(key) = lifecycle_key(event) {
                    pending
                        .entry((kind.to_owned(), key))
                        .or_default()
                        .push_back(event);
                }
            }
            EffectSignal::PersistentEnd(kind) => {
                let Some(key) = lifecycle_key(event) else {
                    continue;
                };
                let map_key = (kind.to_owned(), key);
                let Some(starts) = pending.get_mut(&map_key) else {
                    continue;
                };
                if let Some(start) = starts.pop_front()
                    && let Some(position) = valid_position(start)
                {
                    intervals.push(EffectInterval {
                        id: effect_id(start, kind),
                        owner_id: start.actor.clone(),
                        kind: kind.to_owned(),
                        position,
                        start_tick: start.tick,
                        end_tick: event.tick.saturating_sub(1).max(start.tick),
                        radius: effect_radius(start),
                        masks_vision: kind == "smoke",
                        entity: detail_entity(start),
                        inferno_serial: None,
                    });
                }
                if starts.is_empty() {
                    pending.remove(&map_key);
                }
            }
            EffectSignal::Instant(kind, seconds) => {
                if let Some(position) = valid_position(event) {
                    let window_ticks = tick_rate.map_or(0, |rate| {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let ticks = (rate * seconds).round() as u64;
                        ticks
                    });
                    intervals.push(EffectInterval {
                        id: effect_id(event, kind),
                        owner_id: event.actor.clone(),
                        kind: kind.to_owned(),
                        position,
                        start_tick: event.tick,
                        end_tick: event.tick.saturating_add(window_ticks),
                        radius: effect_radius(event),
                        masks_vision: false,
                        entity: detail_entity(event),
                        inferno_serial: None,
                    });
                }
            }
            EffectSignal::Exact => {
                if let Some(position) = valid_position(event) {
                    intervals.push(EffectInterval {
                        id: effect_id(event, &canonical_weapon_kind(event)),
                        owner_id: event.actor.clone(),
                        kind: canonical_weapon_kind(event),
                        position,
                        start_tick: event.tick,
                        end_tick: event.tick,
                        radius: effect_radius(event),
                        masks_vision: false,
                        entity: detail_entity(event),
                        inferno_serial: None,
                    });
                }
            }
            EffectSignal::Ignore => {}
        }
    }

    drain_pending_effects(&mut pending, &mut intervals);
    intervals
}

fn drain_pending_effects(
    pending: &mut HashMap<(String, String), VecDeque<&TimelineEvent>>,
    intervals: &mut Vec<EffectInterval>,
) {
    for ((kind, _), starts) in pending.drain() {
        for start in starts {
            if let Some(position) = valid_position(start) {
                intervals.push(EffectInterval {
                    id: effect_id(start, &kind),
                    owner_id: start.actor.clone(),
                    kind: format!("{kind}_event"),
                    position,
                    start_tick: start.tick,
                    end_tick: start.tick,
                    radius: effect_radius(start),
                    masks_vision: false,
                    entity: detail_entity(start),
                    inferno_serial: None,
                });
            }
        }
    }
}

fn detail_entity(event: &TimelineEvent) -> Option<u64> {
    let value = event.detail.get("entityid")?;
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
}

fn effect_radius(event: &TimelineEvent) -> Option<f64> {
    detail_f64(
        event,
        &["radius", "effect_radius", "smoke_radius", "inferno_radius"],
    )
    .filter(|radius| (0.0..=4096.0).contains(radius))
}

pub(crate) fn round_boundary(tick: u64, tick_rate: f64) -> DemoResult<TimelineEvent> {
    Ok(TimelineEvent {
        id: format!("round_start-{tick}-producer"),
        tick,
        seconds: f64::from(
            u32::try_from(tick)
                .map_err(|_| DemoError::MetadataUnavailable("round boundary tick"))?,
        ) / tick_rate,
        kind: EventKind::RoundStart,
        actor: None,
        target: None,
        weapon: None,
        headshot: false,
        penetrated: false,
        position: None,
        detail: serde_json::json!({}),
    })
}

fn effect_id(event: &TimelineEvent, kind: &str) -> String {
    format!(
        "effect:{kind}:{}:{}",
        lifecycle_key(event).unwrap_or_else(|| event.id.clone()),
        event.tick
    )
}

fn effect_signal(event: &TimelineEvent) -> EffectSignal {
    if event.id.starts_with("smokegrenade_detonate-") {
        EffectSignal::PersistentStart("smoke")
    } else if event.id.starts_with("smokegrenade_expired-") {
        EffectSignal::PersistentEnd("smoke")
    } else if event.id.starts_with("inferno_startburn-") {
        EffectSignal::PersistentStart("inferno")
    } else if event.id.starts_with("inferno_expire-") {
        EffectSignal::PersistentEnd("inferno")
    } else if event.id.starts_with("decoy_started-") {
        EffectSignal::PersistentStart("decoy")
    } else if event.id.starts_with("decoy_detonate-") {
        EffectSignal::PersistentEnd("decoy")
    } else if event.id.starts_with("hegrenade_detonate-") {
        EffectSignal::Instant("he", 0.35)
    } else if event.id.starts_with("flashbang_detonate-") {
        // explosion_flashbang.vpcf decays after a quarter second.
        EffectSignal::Instant("flash", 0.25)
    } else if event.id.starts_with("grenade_thrown-") || event.id.starts_with("player_blind-") {
        EffectSignal::Ignore
    } else {
        EffectSignal::Exact
    }
}

fn canonical_weapon_kind(event: &TimelineEvent) -> String {
    let weapon = event
        .weapon
        .as_deref()
        .unwrap_or("grenade")
        .to_ascii_lowercase();
    if weapon.contains("smoke") {
        "smoke_event".to_owned()
    } else if weapon.contains("molotov")
        || weapon.contains("incendiary")
        || weapon.contains("inferno")
        || weapon.contains("fire")
    {
        "inferno_event".to_owned()
    } else if weapon.contains("decoy") {
        "decoy_event".to_owned()
    } else if weapon.contains("flash") {
        "flash".to_owned()
    } else if weapon.contains("hegrenade") || weapon == "he" {
        "he".to_owned()
    } else {
        "grenade_event".to_owned()
    }
}

#[allow(
    clippy::float_cmp,
    reason = "duplicate observations require exact finite coordinates"
)]
pub(crate) fn he_detonations(
    events: &[TimelineEvent],
    start: u64,
    end: u64,
    tick_rate: f64,
) -> DemoResult<Vec<vibe_cs_domain::ReplayHeDetonation>> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let earliest = start
        .saturating_sub((vibe_cs_domain::REPLAY_HE_LOOKBACK_SECONDS * tick_rate).ceil() as u64);
    let mut rows = std::collections::BTreeMap::new();
    for event in events {
        if !event.id.starts_with("hegrenade_detonate-") || !(earliest..=end).contains(&event.tick) {
            continue;
        }
        let Some(position) = valid_position(event) else {
            continue;
        };
        let Some(entity_id) = event
            .detail
            .get("entityid")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            continue;
        };
        if let Some(previous) = rows.insert((event.tick, entity_id), position)
            && previous != position
        {
            return Err(DemoError::Parse(
                "conflicting HE detonation positions".to_owned(),
            ));
        }
        if rows.len() > vibe_cs_domain::REPLAY_MAX_HE_DETONATIONS {
            return Err(DemoError::Parse("too many HE detonations".to_owned()));
        }
    }
    Ok(rows
        .into_iter()
        .map(
            |((tick, entity_id), position)| vibe_cs_domain::ReplayHeDetonation {
                tick,
                entity_id,
                position,
            },
        )
        .collect())
}

fn lifecycle_key(event: &TimelineEvent) -> Option<String> {
    const ID_KEYS: [&str; 6] = [
        "entityid",
        "entity_id",
        "projectileid",
        "projectile_id",
        "grenadeid",
        "grenade_id",
    ];
    for key in ID_KEYS {
        if let Some(value) = event.detail.get(key) {
            if let Some(value) = value.as_str().filter(|value| !value.is_empty()) {
                return Some(format!("id:{value}"));
            }
            if let Some(value) = value.as_i64() {
                return Some(format!("id:{value}"));
            }
            if let Some(value) = value.as_u64() {
                return Some(format!("id:{value}"));
            }
        }
    }
    valid_position(event).map(|position| {
        format!(
            "position:{:016x}:{:016x}:{:016x}",
            position[0].to_bits(),
            position[1].to_bits(),
            position[2].to_bits()
        )
    })
}

fn valid_position(event: &TimelineEvent) -> Option<[f64; 3]> {
    event
        .position
        .filter(|position| position.iter().all(|coordinate| coordinate.is_finite()))
}

fn evidence_tick_rate(events: &[TimelineEvent]) -> Option<f64> {
    let rates = events
        .iter()
        .filter(|event| event.tick > 0 && event.seconds.is_finite() && event.seconds > 0.0)
        .filter_map(|event| {
            u32::try_from(event.tick)
                .ok()
                .map(|tick| f64::from(tick) / event.seconds)
        })
        .filter(|rate| rate.is_finite() && (8.0..=1024.0).contains(rate))
        .collect::<Vec<_>>();
    let first = *rates.first()?;
    rates
        .iter()
        .all(|rate| ((rate - first) / first).abs() <= 0.005)
        .then_some(first)
}

fn apply_bomb_state(frames: &mut [ReplayFrame], events: &[TimelineEvent]) {
    let mut ordered = events.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|event| (event.tick, event.kind != EventKind::RoundStart));
    let mut next = 0;
    let mut bomb: Option<ReplayBomb> = None;
    for frame in frames {
        while next < ordered.len() && ordered[next].tick <= frame.tick {
            let event = ordered[next];
            match event.kind {
                EventKind::RoundStart => bomb = None,
                EventKind::BombPlant => {
                    if let Some(position) = valid_position(event) {
                        bomb = Some(ReplayBomb {
                            position,
                            state: "planted".to_owned(),
                            carrier_id: None,
                        });
                    }
                }
                EventKind::BombDefuse | EventKind::BombExplode => {
                    if let Some(position) = bomb.as_ref().map(|value| value.position) {
                        bomb = Some(ReplayBomb {
                            position,
                            state: if event.kind == EventKind::BombDefuse {
                                "defused".to_owned()
                            } else {
                                "exploded".to_owned()
                            },
                            carrier_id: None,
                        });
                    }
                }
                _ => {}
            }
            next += 1;
        }
        frame.bomb.clone_from(&bomb);
    }
}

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

fn movement_heat_points(frames: &[ReplayFrame], round_number: Option<u32>) -> Vec<HeatPoint> {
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

fn detail_f64(event: &TimelineEvent, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| event.detail.get(*key))
        .and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite())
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

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use vibe_cs_domain::{ReplayPlayer, RoundSummary, TimelineEvent};

    use super::*;
    use crate::{entity_replay::attach_entity_replay, replay_projectiles::InfernoSample};

    fn utility_frames(events: &[TimelineEvent]) -> DemoResult<Vec<ReplayFrame>> {
        utility_frames_with_flames(events, &InfernoFlames::new())
    }

    fn utility_frames_with_flames(
        events: &[TimelineEvent],
        inferno_flames: &InfernoFlames,
    ) -> DemoResult<Vec<ReplayFrame>> {
        let ticks = events
            .iter()
            .map(|event| event.tick)
            .collect::<std::collections::BTreeSet<_>>();
        let mut frames = ticks
            .into_iter()
            .map(|tick| ReplayFrame {
                weapon_fires: Vec::new(),
                tick,
                players: Vec::new(),
                projectiles: Vec::new(),
                bomb: None,
            })
            .collect::<Vec<_>>();
        apply_replay_state(
            &mut frames,
            events,
            inferno_flames,
            &SmokeEvidence::default(),
        )?;
        Ok(frames)
    }

    fn event(kind: EventKind, tick: u64, position: Option<[f64; 3]>) -> TimelineEvent {
        TimelineEvent {
            id: format!("event-{tick}"),
            tick,
            seconds: f64::from(u32::try_from(tick).unwrap_or(u32::MAX)) / 64.0,
            kind,
            actor: Some("attacker".to_owned()),
            target: Some("victim".to_owned()),
            weapon: Some("ak47".to_owned()),
            headshot: false,
            penetrated: false,
            position,
            detail: json!({"health": 63, "armor": 20}),
        }
    }

    #[test]
    fn he_prefix_keeps_original_tick_and_deduplicates_only_identical_events() {
        let mut e = named_grenade("hegrenade_detonate", 100, [1., 2., 3.]);
        e.detail = serde_json::json!({"entityid":148});
        let mut other = e.clone();
        other.detail = serde_json::json!({"entityid":149});
        let events = [other, e.clone(), e.clone()];
        let retained = he_detonations(&events, 420, 430, 64.).unwrap();
        assert_eq!(
            retained
                .iter()
                .map(|r| (r.tick, r.entity_id))
                .collect::<Vec<_>>(),
            [(100, 148), (100, 149)]
        );
        assert_eq!(he_detonations(&events, 421, 431, 64.).unwrap(), Vec::new());
        let mut conflict = e.clone();
        conflict.position = Some([0.; 3]);
        assert!(he_detonations(&[e, conflict], 100, 100, 64.).is_err());
    }

    fn named_grenade(name: &str, tick: u64, position: [f64; 3]) -> TimelineEvent {
        let mut event = event(EventKind::Grenade, tick, Some(position));
        event.id = format!("{name}-{tick}-1");
        event.weapon = None;
        event
    }

    #[test]
    fn smoke_color_is_retained_independently_of_voxel_evidence() {
        let mut start = named_grenade("smokegrenade_detonate", 16, [0.0; 3]);
        let mut end = named_grenade("smokegrenade_expired", 32, [0.0; 3]);
        start.detail = json!({"entityid": 42});
        end.detail = start.detail.clone();
        let mut frames = [16, 24].map(|tick| ReplayFrame {
            weapon_fires: Vec::new(),
            tick,
            players: Vec::new(),
            projectiles: Vec::new(),
            bomb: None,
        });
        let smoke = SmokeEvidence {
            colors: HashMap::from([((16, 42), [180, 129, 50]), ((24, 55), [75, 127, 155])]),
            ..SmokeEvidence::default()
        };
        apply_replay_state(&mut frames, &[start, end], &InfernoFlames::new(), &smoke).unwrap();
        assert_eq!(frames[0].projectiles[0].smoke_color, Some([180, 129, 50]));
        assert!(frames[0].projectiles[0].smoke_field.is_none());
        assert!(frames[1].projectiles[0].smoke_color.is_none());
    }

    #[test]
    fn unavailable_smoke_does_not_reuse_the_previous_density() {
        use crate::replay_projectiles::SmokeVolume;

        let mut start = named_grenade("smokegrenade_detonate", 16, [0.0; 3]);
        let mut end = named_grenade("smokegrenade_expired", 32, [0.0; 3]);
        start.detail = json!({"entityid": 42});
        end.detail = start.detail.clone();
        let mut frames = [16, 20, 24, 28].map(|tick| ReplayFrame {
            weapon_fires: Vec::new(),
            tick,
            players: Vec::new(),
            projectiles: Vec::new(),
            bomb: None,
        });
        let key = vibe_cs_domain::ReplaySmokeKeyframe {
            tick: 16,
            server_tick: 116,
            cells: vec![1, 0, 2, 0, 255, 255],
        };
        let empty_key = vibe_cs_domain::ReplaySmokeKeyframe {
            tick: 24,
            server_tick: 124,
            cells: Vec::new(),
        };
        let observed = |tick, field| SmokeVolume {
            origin: [0.0; 3],
            field,
            serial: 4,
            owner: None,
            observed_until: tick,
        };
        let smoke = SmokeEvidence {
            volumes: HashMap::from([(
                42,
                [
                    (16, observed(16, Some([key.clone()].into()))),
                    (20, observed(20, None)),
                    (24, observed(28, Some([empty_key.clone()].into()))),
                ]
                .into_iter()
                .collect(),
            )]),
            ..SmokeEvidence::default()
        };
        apply_replay_state(&mut frames, &[start, end], &InfernoFlames::new(), &smoke).unwrap();
        let densities = frames.map(|frame| frame.projectiles[0].smoke_field.clone());
        assert_eq!(densities[0].as_deref(), Some([key].as_slice()));
        assert!(densities[1].is_none());
        assert_eq!(densities[2].as_deref(), Some([empty_key].as_slice()));
        assert_eq!(densities[2], densities[3]);
    }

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

    #[test]
    fn grenade_coordinates_do_not_relocate_the_thrower() {
        let frames =
            utility_frames(&[event(EventKind::Grenade, 20, Some([4.0, 5.0, 6.0]))]).unwrap();

        assert_eq!(frames[0].players, [] as [vibe_cs_domain::ReplayPlayer; 0]);
        assert!(
            frames[0].projectiles[0]
                .position
                .into_iter()
                .zip([4.0, 5.0, 6.0])
                .all(|(actual, expected)| (actual - expected).abs() < f64::EPSILON)
        );
    }

    #[test]
    fn explicit_effect_lifecycles_span_only_evidenced_frames() {
        let position = [40.0, 50.0, 6.0];
        let frames = utility_frames(&[
            named_grenade("smokegrenade_detonate", 10, position),
            event(EventKind::Damage, 15, Some([1.0, 2.0, 3.0])),
            named_grenade("smokegrenade_expired", 20, position),
            event(EventKind::Damage, 25, Some([2.0, 3.0, 4.0])),
        ])
        .unwrap();

        assert_eq!(frames[0].projectiles[0].kind, "smoke");
        assert_eq!(frames[1].projectiles[0].kind, "smoke");
        assert_eq!(
            frames[2].projectiles,
            [] as [vibe_cs_domain::ReplayProjectile; 0]
        );
        assert_eq!(
            frames[3].projectiles,
            [] as [vibe_cs_domain::ReplayProjectile; 0]
        );
    }

    fn inferno_sample(serial: u64, start_tick: u64, positions: Vec<[f64; 3]>) -> InfernoSample {
        InfernoSample {
            incendiary: None,
            serial,
            start_tick: Some(start_tick),
            positions,
        }
    }

    fn frames_at(ticks: &[u64]) -> Vec<ReplayFrame> {
        ticks
            .iter()
            .map(|&tick| ReplayFrame {
                tick,
                players: Vec::new(),
                projectiles: Vec::new(),
                weapon_fires: Vec::new(),
                bomb: None,
            })
            .collect()
    }

    #[test]
    fn network_inferno_carries_only_observed_burning_samples_across_round_boundaries() {
        let burning = InfernoFlames::from([
            ((10, 352), inferno_sample(9, 8, vec![[0.0, 3.0, 0.0]])),
            ((18, 352), inferno_sample(9, 8, vec![[1.0, 3.0, 0.0]])),
            ((34, 352), inferno_sample(9, 8, vec![[2.0, 3.0, 0.0]])),
            ((42, 352), inferno_sample(10, 40, vec![[5.0, 0.0, 0.0]])),
            (
                (50, 352),
                inferno_sample(10, 40, vec![[5.0, 0.0, 0.0], [6.0, 2.0, 2.0]]),
            ),
        ]);
        let events = [
            round_boundary(15, 64.0).unwrap(),
            round_boundary(37, 64.0).unwrap(),
        ];
        let mut whole = frames_at(&[2, 10, 18, 26, 34, 42, 50, 58]);
        apply_replay_state(&mut whole, &events, &burning, &SmokeEvidence::default()).unwrap();
        let before_reset = &whole[2].projectiles[0];
        assert_eq!(before_reset.id, "inferno-volume:352:9");
        assert_eq!((before_reset.start_tick, before_reset.end_tick), (8, 18));
        assert_eq!(before_reset.owner_id, None);
        assert_eq!(before_reset.position, [0.0, 3.0, 0.0]);
        assert_eq!(before_reset.flames, vec![[1.0, 3.0, 0.0]]);
        assert!(whole[3].projectiles.is_empty() && whole[4].projectiles.is_empty());
        assert_eq!(whole[5].projectiles[0].id, "inferno-volume:352:10");
        assert_eq!(whole[7].projectiles, [] as [ReplayProjectile; 0]);

        let mut selected = frames_at(&[18, 26, 34, 42, 50]);
        apply_replay_state(&mut selected, &events, &burning, &SmokeEvidence::default()).unwrap();
        let clipped = &selected[0].projectiles[0];
        assert_eq!(clipped.id, before_reset.id);
        assert_eq!((clipped.start_tick, clipped.end_tick), (8, 18));
        assert!(selected[1].projectiles.is_empty() && selected[2].projectiles.is_empty());
        assert_eq!(selected[3].projectiles[0], whole[5].projectiles[0]);
    }

    #[test]
    fn inferno_network_fallback_retains_metadata_from_the_observed_start_event() {
        let mut start = named_grenade("inferno_startburn", 10, [4.0, 5.0, 6.0]);
        start.actor = Some("76561197960265729".to_owned());
        start.detail = json!({"entityid": 352, "radius": 124});
        let burning = InfernoFlames::from([
            ((10, 352), inferno_sample(42, 10, vec![[1.0, 2.0, 3.0]])),
            (
                (18, 352),
                inferno_sample(42, 10, vec![[1.0, 2.0, 3.0], [4.0, 4.0, 3.0]]),
            ),
        ]);
        let mut frames = frames_at(&[10, 18, 26]);
        apply_replay_state(&mut frames, &[start], &burning, &SmokeEvidence::default()).unwrap();
        assert_eq!(frames[0].projectiles.len(), 1);
        let fire = &frames[1].projectiles[0];
        assert_eq!(fire.id, "inferno-volume:352:42");
        assert_eq!(fire.owner_id.as_deref(), Some("76561197960265729"));
        assert_eq!(fire.position, [4.0, 5.0, 6.0]);
        assert_eq!(fire.radius, Some(124.0));
        assert_eq!((fire.start_tick, fire.end_tick), (10, 18));
        assert_eq!(frames[2].projectiles, [] as [ReplayProjectile; 0]);
    }

    #[test]
    fn paired_inferno_expiry_prevents_disjoint_samples_from_reopening_the_effect() {
        let position = [4.0, 5.0, 6.0];
        let mut start = named_grenade("inferno_startburn", 10, position);
        start.detail = json!({"entityid": 352});
        let mut expire = named_grenade("inferno_expire", 24, position);
        expire.detail = json!({"entityid": 352});
        let burning = InfernoFlames::from([
            ((10, 352), inferno_sample(42, 10, vec![position])),
            ((18, 352), inferno_sample(42, 10, vec![position])),
            ((34, 352), inferno_sample(42, 10, vec![position])),
        ]);
        let mut frames = frames_at(&[10, 18, 26, 34]);
        apply_replay_state(
            &mut frames,
            &[start, expire],
            &burning,
            &SmokeEvidence::default(),
        )
        .unwrap();

        assert_eq!(frames[0].projectiles[0].id, "effect:inferno:id:352:10");
        assert_eq!(frames[1].projectiles[0].end_tick, 23);
        assert!(frames[2..].iter().all(|frame| frame.projectiles.is_empty()));
    }

    #[test]
    fn inferno_effects_project_the_networked_weapon_and_keep_unknown_types_generic() {
        let mut burning = InfernoFlames::new();
        for (entity, incendiary) in [(41, Some(false)), (42, Some(true)), (43, None)] {
            burning.insert(
                (10, entity),
                InfernoSample {
                    incendiary,
                    ..inferno_sample(1, 10, vec![[0.0; 3]])
                },
            );
        }
        let mut frames = frames_at(&[10]);
        apply_replay_state(&mut frames, &[], &burning, &SmokeEvidence::default()).unwrap();
        let kinds = frames[0]
            .projectiles
            .iter()
            .map(|item| item.kind.as_str())
            .collect::<Vec<_>>();
        assert_eq!(kinds, ["incendiary", "inferno", "molotov"]);
    }

    #[test]
    fn inferno_effects_carry_the_burning_flames_of_their_entity_at_each_frame_tick() {
        let position = [4.0, 5.0, 6.0];
        let mut start = named_grenade("inferno_startburn", 10, position);
        start.detail = json!({"entityid": 109});
        let mut expire = named_grenade("inferno_expire", 30, position);
        expire.detail = json!({"entityid": 109});
        let mut smoke = named_grenade("smokegrenade_detonate", 20, position);
        smoke.detail = json!({"entityid": 109});
        let burning = InfernoFlames::from([
            ((10, 109), inferno_sample(1, 10, vec![[1.0, 2.0, 3.0]])),
            (
                (20, 109),
                inferno_sample(1, 10, vec![[1.0, 2.0, 3.0], [9.0, 8.0, 7.0]]),
            ),
            ((20, 110), inferno_sample(2, 20, vec![[0.0; 3]])),
        ]);
        let frames = utility_frames_with_flames(&[start, smoke, expire], &burning).unwrap();
        let inferno = |frame: &ReplayFrame| {
            frame
                .projectiles
                .iter()
                .find(|effect| effect.id == "effect:inferno:id:109:10")
                .map(|effect| effect.flames.clone())
        };
        assert_eq!(inferno(&frames[0]), Some(vec![[1.0, 2.0, 3.0]]));
        assert_eq!(
            inferno(&frames[1]),
            Some(vec![[1.0, 2.0, 3.0], [9.0, 8.0, 7.0]])
        );
        assert!(
            frames[1]
                .projectiles
                .iter()
                .filter(|effect| effect.kind != "inferno")
                .all(|effect| effect.flames.is_empty())
        );
    }

    #[test]
    fn unmatched_persistent_effect_is_event_only() {
        let frames =
            utility_frames(&[named_grenade("inferno_startburn", 10, [4.0, 5.0, 6.0])]).unwrap();

        assert_eq!(frames[0].projectiles[0].kind, "inferno_event");
        assert_eq!(frames[0].tick, 10);
    }

    #[test]
    fn persistent_effects_never_pair_across_round_boundaries() {
        let position = [4.0, 5.0, 6.0];
        let mut start = named_grenade("smokegrenade_detonate", 10, position);
        start.detail = json!({"entityid": 319});
        let mut next_round = event(EventKind::RoundStart, 20, None);
        next_round.actor = None;
        next_round.target = None;
        let mut expired = named_grenade("smokegrenade_expired", 30, position);
        expired.detail = json!({"entityid": 319});

        let frames = utility_frames(&[
            start,
            next_round,
            expired,
            event(EventKind::Damage, 40, Some([1.0, 2.0, 3.0])),
        ])
        .expect("bounded utility replay");

        assert_eq!(frames[0].tick, 10);
        assert_eq!(frames[0].projectiles[0].kind, "smoke_event");
        assert!(
            frames
                .iter()
                .skip(1)
                .all(|frame| frame.projectiles.is_empty())
        );
    }

    #[test]
    fn instantaneous_effect_uses_evidenced_tick_rate_window() {
        let frames = utility_frames(&[
            named_grenade("flashbang_detonate", 64, [4.0, 5.0, 6.0]),
            event(EventKind::Damage, 80, Some([1.0, 2.0, 3.0])),
            event(EventKind::Damage, 81, Some([2.0, 3.0, 4.0])),
        ])
        .unwrap();

        assert_eq!(frames[0].projectiles[0].kind, "flash");
        assert_eq!(frames[1].projectiles[0].kind, "flash");
        assert_eq!(
            frames[2].projectiles,
            [] as [vibe_cs_domain::ReplayProjectile; 0]
        );
    }

    #[test]
    fn bomb_state_reuses_planted_position_and_resets_next_round() {
        let planted = [12.0, 24.0, 3.0];
        let mut round_start = event(EventKind::RoundStart, 30, None);
        round_start.actor = None;
        round_start.target = None;
        let frames = utility_frames(&[
            event(EventKind::BombPlant, 10, Some(planted)),
            event(EventKind::BombDefuse, 20, None),
            round_start,
            named_grenade("hegrenade_detonate", 35, [2.0, 3.0, 4.0]),
        ])
        .unwrap();

        assert_eq!(frames[0].bomb.as_ref().unwrap().state, "planted");
        assert_eq!(frames[1].bomb.as_ref().unwrap().state, "defused");
        assert!(
            frames[1]
                .bomb
                .as_ref()
                .unwrap()
                .position
                .into_iter()
                .zip(planted)
                .all(|(actual, expected)| (actual - expected).abs() < f64::EPSILON)
        );
        assert!(frames.last().unwrap().bomb.is_none());
        assert_eq!(
            frames.last().unwrap().players,
            [] as [vibe_cs_domain::ReplayPlayer; 0]
        );
    }

    #[test]
    fn bomb_completion_without_a_planted_position_does_not_invent_one() {
        let mut exploded = event(EventKind::BombExplode, 10, Some([40.0, 50.0, 6.0]));
        exploded.actor = None;
        exploded.target = None;
        exploded.detail = json!({"user_X": 40.0, "user_Y": 50.0, "user_Z": 6.0});

        let frames = utility_frames(&[
            exploded,
            named_grenade("hegrenade_detonate", 20, [2.0, 3.0, 4.0]),
        ])
        .expect("effect evidence remains replayable");

        assert!(frames.iter().all(|frame| frame.bomb.is_none()));
    }
}
