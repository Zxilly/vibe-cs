use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use demoparser::{
    parse_demo::SmokeJournalUpdate,
    second_pass::{game_events::GameEvent, variants::Variant},
};
use vibe_cs_domain::{ReplayProjectile, ReplayProjectilePhase, ReplaySmokeKeyframe, TimelineEvent};

use super::{DecodedSmoke, EntitySerial, InfernoFlames, Sample, SmokeVolume, TickEntity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct EntityTick {
    entity: u64,
    tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TickRange {
    start: u64,
    end: u64,
}
use crate::{DemoError, DemoResult, ParseCancellation, smoke_voxels::SmokeJournal};

#[derive(Default)]
struct InfernoBoundary {
    start: bool,
    expire: bool,
}

/// Native expiry also bounds samples outside the analyzed round's events.
/// Simultaneous expiry and reuse drop the ambiguous tick, retaining the new
/// ignition for later samples.
pub(super) fn apply_native_inferno_boundaries(samples: &mut InfernoFlames, events: &[GameEvent]) {
    let mut boundaries = BTreeMap::<EntityTick, InfernoBoundary>::new();
    for event in events {
        let starts = match event.name.as_str() {
            "inferno_startburn" => true,
            "inferno_expire" => false,
            _ => continue,
        };
        let entity = event
            .fields
            .iter()
            .find(|field| field.name == "entityid")
            .and_then(|field| match field.data {
                Some(Variant::I32(entity)) => u64::try_from(entity).ok(),
                Some(Variant::U32(entity)) => Some(u64::from(entity)),
                _ => None,
            });
        if let (Some(entity), Ok(tick)) = (entity, u64::try_from(event.tick)) {
            let boundary = boundaries.entry(EntityTick { entity, tick }).or_default();
            if starts {
                boundary.start = true;
            } else {
                boundary.expire = true;
            }
        }
    }
    samples.retain(|&TickEntity { tick, entity }, sample| {
        let Some((&boundary_key, boundary)) = boundaries
            .range(EntityTick { entity, tick: 0 }..=EntityTick { entity, tick })
            .next_back()
        else {
            return true;
        };
        if boundary.start && !(boundary.expire && boundary_key.tick == tick) {
            sample.start_tick = Some(boundary_key.tick);
            true
        } else {
            false
        }
    });
}

pub(super) fn decode_smoke_lifetime(
    mut rows: Vec<usize>,
    mut updates: Vec<SmokeJournalUpdate>,
    samples: &[Sample],
    cancellation: &ParseCancellation,
) -> DemoResult<DecodedSmoke> {
    cancellation.check()?;
    rows.sort_unstable_by_key(|&i| samples[i].tick);
    updates.sort_by_key(|update| update.tick);
    let first = &samples[rows[0]];
    let last_tick = samples[*rows.last().unwrap()].tick;
    let mut lifetime = DecodedSmoke::default();
    let mut decoder = None;
    let mut segments: Vec<(u64, [f32; 3], Option<Vec<ReplaySmokeKeyframe>>)> = Vec::new();
    for update in updates {
        let Ok(tick) = u64::try_from(update.tick) else {
            continue;
        };
        if tick > last_tick {
            break;
        }
        let origin = update.origin;
        if !origin
            .iter()
            .all(|c| c.is_finite() && c.abs() <= 1_000_000.0)
        {
            continue;
        }
        let same_origin = segments
            .last()
            .is_some_and(|(_, prev, _)| prev.map(f32::to_bits) == origin.map(f32::to_bits));
        if !same_origin {
            decoder = None;
        }
        if decoder.is_none() && update.offset == 0 {
            decoder = Some(SmokeJournal::new(origin));
        }
        let mut result = decoder
            .as_mut()
            .map(|journal| journal.update(update.offset, &update.bytes));
        // A complete checkpoint may replace an earlier history at the same
        // origin. Keep the new history independent when seeking across it.
        let replacement = update.offset == 0 && matches!(result, Some(Err(_)));
        if replacement {
            let mut fresh = SmokeJournal::new(origin);
            result = Some(fresh.update(0, &update.bytes));
            decoder = Some(fresh);
        }
        match result {
            Some(Ok(Some(cells))) => {
                let key = ReplaySmokeKeyframe {
                    tick,
                    server_tick: update.server_tick,
                    cells,
                };
                if same_origin
                    && !replacement
                    && let Some((_, _, Some(keys))) = segments.last_mut()
                {
                    if keys.last().is_some_and(|k| k.tick == tick) {
                        keys.pop();
                    }
                    keys.push(key);
                } else {
                    segments.push((tick, origin, Some(vec![key])));
                }
            }
            Some(Ok(None)) => {}
            _ => {
                decoder = None;
                if !same_origin || segments.last().is_some_and(|s| s.2.is_some()) {
                    segments.push((tick, origin, None));
                }
            }
        }
    }
    if let Some((first_smoke, _, _)) = segments.first() {
        lifetime.effects.extend(
            rows.into_iter()
                .filter(|&i| samples[i].tick >= *first_smoke),
        );
    }
    let mut end = last_tick;
    for (start, origin, keys) in segments.into_iter().rev() {
        lifetime
            .volumes
            .entry(start)
            .or_insert_with(|| SmokeVolume {
                origin: origin.map(f64::from),
                field: keys.map(Arc::from),
                serial: first.serial,
                owner: first.owner.clone(),
                observed_until: end,
            });
        end = start.saturating_sub(1);
    }
    Ok(lifetime)
}

pub(super) fn projectile_kind(class: &str, incendiary: Option<bool>) -> &'static str {
    if class.contains("Smoke") {
        "smoke"
    } else if class.contains("Flash") {
        "flash"
    } else if class.contains("HEGrenade") {
        "he"
    } else if class.contains("Incendiary") || incendiary == Some(true) {
        "incendiary"
    } else if class.contains("Molotov") {
        "molotov"
    } else if class.contains("Decoy") {
        "decoy"
    } else {
        "grenade"
    }
}

pub(super) fn materialize(
    samples: Vec<Sample>,
    events: &[TimelineEvent],
) -> DemoResult<BTreeMap<u64, Vec<ReplayProjectile>>> {
    let mut detonations = HashMap::<u64, Vec<u64>>::new();
    for event in events {
        if (event.id.starts_with("smokegrenade_detonate-")
            || event.id.starts_with("flashbang_detonate-")
            || event.id.starts_with("hegrenade_detonate-")
            || event.id.starts_with("decoy_started-"))
            && let Some(entity) = event
                .detail
                .get("entityid")
                .and_then(serde_json::Value::as_u64)
        {
            detonations.entry(entity).or_default().push(event.tick);
        }
    }
    let mut lifetimes = HashMap::<EntitySerial, TickRange>::new();
    let mut unique = HashSet::new();
    for sample in &samples {
        if !unique.insert((sample.entity, sample.serial, sample.tick)) {
            return Err(DemoError::Parse("duplicate projectile snapshot".to_owned()));
        }
        let key = EntitySerial {
            entity: sample.entity,
            serial: sample.serial,
        };
        let entry = lifetimes.entry(key).or_insert(TickRange {
            start: sample.tick,
            end: sample.tick,
        });
        entry.start = entry.start.min(sample.tick);
        entry.end = entry.end.max(sample.tick);
    }
    for (key, range) in &mut lifetimes {
        if let Some(tick) = detonations.get(&key.entity).and_then(|ticks| {
            ticks
                .iter()
                .filter(|tick| **tick >= range.start && **tick <= range.end)
                .min()
        }) {
            range.end = tick.saturating_sub(1);
        }
    }
    let mut frames = BTreeMap::<u64, Vec<ReplayProjectile>>::new();
    for sample in samples {
        let range = lifetimes[&EntitySerial {
            entity: sample.entity,
            serial: sample.serial,
        }];
        let (start_tick, end_tick) = (range.start, range.end);
        if sample.tick > end_tick {
            continue;
        }
        frames
            .entry(sample.tick)
            .or_default()
            .push(ReplayProjectile {
                id: format!("projectile:{}:{}", sample.entity, sample.serial),
                owner_id: sample.owner,
                kind: sample.kind,
                phase: ReplayProjectilePhase::Flying,
                start_tick,
                end_tick,
                position: sample.position,
                angles: sample.angles,
                active: true,
                radius: None,
                masks_vision: false,
                flames: Vec::new(),
                smoke_field: None,
                smoke_color: None,
            });
    }
    Ok(frames)
}
