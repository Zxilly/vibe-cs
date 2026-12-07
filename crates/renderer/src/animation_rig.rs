//! Stateful CS2 Animgraph2 skeletal locomotion, stance/action layering, weapon rig animation,
//! clip-event emission (`WPN_DROP_MAG`, muzzle/shell cues), Dual Berettas dual-grip,
//! secondary holster/back/C4 mounts, and dropped ground weapon transforms.

use std::collections::{BTreeMap, HashMap};

use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use vibe_cs_source_assets::{
    NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeClipEvent, NativeDirection,
    NativeKitSkeleton, NativeMotion, NativePoseClass, NativePoseTrack, NativeSkinnedModel,
    NativeWeaponDelta, NativeWeaponEntry,
};

use crate::{
    camera::source_to_world,
    ragdoll::{CorpsePose, RagdollRig},
};

/// Right-handed rotation mapping Source 2 Z-up `(x, y, z)` to renderer Y-up `(x, z, -y)`.
pub const SOURCE_TO_WORLD_MAT: Mat4 = Mat4::from_cols(
    Vec4::new(1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.0, 1.0),
);

const MOVE_START_SPEED: f32 = 10.0;
const MOVE_FULL_SPEED: f32 = 50.0;
const MAX_STEP_TELEPORT: f32 = 512.0;
const CROUCH_THRESHOLD: f32 = 0.5;
const AIRBORNE_RISE_THRESHOLD: f32 = 140.0;

// Body yaw lag & turn-in-place constants matching CS2 Animgraph2.
const BODY_YAW_STANDING_DEADZONE_DEG: f32 = 2.0;
const BODY_YAW_STANDING_TURN_THRESHOLD_DEG: f32 = 32.0;
const BODY_YAW_STANDING_FOLLOW_DEG_PER_SEC: f32 = 220.0;
const BODY_YAW_MOVING_FOLLOW_DEG_PER_SEC: f32 = 480.0;
const BODY_YAW_MAX_LEAD_DEG: f32 = 55.0;

// Ladder & stance enter blending constants.
const LADDER_CYCLE_DISTANCE: f32 = 64.0;
const LADDER_FAST_SPEED: f32 = 100.0;
const LADDER_ENTER_START: f32 = -0.02;
const LADDER_ENTER_END: f32 = 0.10;
const STANCE_ENTER_START: f32 = -0.04;
const STANCE_ENTER_END: f32 = 0.12;
const JUMP_HOLD_PHASE: f32 = 0.82;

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
pub const fn third_person_action_window_sec(kind: &WeaponActionKind) -> f32 {
    match kind {
        WeaponActionKind::Fire => 0.45,
        WeaponActionKind::Reload => f32::INFINITY,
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
    if let Some(insert) = track.events.iter().find(|e| e.name == "WPN_RELOAD_ADD_AMMO") {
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

// Spine aim distribution constants.
const AIM_MAX_PITCH_DEG: f32 = 70.0;
const AIM_GRIP_PITCH_SCALE: f32 = 0.82;
const AIM_CHAIN_SPEC: [(&str, f32, f32); 6] = [
    ("spine_0", 0.30, 0.40),
    ("spine_1", 0.22, 0.25),
    ("spine_2", 0.18, 0.20),
    ("spine_3", 0.12, 0.15),
    ("neck_0", 0.10, 0.08),
    ("head_0", 0.08, 0.06),
];

/// Upper/full-body player action overlay state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerActionKind {
    TurnLeft,
    TurnRight,
    Jump,
    Land,
    Ladder,
    Plant,
    Defuse,
    Flashed,
    Death,
}

/// Active player action timing sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerActionSample {
    pub kind: PlayerActionKind,
    /// Seconds elapsed since this action started.
    pub age: f32,
    /// Ladder climb speed (positive up, negative down).
    pub ladder_speed: f32,
    /// Accumulated ladder climb cycle phase.
    pub ladder_phase: f32,
}

/// Weapon-specific upper-body / weapon-rig action overlay.
#[derive(Debug, Clone, PartialEq)]
pub enum WeaponActionKind {
    Fire,
    Reload,
    Deploy,
    GrenadeThrow {
        underhand: bool,
    },
    KnifeSlash {
        heavy: bool,
        hit: bool,
        backstab: bool,
    },
    /// Explicit named action branch from `NativeWeaponEntry::world_actions` (e.g. `"silencer_attach"`).
    Named(String),
}

/// Active weapon action sample.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponActionSample {
    pub kind: WeaponActionKind,
    /// Seconds elapsed since this weapon action triggered.
    pub age: f32,
    /// Remaining seconds before the action is interrupted (use `f32::INFINITY` if uninterrupted).
    pub remaining: f32,
    /// Hold the final frame instead of crossfading out at clip end.
    pub hold: bool,
}

/// Flinch region when taking damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlinchZone {
    Head,
    Chest,
    Stomach,
}

/// Active damage flinch sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlinchSample {
    pub zone: FlinchZone,
    pub age: f32,
}

/// Rich per-player input consumed by [`PlayerAnimManager::update_player`].
#[derive(Debug, Clone)]
pub struct PlayerAnimInput<'a> {
    pub player_id: &'a str,
    pub tick: f64,
    pub tick_rate: f64,
    pub round_id: Option<u32>,
    pub alive: bool,
    /// Source Z-up position.
    pub position: [f32; 3],
    /// Optional explicit Source velocity (derived from position delta when `None`).
    pub velocity: Option<[f32; 3]>,
    /// Aim yaw in Source degrees.
    pub yaw: f32,
    /// Aim pitch in Source degrees (+down).
    pub pitch: f32,
    /// Crouch fraction `[0, 1]`.
    pub duck: f32,
    pub on_ground: bool,
    pub on_ladder: bool,
    pub planting: bool,
    pub defusing: bool,
    pub flashed: bool,
    pub weapon_item: Option<u16>,
    pub weapon_name: Option<&'a str>,
    pub weapon_action: Option<WeaponActionSample>,
    pub flinch: Option<FlinchSample>,
    /// Optional baked ragdoll corpse when `!alive`.
    pub corpse: Option<&'a CorpsePose>,
    /// Seconds since death (used when `!alive`).
    pub death_age_sec: f32,
}

/// Clip event emitted as playback crosses `event.start` (e.g. `WPN_DROP_MAG`, shell/muzzle events).
#[derive(Debug, Clone, PartialEq)]
pub struct EmittedClipEvent {
    pub clip_name: String,
    pub event: NativeClipEvent,
    pub normalized_phase: f32,
}

/// Secondary holster/back/pelvis mount slots on a third-person CS2 operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecondaryMountSlot {
    Primary,
    Pistol,
    Knife,
    Bomb,
    GrenadeLeft,
    GrenadeCenter,
    GrenadeRight,
}

#[derive(Debug, Clone, Copy)]
struct MountSpec {
    bone: &'static str,
    model_bone: Option<&'static str>,
    position: [f32; 3],
    pitch: f32,
    yaw: f32,
}

impl SecondaryMountSlot {
    const fn spec(self) -> MountSpec {
        match self {
            Self::Primary => MountSpec {
                bone: "spine_1",
                model_bone: Some("jiggle_primary"),
                position: [-3.0, 1.0, 2.0],
                pitch: -0.98,
                yaw: 2.6,
            },
            Self::Pistol => MountSpec {
                bone: "leg_upper_r",
                model_bone: Some("jiggle_holster"),
                position: [1.0, -5.0, -2.0],
                pitch: 1.46,
                yaw: 0.1,
            },
            Self::Knife => MountSpec {
                bone: "pelvis",
                model_bone: None,
                position: [-3.0, 9.0, -1.0],
                pitch: 1.22,
                yaw: -0.5,
            },
            Self::Bomb => MountSpec {
                bone: "spine_0",
                model_bone: None,
                position: [-9.0, 0.0, 1.0],
                pitch: 0.0,
                yaw: std::f32::consts::PI,
            },
            Self::GrenadeLeft => MountSpec {
                bone: "pelvis",
                model_bone: None,
                position: [4.0, 8.0, -2.0],
                pitch: 1.35,
                yaw: 0.0,
            },
            Self::GrenadeCenter => MountSpec {
                bone: "pelvis",
                model_bone: None,
                position: [6.0, 1.0, -2.0],
                pitch: 1.35,
                yaw: 0.0,
            },
            Self::GrenadeRight => MountSpec {
                bone: "pelvis",
                model_bone: None,
                position: [3.0, -7.0, -3.0],
                pitch: 1.35,
                yaw: 0.0,
            },
        }
    }
}

/// Active secondary weapon animation track references emitted by [`PlayerAnimManager::update_player`].
#[derive(Debug, Clone, Default)]
pub struct ActiveWeaponTracks {
    pub first_clip: Option<String>,
    pub second_clip: Option<String>,
    pub first_phase: f32,
    pub second_phase: f32,
    pub first_weight: f32,
    pub second_weight: f32,
}

/// Complete evaluated skeleton & mount transforms for one player on one frame.
#[derive(Debug, Clone)]
pub struct EvaluatedPlayerPose {
    /// Model-space bone transforms in Source Z-up coordinates.
    pub world_bones: Vec<Mat4>,
    /// Parent-local bone transforms in Source Z-up coordinates.
    pub local_bones: Vec<NativeBoneTransform>,
    /// Renderer Y-up world matrix of the player's root (`foot * RotY(body_yaw) * SOURCE_TO_WORLD`).
    pub player_world: Mat4,
    /// Resolved body yaw in Source degrees.
    pub body_yaw_deg: f32,
    /// Active weapon animation tracks (slide/bolt/magazine secondary rigs).
    pub weapon_tracks: ActiveWeaponTracks,
    /// Clip events crossed since the previous frame (e.g. `WPN_DROP_MAG`).
    pub emitted_events: Vec<EmittedClipEvent>,
    /// Active locomotion/stance action if any.
    pub active_action: Option<PlayerActionKind>,
}

/// Dual Berettas left/right bone split for world-model dual-hand mounting.
#[derive(Debug, Clone)]
pub struct DualGripSplit {
    pub weapon_hand_l: usize,
    pub weapon_hand_r: usize,
    /// `-1` = left pistol bone, `1` = right pistol bone, `0` = shared/root.
    pub bone_sides: Vec<i8>,
}

impl DualGripSplit {
    /// Detects Dual Berettas world models that contain both `weapon_hand_l` and `weapon_hand_r`.
    #[must_use]
    pub fn detect(model: &NativeSkinnedModel) -> Option<Self> {
        let weapon_hand_l = model
            .bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case("weapon_hand_l"))?;
        let weapon_hand_r = model
            .bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case("weapon_hand_r"))?;
        let mut bone_sides = vec![0i8; model.bones.len()];
        for (i, bone) in model.bones.iter().enumerate() {
            let lower = bone.name.to_ascii_lowercase();
            bone_sides[i] = if lower.ends_with("_l") {
                -1
            } else if lower.ends_with("_r") {
                1
            } else {
                bone.parent.and_then(|p| bone_sides.get(p).copied()).unwrap_or(0)
            };
        }
        Some(Self {
            weapon_hand_l,
            weapon_hand_r,
            bone_sides,
        })
    }
}

#[derive(Debug, Clone)]
struct AimJoint {
    bone: usize,
    pitch: f32,
    yaw: f32,
}

#[derive(Debug, Clone)]
struct ClassClipSet {
    idle: usize,
    idle_crouch: usize,
    /// Eight direction indices (`NativeDirection::ALL`) into `kit.class_clips`.
    walk: Option<[usize; 8]>,
    run: Option<[usize; 8]>,
    crouch: Option<[usize; 8]>,
    walk_speed: Option<f32>,
    run_speed: Option<f32>,
    walk_stride: Option<f32>,
    run_stride: Option<f32>,
    crouch_stride: Option<f32>,
    actions: HashMap<NativeMotion, usize>,
}

/// Prepared immutable Animgraph2 rig built once from a [`NativeAnimationKit`].
#[derive(Debug, Clone)]
pub struct AnimRig {
    pub kit: NativeAnimationKit,
    pub bone_index: HashMap<String, usize>,
    pub upper_mask: Vec<bool>,
    pub armed_flinch_mask: Vec<bool>,
    pub detached_weapon_bones: Vec<usize>,
    pub weapon_hand_r: Option<usize>,
    pub weapon_hand_l: Option<usize>,
    pub wpn_bone: Option<usize>,
    pub ragdoll_rig: Option<RagdollRig>,
    aim_chain: Vec<AimJoint>,
    classes: HashMap<NativePoseClass, ClassClipSet>,
    deltas_by_name: HashMap<String, usize>,
    weapons_by_item: HashMap<u16, usize>,
    weapons_by_name: HashMap<String, usize>,
    takeoff_clip: Option<String>,
    land_clip: Option<String>,
    ladder_clips: [Option<String>; 6],
    flinch_clips: [Option<String>; 3],
}

impl AnimRig {
    /// Compiles fast lookup tables, upper-body masks, stride tables, and ragdoll constraints from `kit`.
    #[must_use]
    pub fn from_kit(kit: NativeAnimationKit) -> Option<Self> {
        let world = kit.world_skeleton()?.clone();
        let bone_count = world.names.len();
        let bone_index: HashMap<String, usize> = world
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_ascii_lowercase(), i))
            .collect();

        let mut in_spine = vec![false; bone_count];
        let mut upper_mask = vec![false; bone_count];
        let mut armed_flinch_mask = vec![false; bone_count];
        let mut detached_weapon_bones = Vec::new();

        for (i, name) in world.names.iter().enumerate() {
            let lower = name.to_ascii_lowercase();
            let p = world.parents[i];
            armed_flinch_mask[i] =
                lower == "neck_0" || lower == "head_0" || p.is_some_and(|pi| armed_flinch_mask[pi]);
            in_spine[i] = lower == "spine_0" || p.is_some_and(|pi| in_spine[pi]);
            upper_mask[i] = in_spine[i]
                || lower.starts_with("wpn")
                || lower.starts_with("weapon_")
                || p.is_some_and(|pi| upper_mask[pi]);
            if upper_mask[i] && !in_spine[i] {
                detached_weapon_bones.push(i);
            }
        }

        let weapon_hand_r = bone_index
            .get("weapon_hand_r")
            .or_else(|| bone_index.get("wpnhand_r"))
            .or_else(|| bone_index.get("wpn"))
            .copied();
        let weapon_hand_l = bone_index
            .get("weapon_hand_l")
            .or_else(|| bone_index.get("wpnhand_l"))
            .copied();
        let wpn_bone = bone_index.get("wpn").copied().or(weapon_hand_r);

        let aim_chain: Vec<AimJoint> = AIM_CHAIN_SPEC
            .iter()
            .filter_map(|&(name, pitch, yaw)| {
                bone_index.get(name).map(|&bone| AimJoint { bone, pitch, yaw })
            })
            .collect();

        let mut classes = HashMap::new();
        for class in NativePoseClass::ALL {
            let find_clip = |motion: NativeMotion, dir: Option<NativeDirection>| -> Option<usize> {
                kit.class_clips
                    .iter()
                    .position(|c| c.class == class && c.motion == motion && c.direction == dir)
            };
            let Some(idle) = find_clip(NativeMotion::Idle, None) else {
                continue;
            };
            let idle_crouch = find_clip(NativeMotion::IdleCrouch, None).unwrap_or(idle);

            let build_gait = |motion: NativeMotion| -> Option<[usize; 8]> {
                let fallback = find_clip(motion, Some(NativeDirection::N)).or_else(|| {
                    NativeDirection::ALL
                        .into_iter()
                        .find_map(|d| find_clip(motion, Some(d)))
                })?;
                Some(std::array::from_fn(|i| {
                    find_clip(motion, Some(NativeDirection::ALL[i])).unwrap_or(fallback)
                }))
            };

            let walk = build_gait(NativeMotion::Walk);
            let run = build_gait(NativeMotion::Run);
            let crouch = build_gait(NativeMotion::Crouch);

            let gait_speed = |gait: Option<[usize; 8]>| -> Option<f32> {
                let idx = gait?[0];
                kit.class_clips[idx].speed.filter(|s| *s > 1.0)
            };
            let gait_stride = |gait: Option<[usize; 8]>| -> Option<f32> {
                let idx = gait?[0];
                let clip = &kit.class_clips[idx];
                let spd = clip.speed.filter(|s| *s > 1.0)?;
                let dur = clip.duration;
                (dur > 1e-4).then_some(spd * dur)
            };

            let mut actions = HashMap::new();
            for motion in [
                NativeMotion::Jump,
                NativeMotion::JumpCrouch,
                NativeMotion::TurnLeft,
                NativeMotion::TurnRight,
                NativeMotion::Plant,
                NativeMotion::PlantCrouch,
                NativeMotion::Defuse,
                NativeMotion::DefuseCrouch,
                NativeMotion::Flashed,
                NativeMotion::FlashedCrouch,
                NativeMotion::Death,
            ] {
                if let Some(idx) = find_clip(motion, None) {
                    actions.insert(motion, idx);
                }
            }

            classes.insert(
                class,
                ClassClipSet {
                    idle,
                    idle_crouch,
                    walk,
                    run,
                    crouch,
                    walk_speed: gait_speed(walk),
                    run_speed: gait_speed(run),
                    walk_stride: gait_stride(walk),
                    run_stride: gait_stride(run),
                    crouch_stride: gait_stride(crouch),
                    actions,
                },
            );
        }

        let deltas_by_name: HashMap<String, usize> = kit
            .deltas
            .iter()
            .enumerate()
            .map(|(i, d)| (d.name.clone(), i))
            .collect();
        let weapons_by_item: HashMap<u16, usize> = kit
            .weapons
            .iter()
            .enumerate()
            .map(|(i, w)| (w.item, i))
            .collect();
        let weapons_by_name: HashMap<String, usize> = kit
            .weapons
            .iter()
            .enumerate()
            .map(|(i, w)| (w.name.to_ascii_lowercase(), i))
            .collect();

        let find_action = |prefix: &str| -> Option<String> {
            kit.action_clips
                .keys()
                .find(|k| k.eq_ignore_ascii_case(prefix) || k.starts_with(prefix))
                .cloned()
        };

        let takeoff_clip = find_action("jump_additive_start");
        let land_clip = find_action("jump_additive_land");
        let ladder_branches = [
            "ladder_facing_slow",
            "ladder_facing_fast",
            "ladder_facing_crouch",
            "ladder_back_slow",
            "ladder_back_fast",
            "ladder_back_crouch",
        ];
        let ladder_clips = std::array::from_fn(|i| find_action(ladder_branches[i]));
        let flinch_clips = [
            find_action("flinch_head"),
            find_action("flinch_chest"),
            find_action("flinch_stomach"),
        ];

        let ragdoll_rig = RagdollRig::from_kit_skeleton(&world);

        Some(Self {
            kit,
            bone_index,
            upper_mask,
            armed_flinch_mask,
            detached_weapon_bones,
            weapon_hand_r,
            weapon_hand_l,
            wpn_bone,
            ragdoll_rig,
            aim_chain,
            classes,
            deltas_by_name,
            weapons_by_item,
            weapons_by_name,
            takeoff_clip,
            land_clip,
            ladder_clips,
            flinch_clips,
        })
    }

    #[must_use]
    pub fn world_skeleton(&self) -> &NativeKitSkeleton {
        self.kit
            .world_skeleton()
            .expect("AnimRig always constructed with world skeleton")
    }

    #[must_use]
    pub fn resolve_weapon_entry(
        &self,
        item: Option<u16>,
        name: Option<&str>,
    ) -> Option<&NativeWeaponEntry> {
        if let Some(id) = item
            && let Some(&idx) = self.weapons_by_item.get(&id)
        {
            return self.kit.weapons.get(idx);
        }
        if let Some(raw) = name {
            let lower = raw.to_ascii_lowercase();
            if let Some(&idx) = self.weapons_by_name.get(&lower) {
                return self.kit.weapons.get(idx);
            }
            let prefixed = if lower.starts_with("weapon_") {
                lower
            } else {
                format!("weapon_{lower}")
            };
            if let Some(&idx) = self.weapons_by_name.get(&prefixed) {
                return self.kit.weapons.get(idx);
            }
        }
        None
    }

    /// Evaluates a secondary weapon rig (slide, bolt, magazine) from active [`ActiveWeaponTracks`],
    /// returning per-bone skinning matrices in the weapon's local space.
    #[must_use]
    pub fn evaluate_weapon_skin(
        &self,
        model: &NativeSkinnedModel,
        tracks: &ActiveWeaponTracks,
        weapon_world: Mat4,
    ) -> Vec<[[f32; 4]; 4]> {
        let bone_count = model.bones.len().max(1);
        let inverse_binds: Vec<Mat4> = model
            .inverse_binds
            .iter()
            .map(|r| rows3x4_to_mat4(*r))
            .collect();

        // Find matching weapon rig in kit skeletons if the model references one.
        let rig_pair = model
            .rig
            .as_deref()
            .and_then(|path| self.kit.skeleton_by_path(path));

        let Some((rig_id, rig_skel)) = rig_pair else {
            return vec![weapon_world.to_cols_array_2d(); bone_count];
        };

        let find_sec = |clip_name: &Option<String>| -> Option<&NativePoseTrack> {
            let name = clip_name.as_deref()?;
            let root = self.kit.action_clips.get(name)?;
            find_secondary_track(root, rig_id)
        };

        let sec1 = find_sec(&tracks.first_clip);
        let sec2 = find_sec(&tracks.second_clip);

        if sec1.is_none() && sec2.is_none() {
            return vec![weapon_world.to_cols_array_2d(); bone_count];
        }

        let rig_bones = rig_skel.names.len();
        let mut acc = PoseAccum::new(rig_bones);
        let mut total_w = 0.0f32;
        if let Some(t1) = sec1
            && tracks.first_weight > 0.0
        {
            acc.accumulate_frames(&t1.frames, tracks.first_phase, tracks.first_weight);
            total_w += tracks.first_weight;
        }
        if let Some(t2) = sec2
            && tracks.second_weight > 0.0
        {
            acc.accumulate_frames(&t2.frames, tracks.second_phase, tracks.second_weight);
            total_w += tracks.second_weight;
        }
        let sampled_rig = if total_w > 1e-4 {
            if total_w < 0.999 {
                acc.accumulate_slice(&rig_skel.bind, 1.0 - total_w);
            }
            acc.finalize()
        } else {
            rig_skel.bind.clone()
        };

        // Retarget VNMSKEL local deltas onto the VMDL bind pose so root offsets match once.
        let mut local = Vec::with_capacity(bone_count);
        for bone in &model.bones {
            let mut m = bone.bind;
            if let Some(rig_idx) = rig_skel.bone(&bone.name)
                && let (Some(&src_bind), Some(&src_pose)) =
                    (rig_skel.bind.get(rig_idx), sampled_rig.get(rig_idx))
            {
                for axis in 0..3 {
                    m.translation[axis] += src_pose.translation[axis] - src_bind.translation[axis];
                }
                let q_dst_bind = Quat::from_array(bone.bind.rotation).normalize();
                let q_src_bind = Quat::from_array(src_bind.rotation).normalize();
                let q_src_pose = Quat::from_array(src_pose.rotation).normalize();
                let corr = q_dst_bind * q_src_bind.conjugate();
                m.rotation = (corr * q_src_pose).normalize().to_array();
                let s_bind = src_bind.scale.max(1e-4);
                m.scale = bone.bind.scale * src_pose.scale / s_bind;
            }
            local.push(m);
        }

        let parents: Vec<Option<usize>> = model.bones.iter().map(|b| b.parent).collect();
        let model_world = compose_skeleton(&parents, &local);
        (0..bone_count)
            .map(|i| {
                let inv = inverse_binds.get(i).copied().unwrap_or(Mat4::IDENTITY);
                (weapon_world * model_world[i] * inv).to_cols_array_2d()
            })
            .collect()
    }

    /// Computes skinning matrices for Dual Berettas split across `weapon_hand_l` and `weapon_hand_r`.
    #[must_use]
    pub fn evaluate_dual_berettas_skin(
        &self,
        model: &NativeSkinnedModel,
        split: &DualGripSplit,
        pose: &EvaluatedPlayerPose,
    ) -> Option<Vec<[[f32; 4]; 4]>> {
        let hand_l_world = self
            .weapon_hand_l
            .and_then(|idx| pose.world_bones.get(idx).copied())?;
        let hand_r_world = self
            .weapon_hand_r
            .and_then(|idx| pose.world_bones.get(idx).copied())?;
        let attach_inv = rows3x4_to_mat4(model.attach_inv_bind);
        let left_mat = pose.player_world * hand_l_world * attach_inv;
        let right_mat = pose.player_world * hand_r_world * attach_inv;

        Some(
            split
                .bone_sides
                .iter()
                .map(|&side| {
                    if side < 0 {
                        left_mat.to_cols_array_2d()
                    } else {
                        right_mat.to_cols_array_2d()
                    }
                })
                .collect(),
        )
    }

    /// Computes the renderer Y-up world matrix for a holstered/back secondary weapon or C4.
    #[must_use]
    pub fn secondary_mount_world_matrix(
        &self,
        pose: &EvaluatedPlayerPose,
        slot: SecondaryMountSlot,
        agent_model_world: Option<&[Mat4]>,
        agent_bone_names: Option<&[String]>,
        weapon_attach_inv_bind: Mat4,
    ) -> Mat4 {
        let spec = slot.spec();
        let bone_mat = spec
            .model_bone
            .and_then(|mb| {
                let names = agent_bone_names?;
                let worlds = agent_model_world?;
                let idx = names.iter().position(|n| n.eq_ignore_ascii_case(mb))?;
                worlds.get(idx).copied()
            })
            .or_else(|| {
                let idx = self.bone_index.get(spec.bone).copied()?;
                pose.world_bones.get(idx).copied()
            })
            .unwrap_or(Mat4::IDENTITY);

        let local_offset = Mat4::from_translation(Vec3::from_array(spec.position))
            * Mat4::from_euler(EulerRot::ZYX, spec.yaw, spec.pitch, 0.0);
        pose.player_world * bone_mat * local_offset * weapon_attach_inv_bind
    }

    /// Builds GPU skinning matrices for a skinned third-person agent model from an evaluated pose.
    #[must_use]
    pub fn build_agent_skin_palette(
        &self,
        pose: &EvaluatedPlayerPose,
        model_bone_parents: &[Option<usize>],
        model_bone_bind: &[NativeBoneTransform],
        skel_map: &[Option<usize>],
        inverse_binds: &[Mat4],
    ) -> (Vec<Mat4>, Vec<[[f32; 4]; 4]>) {
        let bone_count = model_bone_bind.len();
        let mut model_world = vec![Mat4::IDENTITY; bone_count];
        for i in 0..bone_count {
            if let Some(skel_idx) = skel_map.get(i).copied().flatten()
                && let Some(&sw) = pose.world_bones.get(skel_idx)
            {
                model_world[i] = sw;
            } else {
                let local = motion_to_mat4(model_bone_bind[i]);
                model_world[i] = model_bone_parents
                    .get(i)
                    .copied()
                    .flatten()
                    .and_then(|p| model_world.get(p).copied())
                    .map_or(local, |pm| pm * local);
            }
        }
        let palette = model_world
            .iter()
            .zip(inverse_binds)
            .map(|(mw, inv)| (pose.player_world * *mw * *inv).to_cols_array_2d())
            .collect();
        (model_world, palette)
    }
}

/// Computes a renderer Y-up world matrix for a dropped weapon lying on the map floor.
#[must_use]
pub fn dropped_weapon_world_matrix(
    source_position: [f32; 3],
    source_angles_deg: [f32; 3],
    attach_inv_bind: Mat4,
) -> Mat4 {
    let world_pos = source_to_world(source_position);
    let pitch = source_angles_deg[0].to_radians();
    let yaw = source_angles_deg[1].to_radians();
    let roll = source_angles_deg[2].to_radians();
    let src_rot = Mat4::from_rotation_z(yaw)
        * Mat4::from_rotation_y(pitch)
        * Mat4::from_rotation_x(roll);
    Mat4::from_translation(world_pos) * SOURCE_TO_WORLD_MAT * src_rot * attach_inv_bind
}

/// Persistent per-player Animgraph2 state across ticks (scrub-safe).
#[derive(Debug, Clone)]
pub struct PlayerAnimState {
    pub last_tick: f64,
    pub last_position: [f32; 3],
    pub body_yaw_deg: f32,
    pub gait_cycles: f32,
    pub ladder_phase: f32,
    pub smoothed_duck: f32,
    pub was_on_ground: bool,
    pub active_action: Option<PlayerActionKind>,
    pub action_start_tick: f64,
    pub last_weapon_clip: Option<String>,
    pub last_weapon_phase: f32,
}

impl PlayerAnimState {
    fn reset_at(input: &PlayerAnimInput<'_>) -> Self {
        Self {
            last_tick: input.tick,
            last_position: input.position,
            body_yaw_deg: input.yaw,
            gait_cycles: 0.0,
            ladder_phase: 0.0,
            smoothed_duck: input.duck.clamp(0.0, 1.0),
            was_on_ground: input.on_ground,
            active_action: None,
            action_start_tick: input.tick,
            last_weapon_clip: None,
            last_weapon_phase: 0.0,
        }
    }
}

/// Manages per-player [`PlayerAnimState`] across frames with deterministic reset on backward seek
/// or round change.
#[derive(Debug, Default)]
pub struct PlayerAnimManager {
    round_id: Option<u32>,
    last_global_tick: Option<f64>,
    states: HashMap<String, PlayerAnimState>,
}

impl PlayerAnimManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.states.clear();
        self.last_global_tick = None;
        self.round_id = None;
    }

    /// Synchronizes global replay tick & round ID, resetting player animation state on round changes
    /// or backward seeks so scrubbing is always clean and deterministic.
    pub fn sync_timeline(&mut self, tick: f64, round_id: Option<u32>) {
        if round_id.is_some() && self.round_id.is_some() && round_id != self.round_id {
            self.states.clear();
        }
        self.round_id = round_id;

        if let Some(prev) = self.last_global_tick
            && tick < prev - 1e-4
        {
            self.states.clear();
        }
        self.last_global_tick = Some(tick);
    }

    #[must_use]
    pub fn state(&self, player_id: &str) -> Option<&PlayerAnimState> {
        self.states.get(player_id)
    }

    /// Advances state and evaluates the complete Animgraph2 pose for one player.
    pub fn update_player(
        &mut self,
        rig: &AnimRig,
        input: &PlayerAnimInput<'_>,
    ) -> EvaluatedPlayerPose {
        self.sync_timeline(input.tick, input.round_id);

        let safe_rate = input.tick_rate.max(1.0);
        let state = self
            .states
            .entry(input.player_id.to_owned())
            .or_insert_with(|| PlayerAnimState::reset_at(input));

        let dt = ((input.tick - state.last_tick) / safe_rate) as f32;
        let dx = input.position[0] - state.last_position[0];
        let dy = input.position[1] - state.last_position[1];
        let dz = input.position[2] - state.last_position[2];
        let step_dist = (dx * dx + dy * dy + dz * dz).sqrt();

        if dt < 0.0 || dt > 1.0 || step_dist > MAX_STEP_TELEPORT {
            *state = PlayerAnimState::reset_at(input);
        }

        let dt_clamped = ((input.tick - state.last_tick) / safe_rate).clamp(0.0, 0.25) as f32;
        let (vx, vy, vz) = if let Some(vel) = input.velocity {
            (vel[0], vel[1], vel[2])
        } else if dt_clamped > 1e-5 {
            (dx / dt_clamped, dy / dt_clamped, dz / dt_clamped)
        } else {
            (0.0, 0.0, 0.0)
        };

        let horiz_speed = vx.hypot(vy);
        let duck = smoothstep(0.0, 1.0, input.duck.clamp(0.0, 1.0));
        state.smoothed_duck = duck;

        let weapon_entry = rig.resolve_weapon_entry(input.weapon_item, input.weapon_name);
        let pose_class = weapon_entry.map_or(NativePoseClass::Knife, |w| w.pose_class);
        let class_set = rig
            .classes
            .get(&pose_class)
            .or_else(|| rig.classes.get(&NativePoseClass::Rifle))
            .or_else(|| rig.classes.values().next())
            .expect("AnimRig has at least one pose class");

        // Update stride phase using planted-foot calibrated stride lengths.
        if dt_clamped > 0.0 && horiz_speed > 1.0 {
            let stride = gait_stride(class_set, horiz_speed, duck).max(16.0);
            state.gait_cycles = (state.gait_cycles + horiz_speed * dt_clamped / stride).fract();
        }
        if input.on_ladder && dt_clamped > 0.0 {
            state.ladder_phase =
                (state.ladder_phase + vz * dt_clamped / LADDER_CYCLE_DISTANCE).rem_euclid(1.0);
        }

        // Update body_yaw lag and detect TurnLeft/TurnRight when standing.
        let moving = smoothstep(MOVE_START_SPEED, MOVE_FULL_SPEED, horiz_speed);
        let yaw_diff = angle_delta_deg(state.body_yaw_deg, input.yaw);
        let mut turn_action: Option<PlayerActionKind> = None;

        if moving > 0.1 {
            let max_step = BODY_YAW_MOVING_FOLLOW_DEG_PER_SEC * dt_clamped;
            let step = yaw_diff.clamp(-max_step, max_step);
            state.body_yaw_deg = wrap_deg(state.body_yaw_deg + step);
        } else {
            let abs_diff = yaw_diff.abs();
            if abs_diff > BODY_YAW_STANDING_TURN_THRESHOLD_DEG
                || matches!(
                    state.active_action,
                    Some(PlayerActionKind::TurnLeft | PlayerActionKind::TurnRight)
                ) && abs_diff > BODY_YAW_STANDING_DEADZONE_DEG
            {
                let max_step = BODY_YAW_STANDING_FOLLOW_DEG_PER_SEC * dt_clamped;
                let step = yaw_diff.clamp(-max_step, max_step);
                state.body_yaw_deg = wrap_deg(state.body_yaw_deg + step);
                turn_action = Some(if yaw_diff >= 0.0 {
                    PlayerActionKind::TurnLeft
                } else {
                    PlayerActionKind::TurnRight
                });
            }
        }
        // Clamp residual torso lead to CS2's 55-degree limit.
        let lead = angle_delta_deg(state.body_yaw_deg, input.yaw);
        if lead.abs() > BODY_YAW_MAX_LEAD_DEG {
            state.body_yaw_deg = wrap_deg(input.yaw - lead.signum() * BODY_YAW_MAX_LEAD_DEG);
        }

        // Determine active stance/locomotion action.
        let desired_action = if !input.alive {
            Some(PlayerActionKind::Death)
        } else if input.on_ladder {
            Some(PlayerActionKind::Ladder)
        } else if !input.on_ground || vz > AIRBORNE_RISE_THRESHOLD {
            Some(PlayerActionKind::Jump)
        } else if !state.was_on_ground && input.on_ground {
            Some(PlayerActionKind::Land)
        } else if input.planting {
            Some(PlayerActionKind::Plant)
        } else if input.defusing {
            Some(PlayerActionKind::Defuse)
        } else if input.flashed {
            Some(PlayerActionKind::Flashed)
        } else if state.active_action == Some(PlayerActionKind::Land)
            && ((input.tick - state.action_start_tick) / safe_rate) < 0.35
        {
            Some(PlayerActionKind::Land)
        } else {
            turn_action
        };

        if desired_action != state.active_action {
            state.active_action = desired_action;
            state.action_start_tick = input.tick;
        }
        let action_age = if input.alive {
            ((input.tick - state.action_start_tick) / safe_rate).max(0.0) as f32
        } else {
            input.death_age_sec.max(0.0)
        };
        let action_sample = state.active_action.map(|kind| PlayerActionSample {
            kind,
            age: action_age,
            ladder_speed: vz,
            ladder_phase: state.ladder_phase,
        });

        state.was_on_ground = input.on_ground;
        state.last_tick = input.tick;
        state.last_position = input.position;

        // If dead with a baked ragdoll corpse, evaluate the corpse pose directly.
        if !input.alive
            && let Some(corpse) = input.corpse
        {
            let world_bones =
                corpse.evaluate_skeleton(&rig.world_skeleton().parents, input.death_age_sec);
            let foot = source_to_world(corpse.origin);
            let player_world = Mat4::from_translation(foot)
                * Mat4::from_rotation_y(corpse.yaw_deg.to_radians())
                * SOURCE_TO_WORLD_MAT;
            return EvaluatedPlayerPose {
                world_bones,
                local_bones: corpse.launch_local.clone(),
                player_world,
                body_yaw_deg: corpse.yaw_deg,
                weapon_tracks: ActiveWeaponTracks::default(),
                emitted_events: Vec::new(),
                active_action: Some(PlayerActionKind::Death),
            };
        }

        // Solve full Animgraph2 locomotion + stance + additive delta + weapon action + aim.
        let mut weapon_tracks = ActiveWeaponTracks::default();
        let mut emitted_events = Vec::new();
        let (local_bones, world_bones) = evaluate_animgraph_pose(
            rig,
            class_set,
            pose_class,
            weapon_entry,
            vx,
            vy,
            duck,
            state.body_yaw_deg,
            input.yaw,
            input.pitch,
            state.gait_cycles,
            action_sample,
            input.weapon_action.as_ref(),
            input.flinch,
            &mut weapon_tracks,
        );

        // Emit clip events when weapon action phase advances across event timestamps,
        // including CS2 fallback magazine-drop (0.16 pistol / 0.24 rifle) and bolt-cycle (0.375)
        // phases when the reload/fire clip lacks explicit authored clip markers.
        if let Some(clip_name) = &weapon_tracks.first_clip
            && let Some(track) = rig.kit.action_clips.get(clip_name)
        {
            let prev_phase = if state.last_weapon_clip.as_deref() == Some(clip_name.as_str()) {
                state.last_weapon_phase
            } else {
                -1e-4
            };
            let cur_phase = weapon_tracks.first_phase;
            if cur_phase >= prev_phase {
                for ev in &track.events {
                    if ev.start > prev_phase && ev.start <= cur_phase {
                        emitted_events.push(EmittedClipEvent {
                            clip_name: clip_name.clone(),
                            event: ev.clone(),
                            normalized_phase: cur_phase,
                        });
                    }
                }

                let resolved_item = input.weapon_item.or_else(|| weapon_entry.map(|w| w.item));
                if let Some(w_act) = input.weapon_action.as_ref() {
                    if matches!(w_act.kind, WeaponActionKind::Reload)
                        && !is_staged_reload_or_revolver(resolved_item)
                        && !track.events.iter().any(|e| e.name == "WPN_DROP_MAG")
                    {
                        let fallback_phase =
                            reload_mag_drop_phase(track, pose_class == NativePoseClass::Pistol);
                        if fallback_phase > prev_phase && fallback_phase <= cur_phase {
                            emitted_events.push(EmittedClipEvent {
                                clip_name: clip_name.clone(),
                                event: NativeClipEvent {
                                    class: "FallbackReloadMagDrop".to_owned(),
                                    name: "WPN_DROP_MAG".to_owned(),
                                    start: fallback_phase,
                                    duration: MAGAZINE_LIFETIME_SEC,
                                    strings: BTreeMap::new(),
                                },
                                normalized_phase: cur_phase,
                            });
                        }
                    }

                    let is_bolt_action = matches!(w_act.kind, WeaponActionKind::Fire)
                        || matches!(&w_act.kind, WeaponActionKind::Named(b) if b.eq_ignore_ascii_case("bolt"));
                    if is_bolt_action
                        && is_bolt_action_weapon(resolved_item)
                        && !track.events.iter().any(is_shell_event)
                        && DEFAULT_BOLT_OFFSET_PHASE > prev_phase
                        && DEFAULT_BOLT_OFFSET_PHASE <= cur_phase
                    {
                        let mut strings = BTreeMap::new();
                        strings.insert("m_attachmentPoint0".to_owned(), "shell_eject".to_owned());
                        emitted_events.push(EmittedClipEvent {
                            clip_name: clip_name.clone(),
                            event: NativeClipEvent {
                                class: "FallbackBoltCycle".to_owned(),
                                name: "WPN_BOLT_CYCLE".to_owned(),
                                start: DEFAULT_BOLT_OFFSET_PHASE,
                                duration: 0.0,
                                strings,
                            },
                            normalized_phase: cur_phase,
                        });
                    }
                }
            }
            state.last_weapon_clip = Some(clip_name.clone());
            state.last_weapon_phase = cur_phase;
        } else {
            state.last_weapon_clip = None;
            state.last_weapon_phase = 0.0;
        }

        let foot = source_to_world(input.position);
        let player_world = Mat4::from_translation(foot)
            * Mat4::from_rotation_y(state.body_yaw_deg.to_radians())
            * SOURCE_TO_WORLD_MAT;

        EvaluatedPlayerPose {
            world_bones,
            local_bones,
            player_world,
            body_yaw_deg: state.body_yaw_deg,
            weapon_tracks,
            emitted_events,
            active_action: state.active_action,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_animgraph_pose(
    rig: &AnimRig,
    class_set: &ClassClipSet,
    pose_class: NativePoseClass,
    weapon_entry: Option<&NativeWeaponEntry>,
    vx: f32,
    vy: f32,
    duck: f32,
    body_yaw_deg: f32,
    aim_yaw_deg: f32,
    aim_pitch_deg: f32,
    gait_cycles: f32,
    action: Option<PlayerActionSample>,
    weapon_action: Option<&WeaponActionSample>,
    flinch: Option<FlinchSample>,
    weapon_tracks: &mut ActiveWeaponTracks,
) -> (Vec<NativeBoneTransform>, Vec<Mat4>) {
    let world_skel = rig.world_skeleton();
    let bone_count = world_skel.names.len();
    let mut acc = PoseAccum::new(bone_count);

    let speed = vx.hypot(vy);
    let moving = smoothstep(MOVE_START_SPEED, MOVE_FULL_SPEED, speed);
    let running = running_weight(class_set, speed);

    // 1. Full-body stance / ladder / death action base layer.
    let action_cover = layer_base_action(rig, &mut acc, pose_class, action, duck);
    let base_weight = (1.0 - action_cover).max(0.0);

    // 2. 8-direction Walk / Run / Crouch locomotion blend + Idle / IdleCrouch.
    let mut standing = (1.0 - duck) * (1.0 - moving);
    let mut crouching = duck * (1.0 - moving);

    if base_weight > 1e-4 {
        let relative_rad = vy.atan2(vx) - body_yaw_deg.to_radians();
        let eighths = (-relative_rad / std::f32::consts::FRAC_PI_4).rem_euclid(8.0);
        let first = (eighths.floor() as usize) % 8;
        let second = (first + 1) % 8;
        let toward = eighths - eighths.floor();
        let phase = gait_cycles.rem_euclid(1.0);

        for (gait_opt, weight, is_crouch) in [
            (class_set.walk, moving * (1.0 - duck) * (1.0 - running), false),
            (class_set.run, moving * (1.0 - duck) * running, false),
            (class_set.crouch, moving * duck, true),
        ] {
            if weight <= 1e-5 {
                continue;
            }
            if let Some(gait_indices) = gait_opt {
                let c0 = &rig.kit.class_clips[gait_indices[first]];
                let c1 = &rig.kit.class_clips[gait_indices[second]];
                acc.accumulate_frames(&c0.frames, phase, base_weight * weight * (1.0 - toward));
                acc.accumulate_frames(&c1.frames, phase, base_weight * weight * toward);
            } else if is_crouch {
                crouching += weight;
            } else {
                standing += weight;
            }
        }

        if standing > 1e-5 {
            let idle = &rig.kit.class_clips[class_set.idle];
            acc.accumulate_frames(&idle.frames, 0.0, base_weight * standing);
        }
        if crouching > 1e-5 {
            let idle_c = &rig.kit.class_clips[class_set.idle_crouch];
            acc.accumulate_frames(&idle_c.frames, 0.0, base_weight * crouching);
        }
    }

    let mut local = if acc.total_weight > 1e-5 {
        acc.finalize()
    } else {
        world_skel.bind.clone()
    };

    // 3. Per-weapon additive grip delta (stand & crouch).
    if action_cover == 0.0
        && let Some(delta_name) = weapon_entry.and_then(|w| w.delta.as_deref())
        && let Some(&delta_idx) = rig.deltas_by_name.get(delta_name)
        && let Some(delta) = rig.kit.deltas.get(delta_idx)
    {
        apply_weapon_delta(&mut local, delta, &rig.upper_mask, duck, moving);
    }

    // 4. Jump takeoff / land additive impulses.
    if let Some(act) = action {
        if act.kind == PlayerActionKind::Jump
            && let Some(name) = &rig.takeoff_clip
            && let Some(track) = rig.kit.action_clips.get(name)
        {
            apply_local_track(&mut local, track, act.age, None);
        } else if act.kind == PlayerActionKind::Land
            && let Some(name) = &rig.land_clip
            && let Some(track) = rig.kit.action_clips.get(name)
        {
            apply_local_track(&mut local, track, act.age, None);
        }
    }

    // 5. Upper-body masked weapon action (fire, reload, deploy, grenade throw, knife slash).
    let allow_weapon_action = matches!(
        action.map(|a| a.kind),
        None | Some(
            PlayerActionKind::Flashed
                | PlayerActionKind::Jump
                | PlayerActionKind::Land
                | PlayerActionKind::TurnLeft
                | PlayerActionKind::TurnRight
        )
    );
    if allow_weapon_action
        && let Some(w_entry) = weapon_entry
        && let Some(w_act) = weapon_action
    {
        apply_weapon_action(rig, &mut local, w_entry, w_act, duck, weapon_tracks);
    }

    // 6. Damage flinch overlay (head/neck when armed, upper body when unarmed).
    if action.map(|a| a.kind) != Some(PlayerActionKind::Death)
        && let Some(fl) = flinch
        && fl.age <= 1.0
    {
        let idx = match fl.zone {
            FlinchZone::Head => 0,
            FlinchZone::Chest => 1,
            FlinchZone::Stomach => 2,
        };
        if let Some(clip_name) = &rig.flinch_clips[idx]
            && let Some(track) = rig.kit.action_clips.get(clip_name)
        {
            let mask = if weapon_entry.is_some() {
                &rig.armed_flinch_mask
            } else {
                &rig.upper_mask
            };
            apply_local_track(&mut local, track, fl.age, Some(mask));
        }
    }

    // 7. Compose world transforms and apply multi-bone spine aim pitch & yaw.
    let mut world = compose_skeleton(&world_skel.parents, &local);
    if action.map(|a| a.kind) != Some(PlayerActionKind::Ladder)
        && action.map(|a| a.kind) != Some(PlayerActionKind::Death)
    {
        let aim_yaw_delta = angle_delta_deg(body_yaw_deg, aim_yaw_deg);
        apply_spine_aim(rig, &mut local, &mut world, aim_pitch_deg, aim_yaw_delta);
    }

    (local, world)
}

fn layer_base_action(
    rig: &AnimRig,
    acc: &mut PoseAccum,
    pose_class: NativePoseClass,
    action: Option<PlayerActionSample>,
    duck: f32,
) -> f32 {
    let Some(act) = action else {
        return 0.0;
    };
    if matches!(act.kind, PlayerActionKind::Land | PlayerActionKind::Flashed) {
        return 0.0;
    }

    if act.kind == PlayerActionKind::Ladder {
        let branch = if duck > CROUCH_THRESHOLD {
            2
        } else {
            usize::from(act.ladder_speed.abs() > LADDER_FAST_SPEED)
        };
        let back_offset = usize::from(act.ladder_speed < 0.0) * 3;
        let clip_name = rig.ladder_clips[branch + back_offset]
            .as_ref()
            .or(rig.ladder_clips[branch].as_ref())
            .or(rig.ladder_clips[0].as_ref());
        let Some(name) = clip_name else {
            return 0.0;
        };
        let Some(track) = rig.kit.action_clips.get(name) else {
            return 0.0;
        };
        let enter = smoothstep(LADDER_ENTER_START, LADDER_ENTER_END, act.age);
        acc.accumulate_frames(&track.frames, act.ladder_phase.rem_euclid(1.0), enter);
        return enter;
    }

    let (stand_motion, crouch_motion) = match act.kind {
        PlayerActionKind::Jump => (NativeMotion::Jump, Some(NativeMotion::JumpCrouch)),
        PlayerActionKind::TurnLeft => (NativeMotion::TurnLeft, None),
        PlayerActionKind::TurnRight => (NativeMotion::TurnRight, None),
        PlayerActionKind::Plant => (NativeMotion::Plant, Some(NativeMotion::PlantCrouch)),
        PlayerActionKind::Defuse => (NativeMotion::Defuse, Some(NativeMotion::DefuseCrouch)),
        PlayerActionKind::Death => (NativeMotion::Death, None),
        PlayerActionKind::Land | PlayerActionKind::Flashed | PlayerActionKind::Ladder => {
            return 0.0;
        }
    };

    let own = rig.classes.get(&pose_class);
    let shared = rig.classes.get(&NativePoseClass::Knife);
    let stand_clip = own
        .and_then(|c| c.actions.get(&stand_motion))
        .or_else(|| shared.and_then(|c| c.actions.get(&stand_motion)))
        .map(|&idx| &rig.kit.class_clips[idx]);
    let crouch_clip = crouch_motion.and_then(|cm| {
        own.and_then(|c| c.actions.get(&cm))
            .or_else(|| shared.and_then(|c| c.actions.get(&cm)))
            .map(|&idx| &rig.kit.class_clips[idx])
    });

    if stand_clip.is_none() && crouch_clip.is_none() {
        return 0.0;
    }

    let enter = if act.kind == PlayerActionKind::Death {
        1.0
    } else {
        smoothstep(STANCE_ENTER_START, STANCE_ENTER_END, act.age)
    };
    let share = if stand_clip.is_none() {
        1.0
    } else if crouch_clip.is_none() {
        0.0
    } else {
        duck
    };

    let sample_phase = |clip: &NativeClassClip| -> f32 {
        let p = if clip.duration > 1e-4 {
            act.age / clip.duration
        } else {
            0.0
        };
        match act.kind {
            PlayerActionKind::Defuse | PlayerActionKind::TurnLeft | PlayerActionKind::TurnRight => {
                p.rem_euclid(1.0)
            }
            PlayerActionKind::Jump => p.min(JUMP_HOLD_PHASE),
            _ => p.clamp(0.0, 1.0),
        }
    };

    if let Some(sc) = stand_clip {
        acc.accumulate_frames(&sc.frames, sample_phase(sc), (1.0 - share) * enter);
    }
    if let Some(cc) = crouch_clip {
        acc.accumulate_frames(&cc.frames, sample_phase(cc), share * enter);
    }
    enter
}

fn apply_weapon_delta(
    local: &mut [NativeBoneTransform],
    delta: &NativeWeaponDelta,
    upper_mask: &[bool],
    duck: f32,
    moving: f32,
) {
    let n = local
        .len()
        .min(delta.stand.len())
        .min(delta.crouch.len())
        .min(upper_mask.len());
    for i in 0..n {
        let weight = if upper_mask[i] { 1.0 } else { 1.0 - moving };
        if weight <= 1e-5 {
            continue;
        }
        let s = delta.stand[i];
        let c = delta.crouch[i];
        for axis in 0..3 {
            local[i].translation[axis] +=
                weight * (s.translation[axis] + (c.translation[axis] - s.translation[axis]) * duck);
        }
        local[i].scale += weight * (s.scale + (c.scale - s.scale) * duck);

        let qs = Quat::from_array(s.rotation);
        let mut qc = Quat::from_array(c.rotation);
        if qs.dot(qc) < 0.0 {
            qc = -qc;
        }
        let mut qd = Quat::from_xyzw(
            qs.x + (qc.x - qs.x) * duck,
            qs.y + (qc.y - qs.y) * duck,
            qs.z + (qc.z - qs.z) * duck,
            qs.w + (qc.w - qs.w) * duck,
        );
        if qd.w < 0.0 {
            qd = -qd;
        }
        let weighted = Quat::from_xyzw(
            qd.x * weight,
            qd.y * weight,
            qd.z * weight,
            qd.w * weight + (1.0 - weight),
        )
        .normalize();
        let cur = Quat::from_array(local[i].rotation).normalize();
        local[i].rotation = (cur * weighted).normalize().to_array();
    }
}

fn apply_weapon_action(
    rig: &AnimRig,
    local: &mut [NativeBoneTransform],
    weapon: &NativeWeaponEntry,
    action: &WeaponActionSample,
    duck: f32,
    out_tracks: &mut ActiveWeaponTracks,
) {
    match &action.kind {
        WeaponActionKind::Reload => {
            let Some(reload) = &weapon.reload else {
                return;
            };
            let stand = rig.kit.action_clips.get(&reload.stand);
            let crouch = rig.kit.action_clips.get(&reload.crouch);
            let (Some(s_clip), Some(c_clip)) = (stand, crouch) else {
                return;
            };
            let s_phase = clip_phase(s_clip.duration, action.age);
            let c_phase = clip_phase(c_clip.duration, action.age);
            let s_weight = (1.0 - duck) * clip_mix(s_clip, action.age, action.remaining, false);
            let c_weight = duck * clip_mix(c_clip, action.age, action.remaining, false);
            out_tracks.first_clip = Some(reload.stand.clone());
            out_tracks.second_clip = Some(reload.crouch.clone());
            out_tracks.first_phase = s_phase;
            out_tracks.second_phase = c_phase;
            out_tracks.first_weight = s_weight;
            out_tracks.second_weight = c_weight;

            let total = s_weight + c_weight;
            if total <= 1e-5 {
                return;
            }
            let mut acc = PoseAccum::new(local.len());
            acc.accumulate_frames(&s_clip.frames, s_phase, s_weight);
            acc.accumulate_frames(&c_clip.frames, c_phase, c_weight);
            let layer = acc.finalize();
            merge_pose(local, &layer, total, false, Some(&rig.upper_mask));
        }
        WeaponActionKind::Fire => {
            let clip_name = weapon
                .fire
                .as_ref()
                .or_else(|| weapon.world_actions.get("shoot"));
            let Some(name) = clip_name else {
                return;
            };
            let Some(clip) = rig.kit.action_clips.get(name) else {
                return;
            };
            if action.age > clip.duration {
                return;
            }
            let phase = clip_phase(clip.duration, action.age);
            out_tracks.first_clip = Some(name.clone());
            out_tracks.first_phase = phase;
            out_tracks.first_weight = 1.0;
            if clip.skeleton_id == 0 {
                let mut acc = PoseAccum::new(local.len());
                acc.accumulate_frames(&clip.frames, phase, 1.0);
                let layer = acc.finalize();
                merge_pose(local, &layer, 1.0, clip.additive, Some(&rig.upper_mask));
            }
        }
        WeaponActionKind::Deploy => {
            let branch = if duck > CROUCH_THRESHOLD && weapon.world_actions.contains_key("draw_crouch")
            {
                "draw_crouch"
            } else {
                "draw"
            };
            apply_named_world_weapon_action(rig, local, weapon, branch, action, out_tracks);
        }
        WeaponActionKind::GrenadeThrow { underhand } => {
            let branch = if duck > CROUCH_THRESHOLD {
                if *underhand {
                    "crouch_throw_near"
                } else {
                    "crouch_throw_far"
                }
            } else if *underhand {
                "throw_underhand"
            } else {
                "throw_overhand"
            };
            apply_named_world_weapon_action(rig, local, weapon, branch, action, out_tracks);
        }
        WeaponActionKind::KnifeSlash {
            heavy,
            hit,
            backstab,
        } => {
            let branch = if *backstab {
                if duck > CROUCH_THRESHOLD {
                    "backstab_crouching"
                } else {
                    "backstab"
                }
            } else if *heavy {
                if *hit { "heavy_hit" } else { "heavy_miss" }
            } else if *hit {
                "light_hit"
            } else {
                "light_miss"
            };
            apply_named_world_weapon_action(rig, local, weapon, branch, action, out_tracks);
        }
        WeaponActionKind::Named(branch) => {
            apply_named_world_weapon_action(rig, local, weapon, branch, action, out_tracks);
        }
    }
}

fn apply_named_world_weapon_action(
    rig: &AnimRig,
    local: &mut [NativeBoneTransform],
    weapon: &NativeWeaponEntry,
    branch: &str,
    action: &WeaponActionSample,
    out_tracks: &mut ActiveWeaponTracks,
) {
    let Some(clip_name) = weapon.world_actions.get(branch) else {
        return;
    };
    let Some(clip) = rig.kit.action_clips.get(clip_name) else {
        return;
    };
    if !action.hold && action.age > clip.duration {
        return;
    }
    let phase = clip_phase(clip.duration, action.age);
    let weight = clip_mix(clip, action.age, action.remaining, action.hold);
    if weight <= 1e-5 {
        return;
    }
    out_tracks.first_clip = Some(clip_name.clone());
    out_tracks.first_phase = phase;
    out_tracks.first_weight = weight;
    if clip.skeleton_id == 0 {
        let mut acc = PoseAccum::new(local.len());
        acc.accumulate_frames(&clip.frames, phase, weight);
        let layer = acc.finalize();
        merge_pose(local, &layer, weight, clip.additive, Some(&rig.upper_mask));
    }
}

fn apply_local_track(
    local: &mut [NativeBoneTransform],
    track: &NativePoseTrack,
    age: f32,
    mask: Option<&[bool]>,
) {
    if track.skeleton_id != 0 || age > track.duration || track.frames.is_empty() {
        return;
    }
    let weight = clip_mix(track, age, f32::INFINITY, false);
    if weight <= 1e-5 {
        return;
    }
    let phase = clip_phase(track.duration, age);
    let mut acc = PoseAccum::new(local.len());
    acc.accumulate_frames(&track.frames, phase, weight);
    let layer = acc.finalize();
    merge_pose(local, &layer, weight, track.additive, mask);
}

fn apply_spine_aim(
    rig: &AnimRig,
    local: &mut [NativeBoneTransform],
    world: &mut Vec<Mat4>,
    pitch_deg: f32,
    yaw_deg: f32,
) {
    let Some(first) = rig.aim_chain.first() else {
        return;
    };
    if pitch_deg.abs() < 1e-3 && yaw_deg.abs() < 1e-3 {
        return;
    }
    let world_skel = rig.world_skeleton();
    let down = pitch_deg.clamp(-AIM_MAX_PITCH_DEG, AIM_MAX_PITCH_DEG).to_radians();
    let turn = yaw_deg.to_radians();

    for joint in &rig.aim_chain {
        rotate_local_aim(
            &world_skel.parents,
            local,
            world,
            joint.bone,
            Quat::from_rotation_y(down * joint.pitch),
        );
        rotate_local_aim(
            &world_skel.parents,
            local,
            world,
            joint.bone,
            Quat::from_rotation_z(turn * joint.yaw),
        );
    }

    let spine_pivot = world[first.bone].w_axis.truncate();
    *world = compose_skeleton(&world_skel.parents, local);

    // Detached weapon bones branch from the pelvis in CS2; pivot them around spine_0.
    let grip_pitch = down * AIM_GRIP_PITCH_SCALE;
    let grip_rot = Mat4::from_translation(spine_pivot)
        * Mat4::from_rotation_z(turn)
        * Mat4::from_rotation_y(grip_pitch)
        * Mat4::from_translation(-spine_pivot);
    for &bone in &rig.detached_weapon_bones {
        if let Some(m) = world.get_mut(bone) {
            *m = grip_rot * *m;
        }
    }
}

fn rotate_local_aim(
    parents: &[Option<usize>],
    local: &mut [NativeBoneTransform],
    world: &[Mat4],
    bone: usize,
    model_rot: Quat,
) {
    let local_delta = if let Some(parent) = parents[bone] {
        let (_, pq, _) = world[parent].to_scale_rotation_translation();
        let pq_inv = pq.normalize().conjugate();
        (pq_inv * model_rot * pq.normalize()).normalize()
    } else {
        model_rot
    };
    let cur = Quat::from_array(local[bone].rotation).normalize();
    local[bone].rotation = (local_delta * cur).normalize().to_array();
}

fn merge_pose(
    base: &mut [NativeBoneTransform],
    layer: &[NativeBoneTransform],
    weight: f32,
    additive: bool,
    mask: Option<&[bool]>,
) {
    let w = weight.clamp(0.0, 1.0);
    let rest = if additive { 1.0 } else { 1.0 - w };
    let n = base.len().min(layer.len());
    for i in 0..n {
        if let Some(m) = mask
            && !m.get(i).copied().unwrap_or(false)
        {
            continue;
        }
        for axis in 0..3 {
            base[i].translation[axis] =
                base[i].translation[axis] * rest + layer[i].translation[axis] * w;
        }
        base[i].scale = base[i].scale * rest + layer[i].scale * w;

        let qb = Quat::from_array(base[i].rotation).normalize();
        let ql = Quat::from_array(layer[i].rotation).normalize();
        if additive {
            let mut qa = ql;
            if qa.w < 0.0 {
                qa = -qa;
            }
            let mixed = Quat::from_xyzw(
                qa.x * w,
                qa.y * w,
                qa.z * w,
                qa.w * w + (1.0 - w),
            )
            .normalize();
            base[i].rotation = (qb * mixed).normalize().to_array();
        } else {
            let mut qt = ql;
            if qb.dot(qt) < 0.0 {
                qt = -qt;
            }
            base[i].rotation = Quat::from_xyzw(
                qb.x * rest + qt.x * w,
                qb.y * rest + qt.y * w,
                qb.z * rest + qt.z * w,
                qb.w * rest + qt.w * w,
            )
            .normalize()
            .to_array();
        }
    }
}

struct PoseAccum {
    t: Vec<[f32; 3]>,
    q: Vec<[f32; 4]>,
    s: Vec<f32>,
    total_weight: f32,
}

impl PoseAccum {
    fn new(bones: usize) -> Self {
        Self {
            t: vec![[0.0; 3]; bones],
            q: vec![[0.0; 4]; bones],
            s: vec![0.0; bones],
            total_weight: 0.0,
        }
    }

    fn accumulate_frames(
        &mut self,
        frames: &[Vec<NativeBoneTransform>],
        phase: f32,
        weight: f32,
    ) {
        if frames.is_empty() || weight <= 1e-6 {
            return;
        }
        let max_f = frames.len() - 1;
        let f = phase.clamp(0.0, 1.0) * max_f as f32;
        let low = (f.floor() as usize).min(max_f);
        let high = (low + 1).min(max_f);
        let frac = if high == low { 0.0 } else { (f - low as f32).clamp(0.0, 1.0) };
        self.accumulate_slice(&frames[low], weight * (1.0 - frac));
        if high != low {
            self.accumulate_slice(&frames[high], weight * frac);
        }
    }

    fn accumulate_slice(&mut self, frame: &[NativeBoneTransform], weight: f32) {
        if weight <= 1e-6 {
            return;
        }
        self.total_weight += weight;
        let n = self.t.len().min(frame.len());
        for (i, &m) in frame.iter().enumerate().take(n) {
            self.t[i][0] += m.translation[0] * weight;
            self.t[i][1] += m.translation[1] * weight;
            self.t[i][2] += m.translation[2] * weight;
            let dot = self.q[i][0] * m.rotation[0]
                + self.q[i][1] * m.rotation[1]
                + self.q[i][2] * m.rotation[2]
                + self.q[i][3] * m.rotation[3];
            let signed = if dot < 0.0 { -weight } else { weight };
            self.q[i][0] += m.rotation[0] * signed;
            self.q[i][1] += m.rotation[1] * signed;
            self.q[i][2] += m.rotation[2] * signed;
            self.q[i][3] += m.rotation[3] * signed;
            self.s[i] += m.scale * weight;
        }
    }

    fn finalize(self) -> Vec<NativeBoneTransform> {
        let inv_w = if self.total_weight > 1e-5 {
            1.0 / self.total_weight
        } else {
            1.0
        };
        let n = self.t.len();
        (0..n)
            .map(|i| {
                let q = self.q[i];
                let q_len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
                let rot = if q_len > 1e-6 {
                    [q[0] / q_len, q[1] / q_len, q[2] / q_len, q[3] / q_len]
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                };
                NativeBoneTransform {
                    rotation: rot,
                    translation: [
                        self.t[i][0] * inv_w,
                        self.t[i][1] * inv_w,
                        self.t[i][2] * inv_w,
                    ],
                    scale: (self.s[i] * inv_w).max(1e-3),
                }
            })
            .collect()
    }
}

fn running_weight(clips: &ClassClipSet, speed: f32) -> f32 {
    let (Some(walk), Some(run)) = (clips.walk_speed, clips.run_speed) else {
        return 1.0;
    };
    if run <= walk + 1e-3 {
        return 1.0;
    }
    smoothstep(walk, run, speed)
}

fn gait_stride(clips: &ClassClipSet, speed: f32, duck: f32) -> f32 {
    let run_w = running_weight(clips, speed);
    let stand_stride = match (clips.walk_stride, clips.run_stride) {
        (Some(w), Some(r)) => w + (r - w) * run_w,
        (Some(w), None) => w,
        (None, Some(r)) => r,
        (None, None) => 110.0,
    };
    let crouch_stride = clips.crouch_stride.unwrap_or(stand_stride * 0.55);
    stand_stride + (crouch_stride - stand_stride) * duck
}

fn find_secondary_track(track: &NativePoseTrack, rig_id: usize) -> Option<&NativePoseTrack> {
    if track.skeleton_id == rig_id {
        return Some(track);
    }
    for child in &track.secondary {
        if let Some(found) = find_secondary_track(child, rig_id) {
            return Some(found);
        }
    }
    None
}

fn clip_phase(duration: f32, age: f32) -> f32 {
    if duration > 1e-5 {
        (age / duration).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn clip_mix(track: &NativePoseTrack, age: f32, remaining: f32, hold: bool) -> f32 {
    if track.fps <= 0.0 {
        return 1.0;
    }
    let enter = (age * track.fps).clamp(0.0, 1.0);
    if hold {
        enter
    } else {
        enter * ((track.duration - age).min(remaining) * track.fps).clamp(0.0, 1.0)
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn wrap_deg(angle: f32) -> f32 {
    (angle + 180.0).rem_euclid(360.0) - 180.0
}

fn angle_delta_deg(from: f32, to: f32) -> f32 {
    wrap_deg(to - from)
}

fn motion_to_mat4(m: NativeBoneTransform) -> Mat4 {
    let q = Quat::from_array(m.rotation).normalize();
    let s = if m.scale.is_finite() && m.scale > 0.001 {
        m.scale
    } else {
        1.0
    };
    Mat4::from_scale_rotation_translation(Vec3::splat(s), q, Vec3::from_array(m.translation))
}

fn compose_skeleton(parents: &[Option<usize>], local: &[NativeBoneTransform]) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; local.len()];
    for i in 0..local.len() {
        let m = motion_to_mat4(local[i]);
        out[i] = parents[i].map_or(m, |p| out[p] * m);
    }
    out
}

fn rows3x4_to_mat4(rows: [[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(rows[0][0], rows[1][0], rows[2][0], 0.0),
        Vec4::new(rows[0][1], rows[1][1], rows[2][1], 0.0),
        Vec4::new(rows[0][2], rows[1][2], rows[2][2], 0.0),
        Vec4::new(rows[0][3], rows[1][3], rows[2][3], 1.0),
    )
}

/// Computes the 8-way direction blend indices `(first, second, frac)` clockwise from `body_yaw_deg`.
#[must_use]
pub fn decompose_8way_direction(vx: f32, vy: f32, body_yaw_deg: f32) -> (NativeDirection, NativeDirection, f32) {
    let relative_rad = vy.atan2(vx) - body_yaw_deg.to_radians();
    let eighths = (-relative_rad / std::f32::consts::FRAC_PI_4).rem_euclid(8.0);
    let first = (eighths.floor() as usize) % 8;
    let second = (first + 1) % 8;
    let frac = eighths - eighths.floor();
    (NativeDirection::ALL[first], NativeDirection::ALL[second], frac)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use vibe_cs_source_assets::NativeWeaponReload;

    fn synthetic_kit() -> NativeAnimationKit {
        let names = vec![
            "pelvis".to_owned(),
            "spine_0".to_owned(),
            "spine_1".to_owned(),
            "spine_2".to_owned(),
            "neck_0".to_owned(),
            "head_0".to_owned(),
            "weapon_hand_r".to_owned(),
            "weapon_hand_l".to_owned(),
        ];
        let parents = vec![None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(0), Some(0)];
        let bind = vec![
            NativeBoneTransform { translation: [0.0, 0.0, 38.0], ..NativeBoneTransform::IDENTITY },
            NativeBoneTransform { translation: [0.0, 0.0, 6.0], ..NativeBoneTransform::IDENTITY },
            NativeBoneTransform { translation: [0.0, 0.0, 6.0], ..NativeBoneTransform::IDENTITY },
            NativeBoneTransform { translation: [0.0, 0.0, 6.0], ..NativeBoneTransform::IDENTITY },
            NativeBoneTransform { translation: [0.0, 0.0, 6.0], ..NativeBoneTransform::IDENTITY },
            NativeBoneTransform { translation: [0.0, 0.0, 6.0], ..NativeBoneTransform::IDENTITY },
            NativeBoneTransform { translation: [14.0, -6.0, 14.0], ..NativeBoneTransform::IDENTITY },
            NativeBoneTransform { translation: [14.0, 6.0, 14.0], ..NativeBoneTransform::IDENTITY },
        ];
        let skel = NativeKitSkeleton {
            path: "worldmodel.vnmskel".to_owned(),
            names,
            parents,
            bind: bind.clone(),
            secondary_mounts: BTreeMap::new(),
        };

        let make_frame = |z_pelvis: f32, hand_x: f32| -> Vec<NativeBoneTransform> {
            let mut f = bind.clone();
            f[0].translation[2] = z_pelvis;
            f[6].translation[0] = hand_x;
            f
        };

        let mut class_clips = vec![
            NativeClassClip {
                name: "idle_rifle".to_owned(),
                class: NativePoseClass::Rifle,
                motion: NativeMotion::Idle,
                direction: None,
                duration: 1.0,
                fps: 30.0,
                speed: None,
                frames: vec![make_frame(38.0, 14.0)],
                secondary: Vec::new(),
                events: Vec::new(),
            },
            NativeClassClip {
                name: "idle_crouch_rifle".to_owned(),
                class: NativePoseClass::Rifle,
                motion: NativeMotion::IdleCrouch,
                direction: None,
                duration: 1.0,
                fps: 30.0,
                speed: None,
                frames: vec![make_frame(24.0, 14.0)],
                secondary: Vec::new(),
                events: Vec::new(),
            },
        ];

        for (i, dir) in NativeDirection::ALL.into_iter().enumerate() {
            let shift = 14.0 + i as f32;
            class_clips.push(NativeClassClip {
                name: format!("walk_{}_rifle", dir.name()),
                class: NativePoseClass::Rifle,
                motion: NativeMotion::Walk,
                direction: Some(dir),
                duration: 0.8,
                fps: 30.0,
                speed: Some(115.0),
                frames: vec![make_frame(37.0, shift), make_frame(39.0, shift)],
                secondary: Vec::new(),
                events: Vec::new(),
            });
            class_clips.push(NativeClassClip {
                name: format!("run_{}_rifle", dir.name()),
                class: NativePoseClass::Rifle,
                motion: NativeMotion::Run,
                direction: Some(dir),
                duration: 0.6,
                fps: 30.0,
                speed: Some(220.0),
                frames: vec![make_frame(36.0, shift + 10.0), make_frame(40.0, shift + 10.0)],
                secondary: Vec::new(),
                events: Vec::new(),
            });
            class_clips.push(NativeClassClip {
                name: format!("crouch_{}_rifle", dir.name()),
                class: NativePoseClass::Rifle,
                motion: NativeMotion::Crouch,
                direction: Some(dir),
                duration: 0.9,
                fps: 30.0,
                speed: Some(75.0),
                frames: vec![make_frame(23.0, shift), make_frame(25.0, shift)],
                secondary: Vec::new(),
                events: Vec::new(),
            });
        }

        let mut action_clips = BTreeMap::new();
        action_clips.insert(
            "reload_ak47".to_owned(),
            NativePoseTrack {
                skeleton_id: 0,
                duration: 2.0,
                fps: 30.0,
                additive: false,
                frames: vec![make_frame(38.0, 8.0), make_frame(38.0, 20.0)],
                secondary: Vec::new(),
                events: vec![NativeClipEvent {
                    class: "CEvent".to_owned(),
                    name: "WPN_DROP_MAG".to_owned(),
                    start: 0.25,
                    duration: 0.0,
                    strings: BTreeMap::new(),
                }],
            },
        );
        action_clips.insert(
            "reload_crouch_ak47".to_owned(),
            NativePoseTrack {
                skeleton_id: 0,
                duration: 2.0,
                fps: 30.0,
                additive: false,
                frames: vec![make_frame(24.0, 8.0), make_frame(24.0, 20.0)],
                secondary: Vec::new(),
                events: Vec::new(),
            },
        );

        let weapons = vec![NativeWeaponEntry {
            item: 7,
            name: "weapon_ak47".to_owned(),
            pose_class: NativePoseClass::Rifle,
            delta: None,
            fire: None,
            reload: Some(NativeWeaponReload {
                stand: "reload_ak47".to_owned(),
                crouch: "reload_crouch_ak47".to_owned(),
            }),
            world_actions: BTreeMap::new(),
            viewmodel_actions: BTreeMap::new(),
            model: "weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned(),
        }];

        NativeAnimationKit {
            skeletons: vec![skel],
            class_clips,
            deltas: Vec::new(),
            action_clips,
            weapons,
        }
    }

    #[test]
    fn animgraph2_8way_direction_stride_body_yaw_and_clip_events() {
        // 1. 8-way direction decomposition: facing +X (yaw=0), moving +X is N, moving -Y (right) is E.
        let (d_fwd, _, f_fwd) = decompose_8way_direction(200.0, 0.0, 0.0);
        assert_eq!(d_fwd, NativeDirection::N);
        assert!(f_fwd.abs() < 1e-4);
        let (d_right, _, f_right) = decompose_8way_direction(0.0, -200.0, 0.0);
        assert_eq!(d_right, NativeDirection::E);
        assert!(f_right.abs() < 1e-4);
        let (d_diag, _, _) = decompose_8way_direction(100.0, -100.0, 0.0);
        assert_eq!(d_diag, NativeDirection::Ne);

        // 2. Stateful Animgraph2 updates stride phase, blends crouch/run, and emits WPN_DROP_MAG.
        let rig = AnimRig::from_kit(synthetic_kit()).expect("build rig");
        let mut mgr = PlayerAnimManager::new();

        let p0 = mgr.update_player(
            &rig,
            &PlayerAnimInput {
                player_id: "t1",
                tick: 64.0,
                tick_rate: 64.0,
                round_id: Some(1),
                alive: true,
                position: [0.0, 0.0, 0.0],
                velocity: Some([220.0, 0.0, 0.0]),
                yaw: 0.0,
                pitch: -15.0,
                duck: 0.0,
                on_ground: true,
                on_ladder: false,
                planting: false,
                defusing: false,
                flashed: false,
                weapon_item: Some(7),
                weapon_name: Some("weapon_ak47"),
                weapon_action: Some(WeaponActionSample {
                    kind: WeaponActionKind::Reload,
                    age: 0.3, // phase = 0.15 < 0.25
                    remaining: 1.7,
                    hold: false,
                }),
                flinch: None,
                corpse: None,
                death_age_sec: 0.0,
            },
        );
        assert_eq!(p0.emitted_events.len(), 0);

        let p1 = mgr.update_player(
            &rig,
            &PlayerAnimInput {
                player_id: "t1",
                tick: 80.0,
                tick_rate: 64.0,
                round_id: Some(1),
                alive: true,
                position: [55.0, 0.0, 0.0],
                velocity: Some([220.0, 0.0, 0.0]),
                yaw: 0.0,
                pitch: -15.0,
                duck: 0.0,
                on_ground: true,
                on_ladder: false,
                planting: false,
                defusing: false,
                flashed: false,
                weapon_item: Some(7),
                weapon_name: Some("weapon_ak47"),
                weapon_action: Some(WeaponActionSample {
                    kind: WeaponActionKind::Reload,
                    age: 0.6, // phase = 0.30 crosses 0.25 -> WPN_DROP_MAG!
                    remaining: 1.4,
                    hold: false,
                }),
                flinch: None,
                corpse: None,
                death_age_sec: 0.0,
            },
        );
        assert_eq!(p1.emitted_events.len(), 1);
        assert_eq!(p1.emitted_events[0].event.name, "WPN_DROP_MAG");
        assert!(mgr.state("t1").unwrap().gait_cycles > 0.0);

        // 3. Backward seek resets animation state cleanly.
        mgr.sync_timeline(32.0, Some(1));
        assert!(mgr.state("t1").is_none());
    }

    #[test]
    fn animgraph2_reload_and_bolt_fallback_phases_match_cs2_baseline() {
        let mut kit = synthetic_kit();
        let template_frames = kit.action_clips.get("reload_ak47").unwrap().frames.clone();

        // Reload clips with NO authored WPN_DROP_MAG events.
        kit.action_clips.insert(
            "reload_glock_no_ev".to_owned(),
            NativePoseTrack {
                skeleton_id: 0,
                duration: 2.0,
                fps: 30.0,
                additive: false,
                frames: template_frames.clone(),
                secondary: Vec::new(),
                events: Vec::new(),
            },
        );
        kit.action_clips.insert(
            "reload_m4_no_ev".to_owned(),
            NativePoseTrack {
                skeleton_id: 0,
                duration: 2.0,
                fps: 30.0,
                additive: false,
                frames: template_frames.clone(),
                secondary: Vec::new(),
                events: Vec::new(),
            },
        );
        kit.action_clips.insert(
            "fire_awp_no_ev".to_owned(),
            NativePoseTrack {
                skeleton_id: 0,
                duration: 1.6,
                fps: 30.0,
                additive: false,
                frames: template_frames,
                secondary: Vec::new(),
                events: Vec::new(),
            },
        );
        kit.weapons.push(NativeWeaponEntry {
            item: 4,
            name: "weapon_glock".to_owned(),
            pose_class: NativePoseClass::Pistol,
            delta: None,
            fire: None,
            reload: Some(NativeWeaponReload {
                stand: "reload_glock_no_ev".to_owned(),
                crouch: "reload_glock_no_ev".to_owned(),
            }),
            world_actions: BTreeMap::new(),
            viewmodel_actions: BTreeMap::new(),
            model: "weapons/models/glock18/weapon_pist_glock18.vmdl".to_owned(),
        });
        kit.weapons.push(NativeWeaponEntry {
            item: 16,
            name: "weapon_m4a1".to_owned(),
            pose_class: NativePoseClass::Rifle,
            delta: None,
            fire: None,
            reload: Some(NativeWeaponReload {
                stand: "reload_m4_no_ev".to_owned(),
                crouch: "reload_m4_no_ev".to_owned(),
            }),
            world_actions: BTreeMap::new(),
            viewmodel_actions: BTreeMap::new(),
            model: "weapons/models/m4a4/weapon_rif_m4a4.vmdl".to_owned(),
        });
        kit.weapons.push(NativeWeaponEntry {
            item: 9,
            name: "weapon_awp".to_owned(),
            pose_class: NativePoseClass::Rifle,
            delta: None,
            fire: Some("fire_awp_no_ev".to_owned()),
            reload: None,
            world_actions: BTreeMap::new(),
            viewmodel_actions: BTreeMap::new(),
            model: "weapons/models/awp/weapon_snip_awp.vmdl".to_owned(),
        });

        let rig = AnimRig::from_kit(kit).expect("build rig");
        assert!((bolt_offset_seconds(rig.kit.action_clips.get("fire_awp_no_ev").unwrap()) - 1.6 * 0.375).abs() < 1e-5);

        let mut mgr = PlayerAnimManager::new();
        let base_input = |player_id: &'static str, tick: f64, item: u16, kind: WeaponActionKind, age: f32| PlayerAnimInput {
            player_id,
            tick,
            tick_rate: 64.0,
            round_id: Some(1),
            alive: true,
            position: [0.0, 0.0, 0.0],
            velocity: Some([0.0, 0.0, 0.0]),
            yaw: 0.0,
            pitch: 0.0,
            duck: 0.0,
            on_ground: true,
            on_ladder: false,
            planting: false,
            defusing: false,
            flashed: false,
            weapon_item: Some(item),
            weapon_name: None,
            weapon_action: Some(WeaponActionSample {
                kind,
                age,
                remaining: 2.0,
                hold: false,
            }),
            flinch: None,
            corpse: None,
            death_age_sec: 0.0,
        };

        // Pistol fallback drop phase = 0.16 (0.32s on 2.0s clip), magazine lifetime = 10.0s.
        let g0 = mgr.update_player(&rig, &base_input("p_glock", 10.0, 4, WeaponActionKind::Reload, 0.2));
        assert_eq!(g0.emitted_events.len(), 0);
        let g1 = mgr.update_player(&rig, &base_input("p_glock", 18.0, 4, WeaponActionKind::Reload, 0.36));
        assert_eq!(g1.emitted_events.len(), 1);
        assert_eq!(g1.emitted_events[0].event.name, "WPN_DROP_MAG");
        assert!((g1.emitted_events[0].event.start - FALLBACK_PISTOL_DROP_PHASE).abs() < 1e-5);
        assert!((g1.emitted_events[0].event.duration - MAGAZINE_LIFETIME_SEC).abs() < 1e-5);

        // Rifle fallback drop phase = 0.24 (0.48s on 2.0s clip).
        let m0 = mgr.update_player(&rig, &base_input("p_m4", 18.0, 16, WeaponActionKind::Reload, 0.40));
        assert_eq!(m0.emitted_events.len(), 0);
        let m1 = mgr.update_player(&rig, &base_input("p_m4", 24.0, 16, WeaponActionKind::Reload, 0.52));
        assert_eq!(m1.emitted_events.len(), 1);
        assert_eq!(m1.emitted_events[0].event.name, "WPN_DROP_MAG");
        assert!((m1.emitted_events[0].event.start - FALLBACK_RIFLE_DROP_PHASE).abs() < 1e-5);

        // Bolt-action sniper fallback bolt cycle phase = 0.375 (0.60s on 1.6s clip).
        let a0 = mgr.update_player(&rig, &base_input("p_awp", 24.0, 9, WeaponActionKind::Fire, 0.48));
        assert_eq!(a0.emitted_events.len(), 0);
        let a1 = mgr.update_player(&rig, &base_input("p_awp", 32.0, 9, WeaponActionKind::Fire, 0.64));
        assert_eq!(a1.emitted_events.len(), 1);
        assert_eq!(a1.emitted_events[0].event.name, "WPN_BOLT_CYCLE");
        assert!((a1.emitted_events[0].event.start - DEFAULT_BOLT_OFFSET_PHASE).abs() < 1e-5);
    }
}
