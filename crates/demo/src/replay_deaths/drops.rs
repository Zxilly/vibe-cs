//! A death can release an inactive rifle and a Zeus while the pawn holds a
//! knife. Match inventory handles across the killing packet, then follow each
//! detached entity until it acquires an owner or leaves the world.
use std::collections::BTreeSet;

use source2_demo::prelude::{Context, Entity};
use vibe_cs_domain::{
    REPLAY_MAX_WEAPON_DROP_SAMPLES, REPLAY_MAX_WEAPONS_PER_DEATH, ReplayDroppedWeapon,
    ReplayWeaponDropSample, replay_droppable_weapon, valid_replay_weapon_entity,
};

use super::{DeathRecord, finite_vector, property};
use crate::{
    DemoError, DemoResult,
    entity_fields::{exact_handle, precise_angle, skeleton_position, unsigned},
};

const NO_OWNER: u32 = 0x00ff_ffff;
const PARENT: &str = "CBodyComponent.m_skeletonInstance.m_hParent";
const ROTATION: &str = "CBodyComponent.m_skeletonInstance.m_angRotation";
const ITEM: &str = "m_AttributeManager.m_Item.m_iItemDefinitionIndex";

pub(super) struct HeldWeapon {
    item: u16,
    handle: u32,
}

fn uint(entity: &Entity, key: &str) -> Option<u32> {
    u32::try_from(unsigned(property(entity, key)?)?).ok()
}

pub(super) fn inventory(context: &Context, pawn: &Entity) -> Vec<HeldWeapon> {
    let Ok(weapons) = pawn.get_iter("m_pWeaponServices.m_hMyWeapons") else {
        return Vec::new();
    };
    weapons
        .flatten()
        .filter_map(|field| {
            let handle = u32::try_from(unsigned(field)?).ok()?;
            let weapon = exact_handle(context, handle)?;
            let item = u16::try_from(uint(weapon, ITEM)?).ok()?;
            (valid_replay_weapon_entity(handle)
                && replay_droppable_weapon(item)
                && uint(weapon, "m_hOwnerEntity") == Some(pawn.handle())
                && uint(weapon, PARENT) == Some(pawn.handle()))
            .then_some(HeldWeapon { item, handle })
        })
        .collect()
}

fn detached(context: &Context, handle: u32, item: u16) -> Option<&Entity> {
    let entity = exact_handle(context, handle)?;
    (uint(entity, "m_hOwnerEntity") == Some(NO_OWNER)
        && uint(entity, PARENT) == Some(NO_OWNER)
        && uint(entity, ITEM) == Some(u32::from(item)))
    .then_some(entity)
}

fn pose(entity: &Entity, tick: u32) -> Option<ReplayWeaponDropSample> {
    let angles = finite_vector(entity, ROTATION)?.map(precise_angle);
    if angles.iter().any(|a| a.abs() > 180.) {
        return None;
    }
    Some(ReplayWeaponDropSample {
        tick: u64::from(tick),
        position: skeleton_position(entity)?,
        angles,
    })
}

struct Track {
    death: usize,
    weapon: usize,
    last_tick: u32,
    reset: Option<u32>,
}

pub(super) struct Capture {
    round_starts: BTreeSet<u32>,
    end: u32,
    active: Vec<Track>,
}

impl Capture {
    pub(super) fn new(round_starts: BTreeSet<u32>, end: u32) -> Self {
        Self {
            round_starts,
            end,
            active: Vec::new(),
        }
    }

    pub(super) fn release(
        &mut self,
        context: &Context,
        death: usize,
        record: &mut DeathRecord,
        pawn: u32,
    ) -> DemoResult<()> {
        let Some(before) = record.previous.iter().flatten().find(|p| p.handle == pawn) else {
            return Ok(());
        };
        let tick = context.tick();
        let reset = self.round_starts.range((tick + 1)..).next().copied();
        let drops = &mut record.dropped_weapons;
        for &HeldWeapon { item, handle } in &before.weapons {
            // The inventory can repeat a grenade handle in multiple slots.
            if drops.iter().any(|other| other.weapon_entity == handle) {
                continue;
            }
            let Some(sample) = detached(context, handle, item)
                .filter(|weapon| uint(weapon, "m_hPrevOwner") == Some(pawn))
                .and_then(|weapon| pose(weapon, tick))
            else {
                continue;
            };
            if drops.len() == REPLAY_MAX_WEAPONS_PER_DEATH {
                return Err(DemoError::ParserResourceLimit {
                    resource: "weapons released by one death".to_owned(),
                    limit: REPLAY_MAX_WEAPONS_PER_DEATH,
                    actual: drops.len() + 1,
                });
            }
            self.active.push(Track {
                death,
                weapon: drops.len(),
                last_tick: tick,
                reset,
            });
            drops.push(ReplayDroppedWeapon {
                weapon_item: item,
                weapon_entity: handle,
                end_tick: None,
                samples: vec![sample],
            });
        }
        Ok(())
    }

    pub(super) fn advance(
        &mut self,
        context: &Context,
        records: &mut [DeathRecord],
    ) -> DemoResult<()> {
        let tick = context.tick();
        if tick > self.end {
            return Ok(());
        }
        let mut index = 0;
        while index < self.active.len() {
            let track = &mut self.active[index];
            let drop = &mut records[track.death].dropped_weapons[track.weapon];
            if tick <= track.last_tick {
                index += 1;
                continue;
            }
            let next = if track.reset.is_some_and(|reset| reset <= tick) {
                None
            } else {
                detached(context, drop.weapon_entity, drop.weapon_item)
                    .and_then(|entity| pose(entity, tick))
            };
            if let Some(sample) = next {
                record_pose(&mut drop.samples, track.last_tick, sample)?;
                track.last_tick = tick;
                index += 1;
            } else {
                drop.end_tick = Some(u64::from(track.reset.map_or(tick, |reset| reset.min(tick))));
                self.active.swap_remove(index);
            }
        }
        Ok(())
    }
}

#[expect(clippy::float_cmp, reason = "only exact network repeats are redundant")]
fn record_pose(
    samples: &mut Vec<ReplayWeaponDropSample>,
    previous_tick: u32,
    sample: ReplayWeaponDropSample,
) -> DemoResult<()> {
    let last = *samples.last().expect("a drop starts with its release pose");
    if last.position == sample.position && last.angles == sample.angles {
        return Ok(());
    }
    // A resting weapon can slide again after a collision. Preserve the last
    // stationary packet so interpolation cannot creep across the pause.
    let previous_tick = u64::from(previous_tick);
    if previous_tick > last.tick {
        samples.push(ReplayWeaponDropSample {
            tick: previous_tick,
            ..last
        });
    }
    samples.push(sample);
    if samples.len() > REPLAY_MAX_WEAPON_DROP_SAMPLES {
        return Err(DemoError::ParserResourceLimit {
            resource: "weapon drop keyframes".to_owned(),
            limit: REPLAY_MAX_WEAPON_DROP_SAMPLES,
            actual: samples.len(),
        });
    }
    Ok(())
}

#[test]
fn a_resting_weapon_only_needs_an_anchor_when_it_moves_again() {
    let first = ReplayWeaponDropSample {
        tick: 20,
        position: [1., 2., 3.],
        angles: [0.; 3],
    };
    let mut samples = vec![first];
    for tick in 21..=120 {
        record_pose(
            &mut samples,
            tick - 1,
            ReplayWeaponDropSample {
                tick: u64::from(tick),
                ..first
            },
        )
        .unwrap();
    }
    assert_eq!(samples, [first]);
    let spun = ReplayWeaponDropSample {
        tick: 121,
        angles: [0., 0., 4.],
        ..first
    };
    record_pose(&mut samples, 120, spun).unwrap();
    let moved = ReplayWeaponDropSample {
        tick: 122,
        position: [2., 2., 3.],
        ..spun
    };
    record_pose(&mut samples, 121, moved).unwrap();
    assert_eq!(
        samples,
        [
            first,
            ReplayWeaponDropSample { tick: 120, ..first },
            spun,
            moved
        ]
    );
}
