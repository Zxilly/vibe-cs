use std::collections::BTreeMap;

use vibe_cs_domain::{ReplayFrame, ReplayProjectile, TimelineEvent};

use crate::replay_projectiles::{InfernoFlames, SmokeEvidence, SmokeVolumes, TickEntity};
use crate::{DemoError, DemoResult};

mod effects;
mod heatmap;
#[cfg(test)]
mod tests;

use self::effects::{apply_bomb_state, effect_intervals};
pub(crate) use self::effects::{he_detonations, round_boundary};
pub use self::heatmap::heatmap_from_rounds;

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
                .and_then(|entity| inferno_flames.get(&TickEntity { tick, entity }));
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
                angles: None,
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
                    .and_then(|entity| smoke_evidence.colors.get(&TickEntity { tick, entity }))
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
        for (&TickEntity { entity, .. }, fire) in burning_samples.range(
            TickEntity { tick, entity: 0 }..=TickEntity {
                tick,
                entity: u64::MAX,
            },
        ) {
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

fn detail_f64(event: &TimelineEvent, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| event.detail.get(*key))
        .and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite())
}
