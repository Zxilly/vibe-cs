//! Immutable Animgraph2 rig compilation from NativeAnimationKit.

use std::collections::HashMap;

use vibe_cs_source_assets::{NativeAnimationKit, NativeDirection, NativeMotion, NativePoseClass};

use crate::ragdoll::RagdollRig;

use glam::{Mat4, Quat, Vec3};

use super::AIM_CHAIN_SPEC;
use super::ActiveWeaponTracks;
use super::ik::LimbChain;
use super::pistol::PistolBones;
use super::pose_eval::evaluate_animgraph_pose;
#[derive(Debug, Clone)]
pub(super) struct AimJoint {
    pub(super) bone: usize,
    pub(super) pitch: f32,
    pub(super) yaw: f32,
}

#[derive(Debug, Clone)]
pub(super) struct ClassClipSet {
    pub(super) idle: usize,
    pub(super) idle_crouch: usize,
    /// Eight direction indices (`NativeDirection::ALL`) into `kit.class_clips`.
    pub(super) walk: Option<[usize; 8]>,
    pub(super) run: Option<[usize; 8]>,
    pub(super) crouch: Option<[usize; 8]>,
    pub(super) walk_speed: Option<f32>,
    pub(super) run_speed: Option<f32>,
    pub(super) walk_stride: Option<f32>,
    pub(super) run_stride: Option<f32>,
    pub(super) crouch_stride: Option<f32>,
    pub(super) actions: HashMap<NativeMotion, usize>,
    pub(super) takeoff_clip: Option<String>,
    pub(super) land_clip: Option<String>,
    pub(super) ladder_clips: [Option<String>; 6],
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
    /// Dual-grip palm bones (`wpnhand_l` / `wpnhand_r`) used for Dual Berettas world models.
    pub wpnhand_l: Option<usize>,
    pub wpnhand_r: Option<usize>,
    /// Neutral-pose rotation calibration aligning `[wpnhand_l, wpnhand_r]` palm axes to `wpn`.
    pub dual_grip_adjustments: [Mat4; 2],
    pub wpn_bone: Option<usize>,
    pub ragdoll_rig: Option<RagdollRig>,
    /// Arm chains and detached weapon anchors for the left and right grips.
    pub(super) arms: [Option<LimbChain>; 2],
    pub(super) grip_anchors: [Option<usize>; 2],
    /// `leg_upper -> leg_lower -> ankle` chains, `[left, right]`, for slope/stair foot IK.
    pub legs: [Option<LimbChain>; 2],
    pub(super) aim_chain: Vec<AimJoint>,
    pub(super) pistol: Option<PistolBones>,
    pub(super) classes: HashMap<NativePoseClass, ClassClipSet>,
    pub(super) class_by_name: HashMap<String, usize>,
    pub(super) deltas_by_name: HashMap<String, usize>,
    pub(super) weapons_by_item: HashMap<u16, usize>,
    pub(super) weapons_by_name: HashMap<String, usize>,
    /// Directional flinch clips: `[Head, Chest, Stomach][Front, Rear, Left, Right]`.
    pub(super) flinch_clips: [[Option<String>; 4]; 3],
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
        let wpnhand_l = bone_index.get("wpnhand_l").copied();
        let wpnhand_r = bone_index.get("wpnhand_r").copied();
        let wpn_bone = bone_index.get("wpn").copied().or(weapon_hand_r);

        let pistol = PistolBones::resolve(&bone_index, &world.parents);
        let aim_chain: Vec<AimJoint> = AIM_CHAIN_SPEC
            .iter()
            .filter_map(|&(name, pitch, yaw)| {
                bone_index
                    .get(name)
                    .map(|&bone| AimJoint { bone, pitch, yaw })
            })
            .collect();

        let find_action_exact_or_prefix = |exact: &str, fallback_prefix: &str| -> Option<String> {
            kit.action_clips
                .keys()
                .find(|k| k.eq_ignore_ascii_case(exact))
                .or_else(|| {
                    kit.action_clips
                        .keys()
                        .find(|k| k.starts_with(fallback_prefix))
                })
                .cloned()
        };
        let ladder_branches = [
            "ladder_facing_slow",
            "ladder_facing_fast",
            "ladder_facing_crouch",
            "ladder_back_slow",
            "ladder_back_fast",
            "ladder_back_crouch",
        ];

        let mut classes = HashMap::new();
        for class in NativePoseClass::ALL {
            let class_name = class.name();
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

            let takeoff_clip = find_action_exact_or_prefix(
                &format!("jump_additive_start_{class_name}"),
                "jump_additive_start",
            );
            let land_clip = find_action_exact_or_prefix(
                &format!("jump_additive_land_{class_name}"),
                "jump_additive_land",
            );
            let ladder_clips = std::array::from_fn(|i| {
                find_action_exact_or_prefix(
                    &format!("{}_{class_name}", ladder_branches[i]),
                    ladder_branches[i],
                )
            });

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
                    takeoff_clip,
                    land_clip,
                    ladder_clips,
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

        let flinch_zones = ["flinch_head", "flinch_chest", "flinch_stomach"];
        let flinch_suffixes = ["", "_rear", "_left", "_right"];
        let flinch_clips = std::array::from_fn(|z| {
            let base = flinch_zones[z];
            std::array::from_fn(|d| {
                let exact = format!("{base}{}", flinch_suffixes[d]);
                find_action_exact_or_prefix(&exact, base)
            })
        });

        let arms = [
            (["arm_upper_l", "arm_lower_l", "hand_l"], 0.6),
            (["arm_upper_r", "arm_lower_r", "hand_r"], -0.6),
        ]
        .map(|(names, side)| {
            LimbChain::resolve(
                &bone_index,
                &world.parents,
                names,
                Vec3::new(-0.2, side, -1.0),
            )
        });
        let grip_anchors = [weapon_hand_l, weapon_hand_r].map(|hand| {
            hand.filter(|i| detached_weapon_bones.contains(i))
                .or_else(|| wpn_bone.filter(|i| detached_weapon_bones.contains(i)))
        });
        let legs = [
            LimbChain::resolve(
                &bone_index,
                &world.parents,
                ["leg_upper_l", "leg_lower_l", "ankle_l"],
                Vec3::X,
            ),
            LimbChain::resolve(
                &bone_index,
                &world.parents,
                ["leg_upper_r", "leg_lower_r", "ankle_r"],
                Vec3::X,
            ),
        ];

        let ragdoll_rig = RagdollRig::from_kit_skeleton(&world);

        let mut rig = Self {
            class_by_name: kit
                .class_clips
                .iter()
                .enumerate()
                .map(|(i, c)| (c.name.clone(), i))
                .collect(),
            kit,
            bone_index,
            upper_mask,
            armed_flinch_mask,
            detached_weapon_bones,
            weapon_hand_r,
            weapon_hand_l,
            wpnhand_l,
            wpnhand_r,
            dual_grip_adjustments: [Mat4::IDENTITY; 2],
            wpn_bone,
            ragdoll_rig,
            arms,
            grip_anchors,
            legs,
            aim_chain,
            pistol,
            classes,
            deltas_by_name,
            weapons_by_item,
            weapons_by_name,
            flinch_clips,
        };
        rig.calibrate_dual_grips();
        Some(rig)
    }

    /// Calibrates `[wpnhand_l, wpnhand_r]` rotation adjustments against the neutral Dual Berettas
    /// aiming pose (`item = 2`), matching `968dc392:playerFigures.ts::calibrateGrips`.
    fn calibrate_dual_grips(&mut self) {
        const DUAL_BERETTAS_ITEM_ID: u16 = 2;
        let Some(wpn_idx) = self.wpn_bone else {
            return;
        };
        let Some(entry) = self
            .resolve_weapon_entry(Some(DUAL_BERETTAS_ITEM_ID), None)
            .cloned()
        else {
            return;
        };
        let Some(class_set) = self
            .classes
            .get(&entry.pose_class)
            .or_else(|| self.classes.get(&NativePoseClass::Pistol))
            .cloned()
        else {
            return;
        };
        let mut tracks = ActiveWeaponTracks::default();
        let (_, world_bones) = evaluate_animgraph_pose(
            self,
            &class_set,
            entry.pose_class,
            Some(&entry),
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            None,
            None,
            None,
            None,
            &mut tracks,
        );
        let Some(&wpn_m) = world_bones.get(wpn_idx) else {
            return;
        };
        let facing = Quat::from_mat4(&wpn_m).normalize();
        for (slot, hand_opt) in [self.wpnhand_l, self.wpnhand_r].into_iter().enumerate() {
            if let Some(hand_idx) = hand_opt
                && let Some(&hand_m) = world_bones.get(hand_idx)
            {
                let hand_rot = Quat::from_mat4(&hand_m).normalize();
                self.dual_grip_adjustments[slot] =
                    Mat4::from_quat((hand_rot.conjugate() * facing).normalize());
            }
        }
    }
}
