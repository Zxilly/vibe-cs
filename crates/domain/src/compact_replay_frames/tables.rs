//! Allocation budgets, attachment dictionaries, and projectile/smoke-field codecs
//! shared by dense and round-scoped compact replay serialization.

use std::{
    collections::{HashMap, hash_map::Entry},
    hash::Hash,
    sync::Arc,
};

use crate::{
    REPLAY_MAX_EFFECT_RECORDS, REPLAY_MAX_FLAMES, REPLAY_MAX_PLAYER_RECORDS,
    REPLAY_MAX_SMOKE_KEYFRAMES, REPLAY_MAX_WEAPON_FIRES, REPLAY_MAX_WEAPON_FIRES_PER_FRAME,
    ReplayInventory, ReplayProjectile, ReplayProjectilePhase, ReplaySmokeKeyframe,
    ReplayWeaponFire, smoke_field_size,
};

use super::{BoundedList, MAX_PLAYERS_PER_SAMPLE, MAX_PROJECTILES_PER_SAMPLE, Projectile};

// Bound the allocations made by expanding a compact artifact independently
// from the file-size bound imposed by its worker and cache readers.
const MAX_EXPANDED_BYTES: usize = 512 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Budget {
    players: usize,
    effects: usize,
    weapon_fires: usize,
    bytes: usize,
}

impl Budget {
    pub(super) fn sample(&mut self, players: usize, effects: usize) -> Result<(), &'static str> {
        if players > MAX_PLAYERS_PER_SAMPLE || effects > MAX_PROJECTILES_PER_SAMPLE {
            return Err("too many records in a replay frame");
        }
        self.players += players;
        self.effects += effects;
        if self.players > REPLAY_MAX_PLAYER_RECORDS || self.effects > REPLAY_MAX_EFFECT_RECORDS {
            return Err("too many records in a replay artifact");
        }
        Ok(())
    }

    pub(super) fn fires(&mut self, fires: &[ReplayWeaponFire]) -> Result<(), &'static str> {
        self.weapon_fires += fires.len();
        if fires.len() > REPLAY_MAX_WEAPON_FIRES_PER_FRAME
            || self.weapon_fires > REPLAY_MAX_WEAPON_FIRES
        {
            return Err("too many weapon fire records");
        }
        if fires.iter().any(|fire| {
            fire.player_id.is_empty()
                || fire.player_id.len() > 24
                || fire.weapon_item == 0
                || fire.weapon_item == u16::MAX
                || fire.ray.is_some_and(|ray| !ray.is_finite())
        }) {
            return Err("invalid weapon fire record");
        }
        Ok(())
    }

    pub(super) fn smoke(kind: &str, phase: ReplayProjectilePhase) -> Result<(), &'static str> {
        if kind != "smoke" || phase != ReplayProjectilePhase::Effect {
            return Err("only a smoke effect can have a smoke field");
        }
        Ok(())
    }

    pub(super) fn expanded(&mut self, bytes: usize) -> Result<(), &'static str> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MAX_EXPANDED_BYTES {
            return Err("expanded replay attachments exceed their size limit");
        }
        Ok(())
    }
}

pub(super) fn inventory_size(inventory: &ReplayInventory) -> Result<usize, &'static str> {
    if inventory.weapons.len() > 24
        || inventory.mesh_group_mask.as_ref().is_some_and(|mask| {
            mask.is_empty()
                || mask.len() > 16
                || !mask
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
    {
        return Err("invalid replay inventory");
    }
    let mut bytes = size_of::<ReplayInventory>()
        + size_of_val(inventory.weapons.as_slice())
        + inventory.mesh_group_mask.as_ref().map_or(0, String::len);
    for item in inventory.weapons.iter().chain(&inventory.glove) {
        if item.item == 0
            || item.item == u16::MAX
            || item.attributes.len() > 64
            || item
                .name
                .as_ref()
                .is_some_and(|name| name.encode_utf16().count() > 128)
        {
            return Err("invalid replay inventory item");
        }
        bytes +=
            size_of_val(item.attributes.as_slice()) + item.name.as_ref().map_or(0, String::len);
    }
    Ok(bytes)
}

pub(super) struct Dictionary<'a, T: ?Sized> {
    indices: HashMap<&'a T, (u32, usize)>,
    allocations: HashMap<*const T, (u32, usize)>,
    pub(super) entries: Vec<&'a T>,
}

impl<'a, T: Hash + Eq + ?Sized> Dictionary<'a, T> {
    pub(super) fn new() -> Self {
        Self {
            indices: HashMap::new(),
            allocations: HashMap::new(),
            entries: Vec::new(),
        }
    }

    pub(super) fn index(
        &mut self,
        value: &'a T,
        size: impl FnOnce(&T) -> Result<usize, &'static str>,
    ) -> Result<(u32, usize), &'static str> {
        // Frames retain every borrowed allocation throughout serialization.
        let allocation = match self.allocations.entry(std::ptr::from_ref(value)) {
            Entry::Occupied(entry) => return Ok(*entry.get()),
            Entry::Vacant(entry) => entry,
        };
        let result = match self.indices.entry(value) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let bytes = size(value)?;
                let index =
                    u32::try_from(self.entries.len()).map_err(|_| "too many replay attachments")?;
                self.entries.push(value);
                *entry.insert((index, bytes))
            }
        };
        allocation.insert(result);
        Ok(result)
    }
}

pub(super) type FieldTable = BoundedList<
    BoundedList<ReplaySmokeKeyframe, REPLAY_MAX_SMOKE_KEYFRAMES>,
    REPLAY_MAX_EFFECT_RECORDS,
>;
pub(super) type SharedField = Arc<[ReplaySmokeKeyframe]>;

pub(super) fn restore_fields(
    fields: Vec<BoundedList<ReplaySmokeKeyframe, REPLAY_MAX_SMOKE_KEYFRAMES>>,
    budget: &mut Budget,
) -> Result<Vec<SharedField>, &'static str> {
    fields
        .into_iter()
        .map(|BoundedList(shape)| {
            let size = smoke_field_size(&shape)?;
            budget.expanded(size)?;
            Ok(Arc::<[ReplaySmokeKeyframe]>::from(shape))
        })
        .collect()
}

pub(super) fn encode_projectiles<'a>(
    records: &'a [ReplayProjectile],
    fields: &mut Dictionary<'a, [ReplaySmokeKeyframe]>,
    budget: &mut Budget,
) -> Result<Vec<Projectile<'a>>, &'static str> {
    records
        .iter()
        .map(|record| {
            if record.flames.len() > REPLAY_MAX_FLAMES {
                return Err("too many replay flames");
            }
            if !record.valid_angles() {
                return Err("invalid replay projectile angles");
            }
            let index = record
                .smoke_field
                .as_deref()
                .map(|field| {
                    Budget::smoke(&record.kind, record.phase)?;
                    let before = fields.entries.len();
                    let (index, bytes) = fields.index(field, smoke_field_size)?;
                    if fields.entries.len() > before {
                        budget.expanded(bytes)?;
                    }
                    Ok::<_, &'static str>(index)
                })
                .transpose()?;
            Ok(Projectile::from_frame(record, index))
        })
        .collect()
}

pub(super) fn restore_projectiles(
    records: Vec<Projectile<'_>>,
    fields: &[SharedField],
) -> Result<Vec<ReplayProjectile>, &'static str> {
    records
        .into_iter()
        .map(|record| {
            let field = record
                .smoke_field
                .map(|index| {
                    Budget::smoke(&record.kind, record.phase)?;
                    fields
                        .get(index as usize)
                        .cloned()
                        .ok_or("invalid replay smoke field reference")
                })
                .transpose()?;
            let projectile = record.into_frame(field);
            if !projectile.valid_angles() {
                return Err("invalid replay projectile angles");
            }
            Ok(projectile)
        })
        .collect()
}
