use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::deserialize_required_nullable;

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
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub input: Option<ReplayInputState>,
    /// Game side at this sample (`team_num` 2/3); `team` stays the stable A/B identity.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub side: Option<ReplaySide>,
    /// Agent item definition index (`m_nPawnCharacterDefIndex`); null when the
    /// controller reports none (0 or 65535).
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub character: Option<u16>,
    /// Crouch amount `0..=1` (`m_flDuckAmount`).
    pub duck: f32,
    /// Item definition index of the active weapon.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub weapon_item: Option<u16>,
    /// Paint of the active weapon; null when it carries no paint kit.
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub weapon_paint: Option<ReplayPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub motion: Option<ReplayMotion>,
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
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub owner_id: Option<String>,
    pub kind: String,
    pub phase: ReplayProjectilePhase,
    pub start_tick: u64,
    pub end_tick: u64,
    pub position: [f64; 3],
    pub active: bool,
    /// Evidence-backed effect radius when the event supplies one, otherwise a
    /// conservative game-semantic fallback for persistent utility.
    #[serde(deserialize_with = "deserialize_required_nullable")]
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
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub carrier_id: Option<String>,
}
