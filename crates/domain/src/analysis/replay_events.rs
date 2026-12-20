use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{ReplayBomb, ReplayPlayer, ReplayProjectile};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayFrame {
    pub tick: u64,
    pub players: Vec<ReplayPlayer>,
    pub projectiles: Vec<ReplayProjectile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weapon_fires: Vec<ReplayWeaponFire>,
    pub bomb: Option<ReplayBomb>,
}

/// A finite segment recorded by a Demo bullet impact effect and matched to its weapon discharge.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayBulletTrace {
    pub tick: u64,
    pub start: [f32; 3],
    pub end: [f32; 3],
}

/// Bound the event table independently of the number of spatial samples.
pub const REPLAY_MAX_BULLET_TRACES: usize = 1_000_000;
pub const REPLAY_BULLET_TRACE_LOOKBACK_SECONDS: f64 = 1.0;

#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn first_bullet_trace_tick(start: u64, tick_rate: f64) -> u64 {
    start.saturating_sub((REPLAY_BULLET_TRACE_LOOKBACK_SECONDS * tick_rate).ceil() as u64)
}

#[must_use]
#[allow(
    clippy::float_cmp,
    reason = "identical endpoints describe a zero-length source segment"
)]
pub fn valid_bullet_traces(
    rows: &[ReplayBulletTrace],
    start: u64,
    end: u64,
    tick_rate: f64,
) -> bool {
    let first = first_bullet_trace_tick(start, tick_rate);
    rows.len() <= REPLAY_MAX_BULLET_TRACES
        && rows.windows(2).all(|pair| pair[0].tick <= pair[1].tick)
        && rows.iter().all(|trace| {
            (first..=end).contains(&trace.tick)
                && trace
                    .start
                    .iter()
                    .chain(&trace.end)
                    .all(|coord| coord.is_finite())
                && trace.start != trace.end
        })
}

/// A positioned HE detonation identified by its original demo tick and entity index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayHeDetonation {
    pub tick: u64,
    pub entity_id: u32,
    pub position: [f64; 3],
}

pub const REPLAY_MAX_HE_DETONATIONS: usize = 65_536;
pub const REPLAY_HE_LOOKBACK_SECONDS: f64 = 5.0;

#[must_use]
pub fn valid_he_detonations(
    rows: &[ReplayHeDetonation],
    start: u64,
    end: u64,
    tick_rate: f64,
) -> bool {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let first = start.saturating_sub((REPLAY_HE_LOOKBACK_SECONDS * tick_rate).ceil() as u64);
    rows.len() <= REPLAY_MAX_HE_DETONATIONS
        && rows
            .windows(2)
            .all(|w| (w[0].tick, w[0].entity_id) < (w[1].tick, w[1].entity_id))
        && rows.iter().all(|r| {
            (first..=end).contains(&r.tick)
                && r.position.iter().all(|v| v.abs() <= f64::from(f32::MAX))
        })
}

/// Source origin and flight angles after recorded spread. Observed endpoints are separate traces.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayFireRay {
    pub origin: [f32; 3],
    pub pitch: f32,
    pub yaw: f32,
}

impl ReplayFireRay {
    #[must_use]
    pub fn is_finite(self) -> bool {
        self.origin.into_iter().all(f32::is_finite)
            && self.pitch.is_finite()
            && self.yaw.is_finite()
    }
}

/// A recorded weapon discharge at the original Demo tick.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayWeaponFire {
    pub player_id: String,
    pub tick: u64,
    pub weapon_item: u16,
    pub silenced: bool,
    pub weapon_entity: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ray: Option<ReplayFireRay>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayHurtEvent {
    pub tick: u64,
    pub victim_player_id: String,
    pub attacker_player_id: Option<String>,
    pub hitgroup: u8,
    pub damage: u16,
    pub headshot: bool,
    pub armor_damage: u16,
}

/// Pose and impact evidence tied to the packet tick of a death.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayRagdoll {
    /// World coordinates of the two pawns in the killing packet.
    pub victim_position: [f32; 3],
    pub attacker_position: Option<[f32; 3]>,
    pub ragdoll_origin: Option<[f32; 3]>,
    pub ragdoll_velocity: Option<[f32; 3]>,
    /// Native impulse, or a unit shot direction when `force_is_direction` is set.
    pub ragdoll_force: Option<[f32; 3]>,
    pub force_is_direction: bool,
    pub impact_position: Option<[f32; 3]>,
    pub force_bone: Option<i16>,
    pub death_yaw: Option<f32>,
    pub death_pose: Option<i16>,
    pub death_frame: Option<i16>,
}

/// An unparented weapon transform in Source world coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayWeaponDropSample {
    pub tick: u64,
    pub position: [f32; 3],
    /// Source pitch, yaw and roll in degrees.
    pub angles: [f32; 3],
}

/// One continuous interval between release on death and pickup or removal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayDroppedWeapon {
    pub weapon_item: u16,
    pub weapon_entity: u32,
    /// First absent tick. Null when the replay window ends before removal.
    pub end_tick: Option<u64>,
    pub samples: Vec<ReplayWeaponDropSample>,
}

pub const REPLAY_MAX_WEAPONS_PER_DEATH: usize = 3;
pub const REPLAY_MAX_WEAPON_DROP_SAMPLES: usize = 4096;

#[must_use]
pub fn replay_droppable_weapon(item: u16) -> bool {
    matches!(
        item,
        1..=4 | 7..=11 | 13..=14 | 16..=17 | 19 | 23..=36 | 38..=40 | 43..=48 | 60..=61 | 63..=64
    )
}

impl ReplayDroppedWeapon {
    fn valid(&self, death: u64, end: u64) -> bool {
        replay_droppable_weapon(self.weapon_item)
            && super::valid_replay_weapon_entity(self.weapon_entity)
            && self.end_tick.is_none_or(|tick| tick <= end)
            && self.samples.len() <= REPLAY_MAX_WEAPON_DROP_SAMPLES
            && self.samples.first().is_some_and(|s| s.tick == death)
            && self.samples.array_windows().all(|[a, b]| a.tick < b.tick)
            && self.samples.iter().all(|s| {
                s.tick <= end
                    && self.end_tick.is_none_or(|until| s.tick < until)
                    && s.position.into_iter().all(|axis| axis.abs() <= 16_384.)
                    && s.angles.into_iter().all(|axis| axis.abs() <= 180.)
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayDeathEvent {
    pub tick: u64,
    pub victim_player_id: String,
    pub attacker_player_id: Option<String>,
    pub weapon_item: Option<u16>,
    pub hitgroup: Option<u8>,
    pub headshot: bool,
    pub penetrated: u8,
    pub noscope: bool,
    pub throughsmoke: bool,
    /// Absent when the recording has no resolvable victim pawn at the event.
    #[ts(optional = nullable)]
    pub ragdoll: Option<ReplayRagdoll>,
    /// Firearms, Zeus and unthrown grenades observed detaching from the victim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped_weapons: Vec<ReplayDroppedWeapon>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayGrenadeKind {
    Flash,
    He,
    Smoke,
    Molotov,
    Decoy,
    Incendiary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayGrenadeThrowEvent {
    pub tick: u64,
    pub player_id: String,
    pub kind: ReplayGrenadeKind,
    pub strength: Option<f32>,
}

pub const REPLAY_MAX_COMBAT_EVENTS_PER_KIND: usize = 100_000;

fn valid_replay_event_ticks(
    mut ticks: impl ExactSizeIterator<Item = u64>,
    start: u64,
    end: u64,
) -> bool {
    let mut previous = start;
    ticks.len() <= REPLAY_MAX_COMBAT_EVENTS_PER_KIND
        && ticks.all(|tick| {
            let valid = (previous..=end).contains(&tick);
            previous = tick;
            valid
        })
}

fn valid_ragdoll(ragdoll: &ReplayRagdoll, has_attacker: bool) -> bool {
    let coordinate = |point: [f32; 3]| point.into_iter().all(|axis| axis.abs() <= 1_000_000.0);
    let finite = |vector: [f32; 3]| vector.into_iter().all(f32::is_finite);
    coordinate(ragdoll.victim_position)
        && ragdoll
            .attacker_position
            .is_none_or(|point| has_attacker && coordinate(point))
        && ragdoll.ragdoll_origin.is_none_or(coordinate)
        && ragdoll.impact_position.is_none_or(coordinate)
        && ragdoll.ragdoll_velocity.is_none_or(finite)
        && ragdoll.ragdoll_force.is_none_or(finite)
        && (!ragdoll.force_is_direction
            || (ragdoll.attacker_position.is_some()
                && ragdoll.ragdoll_force.is_some_and(|force| {
                    (force.into_iter().map(|axis| axis * axis).sum::<f32>() - 1.0).abs() <= 0.001
                })))
        && ragdoll.death_yaw.is_none_or(|angle| angle.abs() <= 360.0)
}

/// Shared validation for the sparse event tables in replay artifacts and ARPL.
#[must_use]
pub fn valid_replay_combat_events(
    hurt: &[ReplayHurtEvent],
    death: &[ReplayDeathEvent],
    throws: &[ReplayGrenadeThrowEvent],
    [start, end]: [u64; 2],
    has_player: impl Fn(&str) -> bool,
) -> bool {
    valid_replay_event_ticks(hurt.iter().map(|event| event.tick), start, end)
        && valid_replay_event_ticks(death.iter().map(|event| event.tick), start, end)
        && valid_replay_event_ticks(throws.iter().map(|event| event.tick), start, end)
        && hurt.iter().all(|event| {
            has_player(&event.victim_player_id)
                && event.attacker_player_id.as_deref().is_none_or(&has_player)
                && event.headshot == (event.hitgroup == 1)
        })
        && death.iter().all(|event| {
            has_player(&event.victim_player_id)
                && event.attacker_player_id.as_deref().is_none_or(&has_player)
                && event.hitgroup != Some(u8::MAX)
                && event
                    .weapon_item
                    .is_none_or(|item| item != 0 && item != u16::MAX)
                && event.ragdoll.as_ref().is_none_or(|ragdoll| {
                    valid_ragdoll(ragdoll, event.attacker_player_id.is_some())
                })
                && event.dropped_weapons.len() <= REPLAY_MAX_WEAPONS_PER_DEATH
                && event.dropped_weapons.iter().enumerate().all(|(i, weapon)| {
                    weapon.valid(event.tick, end)
                        && event.dropped_weapons[..i]
                            .iter()
                            .all(|other| other.weapon_entity != weapon.weapon_entity)
                })
        })
        && throws.iter().all(|event| {
            has_player(&event.player_id)
                && event
                    .strength
                    .is_none_or(|strength| (0.0..=1.0).contains(&strength))
        })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayFidelityMode {
    /// Periodic entity snapshots are the spatial source.
    EntitySnapshots,
    /// Entity snapshots are enriched with event-only utility/objective evidence.
    Hybrid,
}

/// Machine-readable replay provenance. Consumers must use `tick_rate` and the
/// source tick distance between frames rather than assuming a fixed frame rate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayFidelityMetadata {
    pub mode: ReplayFidelityMode,
    pub tick_rate: f64,
    pub frame_count: u64,
    pub positioned_event_count: u64,
    pub start_tick: u64,
    pub end_tick: u64,
    /// Packet evidence for map placements, transmitted in its own ARPL table.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dynamic_props: Option<Vec<ReplayDynamicProp>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayDynamicPropKind {
    Breakable,
    RotatingDoor,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayDynamicPropState {
    pub tick: u32,
    pub intact: bool,
    /// Source pitch, yaw, roll in degrees.
    pub angles: [f32; 3],
    /// The door moved continuously from the previous keyframe to this one.
    pub interpolate: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayDynamicProp {
    /// Replay-local identity from the first recorded entity handle at this spawn.
    pub id: u32,
    pub kind: ReplayDynamicPropKind,
    pub spawn_origin: [f32; 3],
    pub spawn_angles: [f32; 3],
    pub name: Option<String>,
    pub states: Vec<ReplayDynamicPropState>,
}

pub const REPLAY_MAX_DYNAMIC_PROPS: usize = 4_096;
pub const REPLAY_MAX_DYNAMIC_PROP_STATES: usize = 1_000_000;

#[must_use]
#[expect(
    clippy::float_cmp,
    reason = "replay flags and spawn poses require exact decoded values"
)]
pub fn valid_replay_dynamic_props(props: &[ReplayDynamicProp], start: u64, end: u64) -> bool {
    let valid_angles = |angles: [f32; 3]| angles.iter().all(|angle| angle.abs() <= 360.0);
    let mut state_count = 0;
    let mut ids = std::collections::HashSet::new();
    props.len() <= REPLAY_MAX_DYNAMIC_PROPS
        && props.iter().all(|prop| {
            state_count += prop.states.len();
            let mut previous = None::<ReplayDynamicPropState>;
            state_count <= REPLAY_MAX_DYNAMIC_PROP_STATES
                && ids.insert(prop.id)
                && prop
                    .name
                    .as_ref()
                    .is_none_or(|name| !name.is_empty() && name.len() <= 512)
                && prop
                    .spawn_origin
                    .iter()
                    .all(|value| value.abs() <= 1_000_000.0)
                && valid_angles(prop.spawn_angles)
                && !prop.states.is_empty()
                && prop.states.iter().all(|state| {
                    let ordered = previous.is_none_or(|prev| prev.tick < state.tick);
                    let continuous = previous.is_some_and(|prev| prev.angles != state.angles);
                    previous = Some(*state);
                    (start..=end).contains(&u64::from(state.tick))
                        && ordered
                        && match prop.kind {
                            ReplayDynamicPropKind::Breakable => {
                                state.angles == prop.spawn_angles && !state.interpolate
                            }
                            ReplayDynamicPropKind::RotatingDoor => {
                                valid_angles(state.angles)
                                    && state.intact
                                    && (!state.interpolate || continuous)
                            }
                        }
                })
        })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReplayArtifact {
    pub he_detonations: Vec<ReplayHeDetonation>,
    pub bullet_traces: Vec<ReplayBulletTrace>,
    pub hurt_events: Vec<ReplayHurtEvent>,
    pub death_events: Vec<ReplayDeathEvent>,
    pub grenade_throw_events: Vec<ReplayGrenadeThrowEvent>,
    #[serde(with = "crate::compact_replay_frames")]
    pub frames: Vec<ReplayFrame>,
    pub fidelity: ReplayFidelityMetadata,
}
