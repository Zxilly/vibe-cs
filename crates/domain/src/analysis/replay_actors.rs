use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One sample in a recorded world-model pose. Both numeric fields use
/// unsigned normalized 16-bit units. The clip is an asset name, never a path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayPoseSample {
    pub clip: String,
    pub phase: u16,
    pub weight: u16,
}

pub const REPLAY_MAX_POSE_SAMPLES: usize = 16;

impl ReplayPoseSample {
    #[must_use]
    pub fn valid(&self) -> bool {
        self.weight != 0
            && (1..=96).contains(&self.clip.len())
            && self
                .clip
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
    }
}

/// `AimCS` parameters. Yaw relative to the body and pitch are UNORM16 over
/// [-90, 90] degrees. Weapon drop is UNORM8 over [-10, 10] Source units.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayAim {
    pub yaw: u16,
    pub pitch: u16,
    pub weapon_drop: u8,
    /// UNORM8 control from `AimCS`, independent of the locomotion crouch blend.
    pub crouch: u8,
}

/// Server animation inputs at one observed pawn tick. Locomotion and weapon
/// action clocks are independent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayPose {
    pub samples: Vec<ReplayPoseSample>,
    pub velocity: Option<[f32; 3]>,
    /// Absolute skeleton yaw in degrees, independent of the `AimCS` task.
    pub body_yaw: Option<f32>,
    pub aim: Option<ReplayAim>,
    /// Model-space weapon actions, including both sides of a weapon switch.
    /// Their combined weight is the amount applied over the base locomotion.
    pub upper_body: Vec<ReplayPoseSample>,
    pub fire: Option<ReplayPoseSample>,
    /// Full-body takeoff and landing impulses, blended independently of locomotion.
    pub jump: Vec<ReplayPoseSample>,
    /// Full-body damage reactions, including transitions between successive hits.
    pub flinch: Vec<ReplayPoseSample>,
}

impl ReplayPose {
    #[must_use]
    pub fn valid(&self) -> bool {
        (1..=REPLAY_MAX_POSE_SAMPLES).contains(&self.samples.len())
            && self.samples.iter().all(ReplayPoseSample::valid)
            && self.body_yaw.is_none_or(|yaw| yaw.abs() <= 180.0)
            && Self::valid_layer(&self.upper_body, "")
            && Self::valid_layer(&self.jump, "jump_additive_")
            && Self::valid_layer(&self.flinch, "flinch_")
            && self.velocity.is_none_or(|v| {
                v.into_iter()
                    .all(|axis| (-2048.0..=2047.9375).contains(&axis))
            })
            && self
                .fire
                .as_ref()
                .is_none_or(|shot| shot.valid() && shot.clip.starts_with("shoot_"))
    }

    fn valid_layer(samples: &[ReplayPoseSample], prefix: &str) -> bool {
        samples.len() <= REPLAY_MAX_POSE_SAMPLES
            && samples
                .iter()
                .all(|s| s.valid() && s.clip.starts_with(prefix))
            && u16::try_from(samples.iter().map(|s| u32::from(s.weight)).sum::<u32>()).is_ok()
    }
}

/// Additional packet samples between two world snapshots. Offsets are relative
/// to the snapshot, never to the start of the round or to the UI playhead.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayView {
    pub eyes: Vec<ReplayEyeSample>,
    pub kicks: Vec<ReplayKickSample>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayEyeSample {
    pub offset: u8,
    pub position: [f32; 3],
    pub eye_z: f32,
    pub pitch: f32,
    pub yaw: f32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayKickSample {
    /// Time in 1/256 of a demo tick. Two keys at the same time encode a step.
    pub time: u16,
    /// Unscaled aim pitch/yaw followed by view pitch/yaw/roll, in degrees.
    pub angles: [f32; 5],
}

pub const REPLAY_VIEW_TICKS: u8 = 16;
pub const REPLAY_MAX_KICK_SAMPLES: usize = 128;

impl ReplayView {
    #[must_use]
    pub fn valid(&self) -> bool {
        !(self.eyes.is_empty() && self.kicks.is_empty())
            && self.eyes.len() < usize::from(REPLAY_VIEW_TICKS)
            && self.eyes.windows(2).all(|w| w[0].offset < w[1].offset)
            && self.eyes.iter().all(|s| {
                (1..REPLAY_VIEW_TICKS).contains(&s.offset)
                    && s.position.iter().all(|v| v.abs() <= 16_384.0)
                    && (1.0..=128.0).contains(&s.eye_z)
                    && s.pitch.abs() <= 180.0
                    && s.yaw.abs() <= 180.0
            })
            && self.kicks.len() <= REPLAY_MAX_KICK_SAMPLES
            && self.kicks.windows(2).all(|w| w[0].time <= w[1].time)
            && self.kicks.iter().all(|s| {
                s.time <= u16::from(REPLAY_VIEW_TICKS) * 256
                    && s.angles.iter().all(|v| v.is_finite() && v.abs() <= 256.0)
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayPlayer {
    pub id: String,
    pub name: String,
    pub team: String,
    pub position: [f64; 3],
    pub yaw: f64,
    pub pitch: f64,
    pub health: u32,
    pub armor: u32,
    pub alive: bool,
    pub weapon: String,
    /// Evidence-backed player input sampled from the pawn button mask.
    pub input: Option<ReplayInputState>,
    /// Game side at this sample (`team_num` 2/3); `team` stays the stable A/B identity.
    pub side: Option<ReplaySide>,
    /// Agent item definition index (`m_nPawnCharacterDefIndex`); null when the
    /// controller reports none (0 or 65535).
    pub character: Option<u16>,
    /// Crouch amount `0..=1` (`m_flDuckAmount`).
    pub duck: f32,
    /// Item definition index of the active weapon.
    pub weapon_item: Option<u16>,
    /// Paint of the active weapon; null when it carries no paint kit.
    pub weapon_paint: Option<ReplayPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub motion: Option<ReplayMotion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pose: Option<ReplayPose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub view: Option<Box<ReplayView>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub inventory: Option<Arc<ReplayInventory>>,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent recorded flags can coexist in the same sample"
)]
pub struct ReplayMotion {
    pub airborne: Option<bool>,
    pub planting: bool,
    pub defusing: bool,
    pub flash_remaining: f32,
    /// The active weapon's observed reload state, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reloading: Option<bool>,
    pub scoped: bool,
    pub zoom_level: u8,
    pub fov_override: Option<u8>,
    pub on_ladder: bool,
    pub silencer_on: Option<bool>,
    pub needs_bolt_action: bool,
    pub pin_pulled: bool,
    pub throw_strength: Option<f32>,
    pub active_weapon_ammo: Option<u16>,
    /// Full Source 2 network handle, including the entity slot's serial.
    pub active_weapon_entity: Option<u32>,
    /// Latest deployment in the past 255 ticks, including a knife redraw after switching hands.
    pub weapon_switch_tick: Option<u64>,
    /// The deployment's recorded second draw take in the pawn's animation graph.
    pub weapon_draw_alt: bool,
    /// Active inspection's start tick and first UNORM16 intro step from the weapon graph.
    pub weapon_inspect: Option<(u64, u16)>,
    /// Distance travelled in normalized stride cycles modulo one, in 1/65536 turns.
    pub stride_phase: Option<u16>,
    /// The controller's current pawn handle, including its incarnation serial.
    pub pawn_entity: Option<u32>,
    pub aim_punch_pitch: f32,
    pub aim_punch_yaw: f32,
    pub view_punch: Option<[f32; 3]>,
    pub flash_max_alpha: f32,
    pub flash_onset_tick: Option<u64>,
    pub eye_offset_z: Option<f32>,
    pub left_handed: Option<bool>,
    pub viewmodel_fov: Option<f32>,
    pub viewmodel_offset: Option<[f32; 3]>,
}

impl ReplayMotion {
    #[must_use]
    pub fn valid_at_tick(&self, tick: u64) -> bool {
        self.zoom_level <= 2
            && self.fov_override.is_none_or(|fov| (1..=180).contains(&fov))
            && self.throw_strength.is_none_or(|v| (0.0..=1.0).contains(&v))
            && self
                .active_weapon_entity
                .is_none_or(valid_replay_weapon_entity)
            && self.weapon_switch_tick.is_none_or(|at| {
                self.active_weapon_entity.is_some()
                    && tick
                        .checked_sub(at)
                        .is_some_and(|age| u8::try_from(age).is_ok())
            })
            && (!self.weapon_draw_alt || self.weapon_switch_tick.is_some())
            && self.weapon_inspect.is_none_or(|(at, step)| {
                step > 0
                    && self.active_weapon_entity.is_some()
                    && self
                        .weapon_switch_tick
                        .is_none_or(|switched| at >= switched)
                    && tick
                        .checked_sub(at)
                        .is_some_and(|age| u16::try_from(age).is_ok())
            })
            && self.pawn_entity.is_none_or(valid_replay_weapon_entity)
            && [self.aim_punch_pitch, self.aim_punch_yaw]
                .into_iter()
                .chain(self.view_punch.into_iter().flatten())
                .all(|angle| (-256.0..=255.992_19).contains(&angle))
            && (0.0..=60.0).contains(&self.flash_remaining)
            && (0.0..=255.0).contains(&self.flash_max_alpha)
            && self.flash_onset_tick.is_none_or(|onset| {
                onset <= tick && onset < u64::from(u32::MAX) && self.flash_remaining > 0.0
            })
            && self.eye_offset_z.is_none_or(|z| (0.0..=128.0).contains(&z))
            && self
                .viewmodel_offset
                .into_iter()
                .flatten()
                .all(|v| (f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&(v * 256.0)))
            && self
                .viewmodel_fov
                .is_none_or(|fov| (1.0..=180.0).contains(&fov))
    }
}

#[must_use]
pub fn valid_replay_weapon_entity(handle: u32) -> bool {
    (1..0x00ff_ffff).contains(&handle) && (handle & 0x3fff) != 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayInventory {
    pub weapons: Vec<ReplayInventoryItem>,
    pub glove: Option<ReplayInventoryItem>,
    /// A Source 2 mask has 64 bits and is sent to JavaScript as hexadecimal.
    pub mesh_group_mask: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayInventoryItem {
    pub item: u16,
    pub active: bool,
    /// Definition index paired with its original 32-bit attribute payload.
    pub attributes: Vec<[u32; 2]>,
    pub name: Option<String>,
}

impl ReplayInventoryItem {
    /// The three econ paint attributes use numeric floats inside their raw payload.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn paint(&self) -> Option<ReplayPaint> {
        let read = |id| {
            self.attributes
                .iter()
                .find(|pair| pair[0] == id)
                .map(|pair| f32::from_bits(pair[1]))
        };
        let kit = read(6)?;
        let seed = read(7).unwrap_or_default();
        let wear = read(8)?;
        if !(1.0..=65_535.0).contains(&kit)
            || kit.fract() != 0.0
            || !(0.0..=u16::MAX.into()).contains(&seed)
            || !(0.0..=1.0).contains(&wear)
        {
            return None;
        }
        Some(ReplayPaint {
            kit: kit as u32,
            seed: seed as u32,
            wear,
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, TS)]
#[ts(export)]
pub enum ReplaySide {
    #[serde(rename = "CT")]
    Ct,
    #[serde(rename = "T")]
    T,
}

impl ReplaySide {
    /// Source `team_num`: 2 is T, 3 is CT, anything else has no side.
    #[must_use]
    pub const fn from_team_num(team_num: i64) -> Option<Self> {
        match team_num {
            2 => Some(Self::T),
            3 => Some(Self::Ct),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ct => "CT",
            Self::T => "T",
        }
    }
}

/// Econ paint of a weapon: kit id, integer pattern seed (floor of the float
/// attribute) and wear `0..=1`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayPaint {
    pub kit: u32,
    pub seed: u32,
    pub wear: f32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // Each bit is an independent player input.
#[ts(export)]
pub struct ReplayInputState {
    pub forward: bool,
    pub left: bool,
    pub backward: bool,
    pub right: bool,
    pub jump: bool,
    pub crouch: bool,
    pub walk: bool,
    pub reload: bool,
    pub fire: bool,
    pub secondary_fire: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayProjectile {
    /// Stable identity within this replay, including the entity incarnation.
    pub id: String,
    pub owner_id: Option<String>,
    pub kind: String,
    pub phase: ReplayProjectilePhase,
    pub start_tick: u64,
    pub end_tick: u64,
    pub position: [f64; 3],
    /// Flying entity's networked `m_angRotation` in Source degrees, pitch/yaw/roll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub angles: Option<[f32; 3]>,
    pub active: bool,
    /// Evidence-backed effect radius when the event supplies one, otherwise a
    /// conservative game-semantic fallback for persistent utility.
    pub radius: Option<f64>,
    /// Whether this effect participates in the tactical utility visibility
    /// mask. This never implies reconstructed volumetric geometry.
    pub masks_vision: bool,
    /// World positions of the burning flames of an `inferno` effect at this
    /// frame's tick; empty for every other projectile.
    pub flames: Vec<[f64; 3]>,
    /// Shared native simulation keyframes for this smoke lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub smoke_field: Option<Arc<[crate::ReplaySmokeKeyframe]>>,
    /// Native RGB from the active smoke entity's `m_vSmokeColor`, in byte space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub smoke_color: Option<[u8; 3]>,
}

impl ReplayProjectile {
    #[must_use]
    pub fn valid_angles(&self) -> bool {
        self.angles.is_none_or(|angles| {
            self.phase == ReplayProjectilePhase::Flying
                && angles.into_iter().all(|axis| axis.abs() <= 180.0)
        })
    }
}

/// `CInferno` networks at most 64 flames.
pub const REPLAY_MAX_FLAMES: usize = 64;
pub const REPLAY_MAX_WEAPON_FIRES_PER_FRAME: usize = 512;
pub const REPLAY_MAX_WEAPON_FIRES: usize = 100_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplayProjectilePhase {
    Flying,
    Effect,
}

pub const REPLAY_MAX_FRAMES: usize = 100_000;
pub const REPLAY_MAX_PLAYER_RECORDS: usize = 1_000_000;
pub const REPLAY_MAX_EFFECT_RECORDS: usize = 1_000_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplayBomb {
    pub position: [f64; 3],
    pub state: String,
    pub carrier_id: Option<String>,
}
