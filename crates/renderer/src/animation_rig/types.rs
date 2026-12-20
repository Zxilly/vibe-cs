//! Animgraph2 input/output data types, action enums, secondary mount specs, and dual-grip split.

use glam::Mat4;
use vibe_cs_source_assets::{
    NativeAnimationKit, NativeBoneTransform, NativeCasingEvent, NativeClipEvent, NativeSkinnedModel,
};

use crate::ragdoll::{CorpsePose, RagdollHitZone};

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
    pub death_hit_zone: RagdollHitZone,
}

/// Weapon-specific upper-body / weapon-rig action overlay.
#[derive(Debug, Clone, PartialEq)]
pub enum WeaponActionKind {
    Fire,
    DualFire {
        left: bool,
    },
    Reload,
    ReloadEmpty,
    Deploy,
    GrenadePullpin,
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

/// Incoming hit direction relative to the victim's facing yaw (`08e0becc:playerPose.ts`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FlinchDirection {
    #[default]
    Front,
    Rear,
    Left,
    Right,
}

impl FlinchDirection {
    /// Classifies attacker azimuth relative to `victim_yaw_deg` into Front/Rear/Left/Right.
    #[must_use]
    pub fn from_relative_angle_deg(rel_deg: f32) -> Self {
        let a = (rel_deg + 180.0).rem_euclid(360.0) - 180.0;
        if a.abs() <= 45.0 {
            Self::Front
        } else if a.abs() >= 135.0 {
            Self::Rear
        } else if a > 0.0 {
            Self::Left
        } else {
            Self::Right
        }
    }
}

/// Active damage flinch sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlinchSample {
    pub zone: FlinchZone,
    pub direction: FlinchDirection,
    pub age: f32,
}

/// Rich per-player input consumed by [`PlayerAnimManager::update_player`].
#[derive(Debug, Clone)]
pub struct PlayerAnimInput<'a> {
    pub recorded_pose: Option<&'a crate::scene::RenderPose>,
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
    pub death_hit_zone: RagdollHitZone,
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
    Defuser,
    GrenadeLeft,
    GrenadeCenter,
    GrenadeRight,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct MountSpec {
    pub(super) bone: &'static str,
    pub(super) position: [f32; 3],
    pub(super) pitch: f32,
    pub(super) yaw: f32,
}

impl SecondaryMountSlot {
    /// MDAT attachments include both the driving bone and the authored local
    /// rotation. A same-named skeleton bone by itself is not a mount.
    pub(crate) fn attachment(self, item: Option<u32>) -> &'static str {
        match self {
            Self::Primary if matches!(item, Some(17 | 19 | 23 | 24 | 26 | 33 | 34)) => {
                "primary_smg"
            }
            Self::Primary => "primary",
            Self::Pistol => "pistol",
            Self::Knife => "knife",
            Self::Bomb => "c4",
            Self::Defuser => "defusekit",
            Self::GrenadeLeft => "grenade0",
            Self::GrenadeCenter => "grenade1",
            Self::GrenadeRight => "grenade2",
        }
    }

    pub(super) const fn spec(self) -> MountSpec {
        match self {
            Self::Primary => MountSpec {
                bone: "spine_1",
                position: [-3.0, 1.0, 2.0],
                pitch: -0.98,
                yaw: 2.6,
            },
            Self::Pistol => MountSpec {
                bone: "leg_upper_r",
                position: [1.0, -5.0, -2.0],
                pitch: 1.46,
                yaw: 0.1,
            },
            Self::Knife => MountSpec {
                bone: "pelvis",
                position: [-3.0, 9.0, -1.0],
                pitch: 1.22,
                yaw: -0.5,
            },
            Self::Bomb => MountSpec {
                bone: "spine_0",
                position: [-9.0, 0.0, 1.0],
                pitch: 0.0,
                yaw: std::f32::consts::PI,
            },
            Self::Defuser => MountSpec {
                bone: "pelvis",
                position: [-6.0, -6.0, -1.0],
                pitch: 1.35,
                yaw: std::f32::consts::FRAC_PI_2,
            },
            Self::GrenadeLeft => MountSpec {
                bone: "pelvis",
                position: [4.0, 8.0, -2.0],
                pitch: 1.35,
                yaw: 0.0,
            },
            Self::GrenadeCenter => MountSpec {
                bone: "pelvis",
                position: [6.0, 1.0, -2.0],
                pitch: 1.35,
                yaw: 0.0,
            },
            Self::GrenadeRight => MountSpec {
                bone: "pelvis",
                position: [3.0, -7.0, -3.0],
                pitch: 1.35,
                yaw: 0.0,
            },
        }
    }
}

/// Both pose packets can carry a blend of outgoing and incoming weapon actions.
/// Keep their phases separate when evaluating the secondary weapon skeleton.
#[derive(Debug, Clone, Default)]
pub struct ActiveWeaponTracks {
    pub(super) samples: Vec<WeaponTrack>,
}

#[derive(Debug, Clone)]
pub(super) struct WeaponTrack {
    pub clip: String,
    pub phase: f32,
    pub weight: f32,
}

impl ActiveWeaponTracks {
    pub(super) fn push(&mut self, clip: &str, phase: f32, weight: f32) {
        if weight > 0.0 {
            self.samples.push(WeaponTrack {
                clip: clip.to_owned(),
                phase,
                weight,
            });
        }
    }

    /// Fire clip events once on the leading action, interpolating only when
    /// both packets are advancing through the same take.
    pub(super) fn event_phase(&self) -> Option<(&str, f32)> {
        let first = self.samples.first()?;
        let mut phase = first.phase;
        let mut weight = first.weight;
        for next in &self.samples[1..] {
            if next.clip == first.clip && next.phase >= first.phase {
                weight += next.weight;
                phase += (next.phase - phase) * (next.weight / weight);
            }
        }
        Some((&first.clip, phase))
    }

    /// The additive shot is layered after the recorded upper body, which
    /// can still contain the outgoing draw or reload.
    pub(crate) fn casing_event(&self, kit: &NativeAnimationKit) -> Option<NativeCasingEvent> {
        self.samples
            .iter()
            .rev()
            .find_map(|sample| NativeCasingEvent::from_track(kit.action_clip(&sample.clip)?))
    }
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
                bone.parent
                    .and_then(|p| bone_sides.get(p).copied())
                    .unwrap_or(0)
            };
        }
        Some(Self {
            weapon_hand_l,
            weapon_hand_r,
            bone_sides,
        })
    }
}
