use std::collections::{BTreeMap, HashMap, VecDeque};

use vibe_cs_domain::{EventKind, ReplayBomb, ReplayFrame, TimelineEvent};

use super::{EffectInterval, EffectSignal, detail_f64};
use crate::{DemoError, DemoResult};

pub(super) fn effect_intervals(events: &[TimelineEvent]) -> Vec<EffectInterval> {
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
    let mut rows = BTreeMap::new();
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

pub(super) fn apply_bomb_state(frames: &mut [ReplayFrame], events: &[TimelineEvent]) {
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
