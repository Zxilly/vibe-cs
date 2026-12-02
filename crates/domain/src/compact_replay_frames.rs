//! Internal serialization for whole-match worker and cache artifacts.
//! A smoke shape or inventory is stored once. Samples name their zero-based
//! table indices.

use std::{
    borrow::Cow,
    collections::{HashMap, hash_map::Entry},
    fmt,
    hash::Hash,
    marker::PhantomData,
    sync::Arc,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};

use crate::{
    REPLAY_MAX_EFFECT_RECORDS, REPLAY_MAX_FLAMES, REPLAY_MAX_FRAMES, REPLAY_MAX_PLAYER_RECORDS,
    REPLAY_MAX_WEAPON_FIRES, REPLAY_MAX_WEAPON_FIRES_PER_FRAME, ReplayBomb, ReplayFrame,
    ReplayInputState, ReplayInventory, ReplayMotion, ReplayPaint, ReplayPlayer, ReplayProjectile,
    ReplayProjectilePhase, ReplaySide, ReplaySmokeRun, ReplayWeaponFire,
    analysis::deserialize_required_nullable,
};

const SMOKE_CELLS: usize = 32 * 32 * 32;
const MAX_PROJECTILES_PER_SAMPLE: usize = 512;
const MAX_PLAYERS_PER_SAMPLE: usize = 64;
// Bound the allocations made by expanding a compact artifact independently
// from the file-size bound imposed by its worker and cache readers.
const MAX_EXPANDED_BYTES: usize = 512 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample<'a> {
    tick: u64,
    #[serde(
        borrow,
        deserialize_with = "bounded_vec::<_, _, MAX_PLAYERS_PER_SAMPLE>"
    )]
    players: Vec<Player<'a>>,
    #[serde(
        borrow,
        deserialize_with = "bounded_vec::<_, _, MAX_PROJECTILES_PER_SAMPLE>"
    )]
    projectiles: Vec<Projectile<'a>>,
    #[serde(
        default,
        skip_serializing_if = "weapon_fires_empty",
        deserialize_with = "read_weapon_fires"
    )]
    weapon_fires: Cow<'a, [ReplayWeaponFire]>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    bomb: Option<Cow<'a, ReplayBomb>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Player<'a> {
    #[serde(borrow)]
    id: Cow<'a, str>,
    #[serde(borrow)]
    name: Cow<'a, str>,
    #[serde(borrow)]
    team: Cow<'a, str>,
    position: [f64; 3],
    yaw: f64,
    pitch: f64,
    health: u32,
    armor: u32,
    alive: bool,
    #[serde(borrow)]
    weapon: Cow<'a, str>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    input: Option<ReplayInputState>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    side: Option<ReplaySide>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    character: Option<u16>,
    duck: f32,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    weapon_item: Option<u16>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    weapon_paint: Option<ReplayPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion: Option<ReplayMotion>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_index"
    )]
    inventory: Option<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Projectile<'a> {
    #[serde(borrow)]
    id: Cow<'a, str>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    owner_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    kind: Cow<'a, str>,
    phase: ReplayProjectilePhase,
    start_tick: u64,
    end_tick: u64,
    position: [f64; 3],
    active: bool,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    radius: Option<f64>,
    masks_vision: bool,
    #[serde(deserialize_with = "read_flames")]
    flames: Cow<'a, [[f64; 3]]>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_index"
    )]
    smoke_voxels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    smoke_color: Option<[u8; 3]>,
}

fn weapon_fires_empty(fires: &[ReplayWeaponFire]) -> bool {
    fires.is_empty()
}

fn read_weapon_fires<'a, 'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Cow<'a, [ReplayWeaponFire]>, D::Error> {
    bounded_vec::<_, _, REPLAY_MAX_WEAPON_FIRES_PER_FRAME>(deserializer).map(Cow::Owned)
}

fn read_index<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(deserializer).map(Some)
}

fn read_flames<'a, 'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Cow<'a, [[f64; 3]]>, D::Error> {
    bounded_vec::<_, _, REPLAY_MAX_FLAMES>(deserializer).map(Cow::Owned)
}

#[derive(Serialize)]
struct Encoded<'a> {
    smoke_shapes: Vec<&'a [ReplaySmokeRun]>,
    inventories: Vec<&'a ReplayInventory>,
    samples: Vec<Sample<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decoded<'a> {
    smoke_shapes: BoundedList<BoundedList<ReplaySmokeRun, SMOKE_CELLS>, REPLAY_MAX_EFFECT_RECORDS>,
    inventories: BoundedList<ReplayInventory, REPLAY_MAX_PLAYER_RECORDS>,
    #[serde(borrow)]
    samples: BoundedList<Sample<'a>, REPLAY_MAX_FRAMES>,
}

impl<'a> Player<'a> {
    fn from_frame(value: &'a ReplayPlayer, inventory: Option<u32>) -> Self {
        Self {
            id: Cow::Borrowed(&value.id),
            name: Cow::Borrowed(&value.name),
            team: Cow::Borrowed(&value.team),
            position: value.position,
            yaw: value.yaw,
            pitch: value.pitch,
            health: value.health,
            armor: value.armor,
            alive: value.alive,
            weapon: Cow::Borrowed(&value.weapon),
            input: value.input,
            side: value.side,
            character: value.character,
            duck: value.duck,
            weapon_item: value.weapon_item,
            weapon_paint: value.weapon_paint,
            motion: value.motion,
            inventory,
        }
    }

    fn into_frame(self, inventory: Option<Arc<ReplayInventory>>) -> ReplayPlayer {
        ReplayPlayer {
            id: self.id.into_owned(),
            name: self.name.into_owned(),
            team: self.team.into_owned(),
            position: self.position,
            yaw: self.yaw,
            pitch: self.pitch,
            health: self.health,
            armor: self.armor,
            alive: self.alive,
            weapon: self.weapon.into_owned(),
            input: self.input,
            side: self.side,
            character: self.character,
            duck: self.duck,
            weapon_item: self.weapon_item,
            weapon_paint: self.weapon_paint,
            motion: self.motion,
            inventory,
        }
    }
}

struct BoundedList<T, const LIMIT: usize>(Vec<T>);

fn bounded_vec<'de, D, T, const LIMIT: usize>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    BoundedList::<T, LIMIT>::deserialize(deserializer).map(|values| values.0)
}

impl<'de, T: Deserialize<'de>, const LIMIT: usize> Deserialize<'de> for BoundedList<T, LIMIT> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ListVisitor<T, const LIMIT: usize>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>, const LIMIT: usize> de::Visitor<'de> for ListVisitor<T, LIMIT> {
            type Value = BoundedList<T, LIMIT>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "an array of at most {LIMIT} replay entries")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                if let Some(size) = sequence.size_hint()
                    && size > LIMIT
                {
                    return Err(de::Error::invalid_length(size, &self));
                }
                let mut values = Vec::new();
                while values.len() < LIMIT {
                    let Some(value) = sequence.next_element()? else {
                        return Ok(BoundedList(values));
                    };
                    values.push(value);
                }
                if sequence.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(LIMIT + 1, &self));
                }
                Ok(BoundedList(values))
            }
        }

        deserializer.deserialize_seq(ListVisitor(PhantomData))
    }
}

impl<'a> Projectile<'a> {
    fn from_frame(value: &'a ReplayProjectile, smoke_voxels: Option<u32>) -> Self {
        Self {
            id: Cow::Borrowed(&value.id),
            owner_id: value.owner_id.as_deref().map(Cow::Borrowed),
            kind: Cow::Borrowed(&value.kind),
            phase: value.phase,
            start_tick: value.start_tick,
            end_tick: value.end_tick,
            position: value.position,
            active: value.active,
            radius: value.radius,
            masks_vision: value.masks_vision,
            flames: Cow::Borrowed(&value.flames),
            smoke_voxels,
            smoke_color: value.smoke_color,
        }
    }

    fn into_frame(self, smoke_voxels: Option<Arc<[ReplaySmokeRun]>>) -> ReplayProjectile {
        ReplayProjectile {
            id: self.id.into_owned(),
            owner_id: self.owner_id.map(Cow::into_owned),
            kind: self.kind.into_owned(),
            phase: self.phase,
            start_tick: self.start_tick,
            end_tick: self.end_tick,
            position: self.position,
            active: self.active,
            radius: self.radius,
            masks_vision: self.masks_vision,
            flames: self.flames.into_owned(),
            smoke_voxels,
            smoke_color: self.smoke_color,
        }
    }
}

#[derive(Default)]
struct Budget {
    players: usize,
    effects: usize,
    weapon_fires: usize,
    bytes: usize,
}

impl Budget {
    fn sample(&mut self, players: usize, effects: usize) -> Result<(), &'static str> {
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

    fn fires(&mut self, fires: &[ReplayWeaponFire]) -> Result<(), &'static str> {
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
        }) {
            return Err("invalid weapon fire record");
        }
        Ok(())
    }

    fn smoke(
        &mut self,
        bytes: usize,
        kind: &str,
        phase: ReplayProjectilePhase,
    ) -> Result<(), &'static str> {
        if kind != "smoke" || phase != ReplayProjectilePhase::Effect {
            return Err("only a smoke effect can have a smoke shape");
        }
        self.expanded(bytes)
    }

    fn expanded(&mut self, bytes: usize) -> Result<(), &'static str> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MAX_EXPANDED_BYTES {
            return Err("expanded replay attachments exceed their size limit");
        }
        Ok(())
    }
}

fn shape_size(shape: &[ReplaySmokeRun]) -> Result<usize, &'static str> {
    let mut previous = 0;
    for &(start, count, density) in shape {
        let start = usize::from(start);
        let end = start + usize::from(count);
        if count == 0 || density == 0 || start < previous || end > SMOKE_CELLS {
            return Err("invalid smoke shape run");
        }
        previous = end;
    }
    Ok(size_of_val(shape))
}

fn inventory_size(inventory: &ReplayInventory) -> Result<usize, &'static str> {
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

struct Dictionary<'a, T: ?Sized> {
    indices: HashMap<&'a T, (u32, usize)>,
    allocations: HashMap<*const T, (u32, usize)>,
    entries: Vec<&'a T>,
}

impl<'a, T: Hash + Eq + ?Sized> Dictionary<'a, T> {
    fn new() -> Self {
        Self {
            indices: HashMap::new(),
            allocations: HashMap::new(),
            entries: Vec::new(),
        }
    }

    fn index(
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

/// Serializes dense frames using dictionaries for smoke shapes and inventory.
///
/// # Errors
/// Returns an error if the frames exceed the replay bounds or contain an
/// invalid attachment, or if the serializer cannot write the artifact.
pub fn serialize<S: Serializer>(frames: &[ReplayFrame], serializer: S) -> Result<S::Ok, S::Error> {
    if frames.len() > REPLAY_MAX_FRAMES {
        return Err(ser::Error::custom("too many replay frames"));
    }
    let mut budget = Budget::default();
    let mut shapes = Dictionary::<[ReplaySmokeRun]>::new();
    let mut inventories = Dictionary::<ReplayInventory>::new();
    let mut samples = Vec::with_capacity(frames.len());
    for frame in frames {
        budget
            .sample(frame.players.len(), frame.projectiles.len())
            .map_err(ser::Error::custom)?;
        budget
            .fires(&frame.weapon_fires)
            .map_err(ser::Error::custom)?;
        let mut players = Vec::with_capacity(frame.players.len());
        for player in &frame.players {
            let inventory = player
                .inventory
                .as_ref()
                .map(|value| {
                    let (index, bytes) = inventories.index(value, inventory_size)?;
                    budget.expanded(bytes)?;
                    Ok::<_, &'static str>(index)
                })
                .transpose()
                .map_err(ser::Error::custom)?;
            players.push(Player::from_frame(player, inventory));
        }
        let mut projectiles = Vec::with_capacity(frame.projectiles.len());
        for call in &frame.projectiles {
            if call.flames.len() > REPLAY_MAX_FLAMES {
                return Err(ser::Error::custom("too many replay flames"));
            }
            let smoke = call
                .smoke_voxels
                .as_deref()
                .map(|shape| {
                    let (index, bytes) = shapes.index(shape, shape_size)?;
                    budget.smoke(bytes, &call.kind, call.phase)?;
                    Ok::<_, &'static str>(index)
                })
                .transpose()
                .map_err(ser::Error::custom)?;
            projectiles.push(Projectile::from_frame(call, smoke));
        }
        samples.push(Sample {
            tick: frame.tick,
            players,
            projectiles,
            weapon_fires: Cow::Borrowed(&frame.weapon_fires),
            bomb: frame.bomb.as_ref().map(Cow::Borrowed),
        });
    }
    Encoded {
        smoke_shapes: shapes.entries,
        inventories: inventories.entries,
        samples,
    }
    .serialize(serializer)
}

/// Restores dense frames and validates references before expanding attachments.
///
/// # Errors
/// Returns an error for malformed input, invalid attached data or references,
/// or an artifact that exceeds its record or expanded size bounds.
pub fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ReplayFrame>, D::Error> {
    let Decoded {
        smoke_shapes: BoundedList(smoke_shapes),
        inventories: BoundedList(inventories),
        samples: BoundedList(samples),
    } = Decoded::deserialize(deserializer)?;
    let smoke_shapes = smoke_shapes
        .into_iter()
        .map(|BoundedList(shape)| {
            shape_size(&shape).map_err(de::Error::custom)?;
            Ok(Arc::<[ReplaySmokeRun]>::from(shape))
        })
        .collect::<Result<Vec<_>, D::Error>>()?;
    let inventory_sizes = inventories
        .iter()
        .map(inventory_size)
        .collect::<Result<Vec<_>, _>>()
        .map_err(de::Error::custom)?;
    let inventories: Vec<_> = inventories.into_iter().map(Arc::new).collect();
    let mut budget = Budget::default();
    samples
        .into_iter()
        .map(|sample| {
            budget
                .sample(sample.players.len(), sample.projectiles.len())
                .map_err(de::Error::custom)?;
            budget
                .fires(&sample.weapon_fires)
                .map_err(de::Error::custom)?;
            let players = sample
                .players
                .into_iter()
                .map(|player| {
                    let inventory = player
                        .inventory
                        .map(|index| {
                            let index = index as usize;
                            let inventory = inventories.get(index).ok_or_else(|| {
                                de::Error::custom("invalid replay inventory reference")
                            })?;
                            budget
                                .expanded(inventory_sizes[index])
                                .map_err(de::Error::custom)?;
                            Ok(inventory.clone())
                        })
                        .transpose()?;
                    Ok(player.into_frame(inventory))
                })
                .collect::<Result<_, D::Error>>()?;
            let projectiles = sample
                .projectiles
                .into_iter()
                .map(|projectile| {
                    let shape = projectile
                        .smoke_voxels
                        .map(|index| {
                            let shape = smoke_shapes.get(index as usize).ok_or_else(|| {
                                de::Error::custom("invalid replay smoke shape reference")
                            })?;
                            budget
                                .smoke(
                                    size_of_val(shape.as_ref()),
                                    &projectile.kind,
                                    projectile.phase,
                                )
                                .map_err(de::Error::custom)?;
                            Ok(shape.clone())
                        })
                        .transpose()?;
                    Ok(projectile.into_frame(shape))
                })
                .collect::<Result<_, D::Error>>()?;
            Ok(ReplayFrame {
                tick: sample.tick,
                players,
                projectiles,
                weapon_fires: sample.weapon_fires.into_owned(),
                bomb: sample.bomb.map(Cow::into_owned),
            })
        })
        .collect()
}
