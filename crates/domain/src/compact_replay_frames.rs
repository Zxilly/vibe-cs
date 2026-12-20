//! Internal serialization for replay worker and cache artifacts.
//! A smoke field or inventory is stored once. Samples name their zero-based
//! table indices.

use std::{borrow::Cow, fmt, marker::PhantomData, sync::Arc};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};

use crate::{
    REPLAY_MAX_FLAMES, REPLAY_MAX_FRAMES, REPLAY_MAX_PLAYER_RECORDS, REPLAY_MAX_POSE_SAMPLES,
    REPLAY_MAX_WEAPON_FIRES_PER_FRAME, ReplayBomb, ReplayEyeSample, ReplayFrame, ReplayInputState,
    ReplayInventory, ReplayKickSample, ReplayMotion, ReplayPaint, ReplayPlayer, ReplayPose,
    ReplayPoseSample, ReplayProjectile, ReplayProjectilePhase, ReplaySide, ReplaySmokeKeyframe,
    ReplayView, ReplayWeaponFire,
};

mod motion;
pub(crate) mod round;
mod tables;

use tables::{
    Budget, Dictionary, FieldTable, encode_projectiles, inventory_size, restore_fields,
    restore_projectiles,
};

const MAX_PROJECTILES_PER_SAMPLE: usize = 512;
const MAX_PLAYERS_PER_SAMPLE: usize = 64;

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
    input: Option<ReplayInputState>,
    side: Option<ReplaySide>,
    character: Option<u16>,
    duck: f32,
    weapon_item: Option<u16>,
    weapon_paint: Option<ReplayPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "motion")]
    motion: Option<ReplayMotion>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_pose",
        deserialize_with = "read_pose"
    )]
    pose: Option<Cow<'a, ReplayPose>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_view",
        deserialize_with = "read_view"
    )]
    view: Option<Cow<'a, ReplayView>>,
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
    #[serde(borrow)]
    owner_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    kind: Cow<'a, str>,
    phase: ReplayProjectilePhase,
    start_tick: u64,
    end_tick: u64,
    position: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    angles: Option<[f32; 3]>,
    active: bool,
    radius: Option<f64>,
    masks_vision: bool,
    #[serde(deserialize_with = "read_flames")]
    flames: Cow<'a, [[f64; 3]]>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_index"
    )]
    smoke_field: Option<u32>,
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

// Tuples avoid repeating the keys on every bone-layer sample in a match.
// Keep velocity at the original precision in the worker and indexed cache.
#[allow(clippy::ref_option, reason = "serde passes a reference to the field")]
fn write_view<S: Serializer>(
    value: &Option<Cow<'_, ReplayView>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    struct Eyes<'a>(&'a [ReplayEyeSample]);
    struct Kicks<'a>(&'a [ReplayKickSample]);
    impl Serialize for Eyes<'_> {
        fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
            serializer.collect_seq(
                self.0
                    .iter()
                    .map(|s| (s.offset, s.position, s.eye_z, s.pitch, s.yaw)),
            )
        }
    }
    impl Serialize for Kicks<'_> {
        fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
            serializer.collect_seq(self.0.iter().map(|s| (s.time, s.angles)))
        }
    }
    let Some(view) = value else {
        return serializer.serialize_none();
    };
    (Eyes(&view.eyes), Kicks(&view.kicks)).serialize(serializer)
}

fn read_view<'a, 'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Cow<'a, ReplayView>>, D::Error> {
    type Eyes =
        BoundedList<(u8, [f32; 3], f32, f32, f32), { crate::REPLAY_VIEW_TICKS as usize - 1 }>;
    type Kicks = BoundedList<(u16, [f32; 5]), { crate::REPLAY_MAX_KICK_SAMPLES }>;
    let (eyes, kicks) = <(Eyes, Kicks)>::deserialize(deserializer)?;
    let view = ReplayView {
        eyes: eyes
            .0
            .into_iter()
            .map(|(offset, position, eye_z, pitch, yaw)| ReplayEyeSample {
                offset,
                position,
                eye_z,
                pitch,
                yaw,
            })
            .collect(),
        kicks: kicks
            .0
            .into_iter()
            .map(|(time, angles)| ReplayKickSample { time, angles })
            .collect(),
    };
    if !view.valid() {
        return Err(de::Error::custom("invalid spectator samples"));
    }
    Ok(Some(Cow::Owned(view)))
}

#[allow(clippy::ref_option, reason = "serde passes a reference to the field")]
fn write_pose<S: Serializer>(
    value: &Option<Cow<'_, ReplayPose>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    fn pack(s: &ReplayPoseSample) -> (&str, u16, u16) {
        (&s.clip, s.phase, s.weight)
    }
    struct Samples<'a>(&'a [ReplayPoseSample]);
    impl Serialize for Samples<'_> {
        fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
            serializer.collect_seq(self.0.iter().map(pack))
        }
    }
    let Some(pose) = value else {
        return serializer.serialize_none();
    };
    (
        Samples(&pose.samples),
        pose.velocity,
        pose.body_yaw,
        pose.aim.map(|a| (a.yaw, a.pitch, a.weapon_drop, a.crouch)),
        Samples(&pose.upper_body),
        pose.fire.as_ref().map(pack),
        Samples(&pose.jump),
        Samples(&pose.flinch),
    )
        .serialize(serializer)
}

fn read_pose<'a, 'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Cow<'a, ReplayPose>>, D::Error> {
    type Sample = (String, u16, u16);
    type Packed = (
        BoundedList<Sample, REPLAY_MAX_POSE_SAMPLES>,
        Option<[f32; 3]>,
        Option<f32>,
        Option<(u16, u16, u8, u8)>,
        BoundedList<Sample, REPLAY_MAX_POSE_SAMPLES>,
        Option<Sample>,
        BoundedList<Sample, REPLAY_MAX_POSE_SAMPLES>,
        BoundedList<Sample, REPLAY_MAX_POSE_SAMPLES>,
    );
    let (samples, velocity, body_yaw, aim, upper_body, fire, jump, flinch) =
        Packed::deserialize(deserializer)?;
    let unpack = |(clip, phase, weight)| ReplayPoseSample {
        clip,
        phase,
        weight,
    };
    let pose = ReplayPose {
        samples: samples.0.into_iter().map(unpack).collect(),
        upper_body: upper_body.0.into_iter().map(unpack).collect(),
        jump: jump.0.into_iter().map(unpack).collect(),
        flinch: flinch.0.into_iter().map(unpack).collect(),
        velocity,
        body_yaw,
        aim: aim.map(|(yaw, pitch, weapon_drop, crouch)| crate::ReplayAim {
            yaw,
            pitch,
            weapon_drop,
            crouch,
        }),
        fire: fire.map(unpack),
    };
    if !pose.valid() {
        return Err(de::Error::custom("invalid player pose"));
    }
    Ok(Some(Cow::Owned(pose)))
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
    smoke_fields: Vec<&'a [ReplaySmokeKeyframe]>,
    inventories: Vec<&'a ReplayInventory>,
    samples: Vec<Sample<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decoded<'a> {
    smoke_fields: FieldTable,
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
            pose: value.pose.as_ref().map(Cow::Borrowed),
            view: value.view.as_deref().map(Cow::Borrowed),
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
            pose: self.pose.map(Cow::into_owned),
            view: self.view.map(|v| Box::new(v.into_owned())),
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
    fn from_frame(value: &'a ReplayProjectile, smoke_field: Option<u32>) -> Self {
        Self {
            id: Cow::Borrowed(&value.id),
            owner_id: value.owner_id.as_deref().map(Cow::Borrowed),
            kind: Cow::Borrowed(&value.kind),
            phase: value.phase,
            start_tick: value.start_tick,
            end_tick: value.end_tick,
            position: value.position,
            angles: value.angles,
            active: value.active,
            radius: value.radius,
            masks_vision: value.masks_vision,
            flames: Cow::Borrowed(&value.flames),
            smoke_field,
            smoke_color: value.smoke_color,
        }
    }

    fn into_frame(self, smoke_field: Option<Arc<[ReplaySmokeKeyframe]>>) -> ReplayProjectile {
        ReplayProjectile {
            id: self.id.into_owned(),
            owner_id: self.owner_id.map(Cow::into_owned),
            kind: self.kind.into_owned(),
            phase: self.phase,
            start_tick: self.start_tick,
            end_tick: self.end_tick,
            position: self.position,
            angles: self.angles,
            active: self.active,
            radius: self.radius,
            masks_vision: self.masks_vision,
            flames: self.flames.into_owned(),
            smoke_field,
            smoke_color: self.smoke_color,
        }
    }
}

/// Serializes dense frames using dictionaries for smoke fields and inventory.
///
/// # Errors
/// Returns an error if the frames exceed the replay bounds or contain an
/// invalid attachment, or if the serializer cannot write the artifact.
pub fn serialize<S: Serializer>(frames: &[ReplayFrame], serializer: S) -> Result<S::Ok, S::Error> {
    if frames.len() > REPLAY_MAX_FRAMES {
        return Err(ser::Error::custom("too many replay frames"));
    }
    let mut budget = Budget::default();
    let mut shapes = Dictionary::<[ReplaySmokeKeyframe]>::new();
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
        let projectiles = encode_projectiles(&frame.projectiles, &mut shapes, &mut budget)
            .map_err(ser::Error::custom)?;
        samples.push(Sample {
            tick: frame.tick,
            players,
            projectiles,
            weapon_fires: Cow::Borrowed(&frame.weapon_fires),
            bomb: frame.bomb.as_ref().map(Cow::Borrowed),
        });
    }
    Encoded {
        smoke_fields: shapes.entries,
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
        smoke_fields: BoundedList(smoke_fields),
        inventories: BoundedList(inventories),
        samples: BoundedList(samples),
    } = Decoded::deserialize(deserializer)?;
    let mut budget = Budget::default();
    let smoke_fields = restore_fields(smoke_fields, &mut budget).map_err(de::Error::custom)?;
    let inventory_sizes = inventories
        .iter()
        .map(inventory_size)
        .collect::<Result<Vec<_>, _>>()
        .map_err(de::Error::custom)?;
    let inventories: Vec<_> = inventories.into_iter().map(Arc::new).collect();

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
            let projectiles = restore_projectiles(sample.projectiles, &smoke_fields)
                .map_err(de::Error::custom)?;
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
