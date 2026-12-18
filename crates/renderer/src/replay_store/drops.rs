//! Recover world weapons from the same inventory and death packets as the
//! player poses. A seek only tests lifetimes in the current round.
use super::{ReplayFrames, Rounds, frames::Player};
use crate::{RenderCombatEvent, RenderDroppedWeapon, RenderPaintState};

const RELEASE_SECONDS: f64 = 0.04;
const PICKUP_RANGE: f32 = 72.0;

#[derive(Debug)]
struct Drop {
    start: f64,
    end: f64,
    weapon: RenderDroppedWeapon,
}

struct Pending {
    holder: u8,
    entity: Option<u32>,
    index: usize,
}

#[derive(Debug, Default)]
pub(super) struct Drops(Vec<Vec<Drop>>);

impl Drops {
    pub(super) fn build(
        replay: &ReplayFrames,
        deaths: &[RenderCombatEvent],
        rounds: &Rounds,
    ) -> Self {
        let mut result = Self::default();
        if deaths.is_empty() {
            return result;
        }
        let rate = replay.fidelity.tick_rate;
        let mut previous = vec![None; replay.roster.len()];
        let mut living = previous.clone();
        let mut active = Vec::new();
        let mut round = None;
        let mut frames = replay.frames.iter().peekable();
        let mut deaths = deaths
            .iter()
            .filter_map(|event| match event {
                RenderCombatEvent::Kill {
                    tick, victim_id, ..
                } => Some((*tick, victim_id.as_str())),
                _ => None,
            })
            .peekable();
        while frames.peek().is_some() || deaths.peek().is_some() {
            let frame_tick = frames
                .peek()
                .map_or(f64::INFINITY, |frame| f64::from(frame.tick));
            let death_tick = deaths.peek().map_or(f64::INFINITY, |&(tick, _)| tick);
            let tick = frame_tick.min(death_tick);
            let current = rounds.index(tick);
            if current != round {
                active.clear();
                previous.fill(None);
                living.fill(None);
                round = current;
            }
            // Process the last inventory packet before a kill at the same tick.
            if frame_tick <= death_tick {
                let frame = frames.next().unwrap();
                let Some(index) = round else { continue };
                for player in &frame.players {
                    let slot = usize::from(player.actor);
                    let before: Option<(f64, &Player)> = previous[slot].replace((tick, player));
                    if !player.alive {
                        continue;
                    }
                    living[slot] = Some((tick, player));
                    if !active.is_empty()
                        && let Some((at, last)) = before
                        && last.alive
                        && tick - at <= 0.5 * rate
                        && last.motion.pawn_entity == player.motion.pawn_entity
                    {
                        pick_up(
                            replay,
                            last,
                            player,
                            tick,
                            &mut active,
                            &mut result.0[index],
                        );
                    }
                }
                continue;
            }
            let (_, id) = deaths.next().unwrap();
            let Some(index) = round else { continue };
            let Some(actor) = replay.roster.iter().position(|entry| entry.id == id) else {
                continue;
            };
            let Some((last, player)) = living[actor].take() else {
                continue;
            };
            let look = replay.look(player);
            let Some(
                item @ (1..=4
                | 7..=11
                | 13..=14
                | 16..=17
                | 19
                | 23..=36
                | 38..=40
                | 60..=61
                | 63..=64),
            ) = look.weapon_item_def
            else {
                continue;
            };
            if tick - last > rate || player.motion.airborne() == Some(true) {
                continue;
            }
            let key = format!("drop:{tick}:{id}:{item}");
            let hash = key.bytes().fold(2_166_136_261_u32, |n, b| {
                (n ^ u32::from(b)).wrapping_mul(16_777_619)
            });
            let mut position = player.position;
            position[2] += 1.25;
            if result.0.len() <= index {
                result.0.resize_with(index + 1, Vec::new);
            }
            let records = &mut result.0[index];
            active.push(Pending {
                holder: player.actor,
                entity: player.motion.weapon_entity,
                index: records.len(),
            });
            let name = replay.text(player.weapon);
            records.push(Drop {
                start: tick + RELEASE_SECONDS * rate,
                end: f64::INFINITY,
                weapon: RenderDroppedWeapon {
                    id: Some(key),
                    item_def: Some(item),
                    weapon: (!name.is_empty()).then(|| name.to_owned()),
                    position,
                    angles: [0.0, hash as f32 * (360.0 / 4_294_967_296.0), 0.0],
                    paint: look.weapon_paint.clone(),
                },
            });
        }
        result
    }

    pub(super) fn at(&self, round: Option<usize>, tick: f64) -> Vec<RenderDroppedWeapon> {
        let Some(records) = round.and_then(|index| self.0.get(index)) else {
            return vec![];
        };
        records
            .iter()
            .take_while(|d| d.start <= tick)
            .filter(|d| tick < d.end)
            .map(|d| d.weapon.clone())
            .collect()
    }
}

fn same_paint(a: Option<&RenderPaintState>, b: Option<&RenderPaintState>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.kit == b.kit && a.seed == b.seed && (a.wear - b.wear).abs() < 0.001,
        _ => false,
    }
}

fn pick_up(
    replay: &ReplayFrames,
    before: &Player,
    player: &Player,
    tick: f64,
    active: &mut Vec<Pending>,
    records: &mut [Drop],
) {
    let look = replay.look(player);
    let entity = player.motion.weapon_entity;
    let exact =
        entity.is_some() && take_by_entity(active, records, player, look.weapon_item_def, tick);
    if active.is_empty() || player.look == before.look {
        return;
    }
    let previous = &replay.look(before).inventory;
    for item in &look.inventory {
        if (exact && item.active) || previous.iter().any(|old| old.item_def == item.item_def) {
            continue;
        }
        let paint = if item.active {
            &look.weapon_paint
        } else {
            &item.paint
        };
        let mut nearest = PICKUP_RANGE * PICKUP_RANGE;
        let mut found = None;
        for (i, pending) in active.iter().enumerate() {
            let weapon = &records[pending.index].weapon;
            if pending.holder == player.actor
                || weapon.item_def != Some(item.item_def)
                || (item.active && entity.is_some() && pending.entity.is_some())
                || !same_paint(weapon.paint.as_ref(), paint.as_ref())
            {
                continue;
            }
            let distance =
                glam::Vec3::from(player.position).distance_squared(weapon.position.into());
            if distance <= nearest {
                found = Some(i);
                nearest = distance;
            }
        }
        if let Some(i) = found {
            records[active.remove(i).index].end = tick;
        }
    }
}

fn take_by_entity(
    active: &mut Vec<Pending>,
    records: &mut [Drop],
    player: &Player,
    item: Option<u32>,
    tick: f64,
) -> bool {
    let Some(i) = active.iter().position(|d| {
        d.entity == player.motion.weapon_entity
            && d.holder != player.actor
            && records[d.index].weapon.item_def == item
    }) else {
        return false;
    };
    records[active.remove(i).index].end = tick;
    true
}
