//! Stateful CS2 Animgraph2 skeletal locomotion, stance/action layering, weapon rig animation,
//! clip-event emission (WPN_DROP_MAG, muzzle/shell cues), Dual Berettas dual-grip,
//! secondary holster/back/C4 mounts, and dropped ground weapon transforms.

#[cfg(test)]
mod grounding_tests;
mod ik;
#[cfg(test)]
mod ik_tests;
mod layers;
mod manager;
mod math;
mod pistol;
mod pose_eval;
mod rig;
mod skinning;
#[cfg(test)]
mod tests;
mod types;

use glam::{Mat4, Vec4};
use vibe_cs_source_assets::{NativeClipEvent, NativePoseTrack};

pub use self::ik::{
    FOOT_IK_PROBE_RANGE, LimbChain, apply_two_bone_ik, plant_feet_on_ground, solve_two_bone,
};
pub use self::manager::{PlayerAnimManager, PlayerAnimState};
pub(crate) use self::math::compose_skeleton;
pub use self::math::decompose_8way_direction;
pub(crate) use self::pose_eval::airborne_root_offset;
pub use self::rig::AnimRig;
pub use self::skinning::dropped_weapon_world_matrix;
pub(crate) use self::skinning::map_agent_bones;
pub use self::types::{
    ActiveWeaponTracks, DualGripSplit, EmittedClipEvent, EvaluatedPlayerPose, FlinchDirection,
    FlinchSample, FlinchZone, PlayerActionKind, PlayerActionSample, PlayerAnimInput,
    SecondaryMountSlot, WeaponActionKind, WeaponActionSample,
};
/// Right-handed rotation mapping Source 2 Z-up `(x, y, z)` to renderer Y-up `(x, z, -y)`.
pub const SOURCE_TO_WORLD_MAT: Mat4 = Mat4::from_cols(
    Vec4::new(1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.0, 1.0),
);

pub(super) const MOVE_START_SPEED: f32 = 10.0;
pub(super) const MOVE_FULL_SPEED: f32 = 50.0;
pub(super) const MAX_STEP_TELEPORT: f32 = 512.0;
pub(super) const CROUCH_THRESHOLD: f32 = 0.5;

// Body yaw lag & turn-in-place constants matching CS2 Animgraph2.
pub(super) const BODY_YAW_STANDING_DEADZONE_DEG: f32 = 2.0;
pub(super) const BODY_YAW_STANDING_TURN_THRESHOLD_DEG: f32 = 32.0;
pub(super) const BODY_YAW_STANDING_FOLLOW_DEG_PER_SEC: f32 = 220.0;
pub(super) const BODY_YAW_MOVING_FOLLOW_DEG_PER_SEC: f32 = 480.0;
pub(super) const BODY_YAW_MAX_LEAD_DEG: f32 = 55.0;

// Ladder & stance enter blending constants.
pub(super) const LADDER_CYCLE_DISTANCE: f32 = 64.0;
pub(super) const LADDER_FAST_SPEED: f32 = 100.0;
pub(super) const LADDER_ENTER_START: f32 = -0.02;
pub(super) const LADDER_ENTER_END: f32 = 0.10;
pub(super) const STANCE_ENTER_START: f32 = -0.04;
pub(super) const STANCE_ENTER_END: f32 = 0.12;
pub(super) const JUMP_HOLD_PHASE: f32 = 0.82;

// Reload magazine-drop and bolt-cycle fallback phases matching `968dc392:playerPose.ts::POSE_CONFIG.reload`.
pub const FALLBACK_PISTOL_DROP_PHASE: f32 = 0.16;
pub const FALLBACK_RIFLE_DROP_PHASE: f32 = 0.24;
pub const DEFAULT_BOLT_OFFSET_PHASE: f32 = 0.375;
pub const MAGAZINE_LIFETIME_SEC: f32 = 10.0;

/// Returns `true` when `item` uses shell-by-shell staged reload or is a revolver (no dropped mag).
#[must_use]
pub const fn is_staged_reload_or_revolver(item: Option<u16>) -> bool {
    matches!(item, Some(25 | 29 | 35 | 64))
}

/// Returns `true` when `item` is a bolt-action sniper rifle (AWP = 9, SSG 08 = 40).
#[must_use]
pub const fn is_bolt_action_weapon(item: Option<u16>) -> bool {
    matches!(item, Some(9 | 40))
}

/// Returns `true` for melee items: default/golden knives (41, 42, 59), Danger Zone melee
/// (74..=80) and every cosmetic knife definition (500..=599).
#[must_use]
pub const fn is_knife_weapon(item: Option<u16>) -> bool {
    matches!(item, Some(41 | 42 | 59 | 74..=80 | 500..=599))
}

/// Returns `true` for throwable grenades (flashbang..incendiary 43..=48, tactical awareness 68,
/// Danger Zone throwables 81..=84).
#[must_use]
pub const fn is_grenade_weapon(item: Option<u16>) -> bool {
    matches!(item, Some(43..=48 | 68 | 81..=84))
}

/// Third-person upper-body action triggered by a `weapon_fire` event for `item`: knives swing,
/// grenades throw, everything else plays the gun fire layer.
#[must_use]
pub const fn third_person_fire_action(item: Option<u16>) -> WeaponActionKind {
    if is_knife_weapon(item) {
        WeaponActionKind::KnifeSlash {
            heavy: false,
            hit: false,
            backstab: false,
        }
    } else if is_grenade_weapon(item) {
        WeaponActionKind::GrenadeThrow { underhand: false }
    } else {
        WeaponActionKind::Fire
    }
}

/// How long a timed third-person action stays eligible after its trigger tick. One-shot branch
/// clips (deploy, throw, slash) are additionally cut by their own clip duration.
#[must_use]
pub const fn third_person_action_window_sec(kind: &WeaponActionKind, item: Option<u16>) -> f32 {
    match kind {
        WeaponActionKind::Fire if is_bolt_action_weapon(item) => 1.5,
        WeaponActionKind::Fire | WeaponActionKind::DualFire { .. } => 0.45,
        WeaponActionKind::Reload
        | WeaponActionKind::ReloadEmpty
        | WeaponActionKind::GrenadePullpin => f32::INFINITY,
        WeaponActionKind::Deploy
        | WeaponActionKind::GrenadeThrow { .. }
        | WeaponActionKind::KnifeSlash { .. }
        | WeaponActionKind::Named(_) => 1.5,
    }
}

/// Returns `true` if a clip event represents a shell-ejection / bolt-cycle marker.
#[must_use]
pub fn is_shell_event(event: &NativeClipEvent) -> bool {
    event
        .strings
        .get("m_config")
        .is_some_and(|v| matches!(v.as_str(), "shell_eject" | "shell_eject2"))
        || event
            .strings
            .get("m_attachmentPoint0")
            .is_some_and(|v| v == "shell_eject")
        || event.name.to_ascii_lowercase().contains("shell")
}

/// Computes the normalized reload magazine-drop phase for `track`, falling back to
/// `WPN_RELOAD_ADD_AMMO * 0.5` or CS2's exact pistol (`0.16`) / rifle (`0.24`) phase when
/// no explicit `WPN_DROP_MAG` event is authored on the clip.
#[must_use]
pub fn reload_mag_drop_phase(track: &NativePoseTrack, is_pistol: bool) -> f32 {
    if let Some(ev) = track.events.iter().find(|e| e.name == "WPN_DROP_MAG") {
        return ev.start;
    }
    if let Some(insert) = track
        .events
        .iter()
        .find(|e| e.name == "WPN_RELOAD_ADD_AMMO")
    {
        return insert.start * 0.5;
    }
    if is_pistol {
        FALLBACK_PISTOL_DROP_PHASE
    } else {
        FALLBACK_RIFLE_DROP_PHASE
    }
}

/// Computes the bolt-cycle offset in seconds for a fire/bolt clip, falling back to
/// `DEFAULT_BOLT_OFFSET_PHASE` (`0.375`) when no shell event is authored on `track`.
#[must_use]
pub fn bolt_offset_seconds(track: &NativePoseTrack) -> f32 {
    let phase = track
        .events
        .iter()
        .find(|e| is_shell_event(e))
        .map_or(DEFAULT_BOLT_OFFSET_PHASE, |e| e.start);
    track.duration * phase
}

// Spine aim distribution constants matching CS2 (`08e0becc:playerPose.ts` `AIM_CHAIN_SPEC`).
// `spine_0..3` yaw sums to 1.00 so torso & arms track `detached_weapon_bones` (1.00 * turn)
// without weapon/hand separation; `neck_0` + `head_0` add subtle head lead.
pub(super) const AIM_MAX_PITCH_DEG: f32 = 70.0;
pub(super) const AIM_GRIP_PITCH_SCALE: f32 = 0.82;
pub(super) const AIM_CHAIN_SPEC: [(&str, f32, f32); 6] = [
    ("spine_0", 0.30, 0.40),
    ("spine_1", 0.22, 0.25),
    ("spine_2", 0.18, 0.20),
    ("spine_3", 0.12, 0.15),
    ("neck_0", 0.10, 0.08),
    ("head_0", 0.08, 0.06),
];
