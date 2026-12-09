//! Core Animgraph2 locomotion blending, stance/base actions, and weapon delta layering.

use glam::Quat;
use vibe_cs_source_assets::{
    NativeBoneTransform, NativeClassClip, NativeMotion, NativePoseClass, NativeWeaponDelta,
    NativeWeaponEntry,
};

use crate::ragdoll::RagdollHitZone;

use super::ik::{apply_left_hand_ik, capture_left_hand_grip};
use super::layers::{apply_local_track, apply_spine_aim, apply_weapon_action};
use super::math::{
    PoseAccum, angle_delta_deg, clip_phase, compose_skeleton, running_weight, smoothstep,
};
use super::rig::ClassClipSet;
use super::{
    ActiveWeaponTracks, AnimRig, CROUCH_THRESHOLD, FlinchDirection, FlinchSample, FlinchZone,
    JUMP_HOLD_PHASE, LADDER_ENTER_END, LADDER_ENTER_START, LADDER_FAST_SPEED, MOVE_FULL_SPEED,
    MOVE_START_SPEED, Mat4, PlayerActionKind, PlayerActionSample, STANCE_ENTER_END,
    STANCE_ENTER_START, WeaponActionKind, WeaponActionSample,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_animgraph_pose(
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
    let action_cover = layer_base_action(rig, class_set, &mut acc, pose_class, action, duck);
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
            (
                class_set.walk,
                moving * (1.0 - duck) * (1.0 - running),
                false,
            ),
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
    // Keep weapon grip delta active during Jump/Turn/Land/Flashed so jumping players still hold
    // their exact rifle/AWP/SMG grip instead of reverting to the generic `_default_rifle` hand pose.
    let action_keeps_weapon_grip = !matches!(
        action.map(|a| a.kind),
        Some(
            PlayerActionKind::Plant
                | PlayerActionKind::Defuse
                | PlayerActionKind::Ladder
                | PlayerActionKind::Death
        )
    );
    if (action_cover == 0.0 || action_keeps_weapon_grip)
        && let Some(delta_name) = weapon_entry.and_then(|w| w.delta.as_deref())
        && let Some(&delta_idx) = rig.deltas_by_name.get(delta_name)
        && let Some(delta) = rig.kit.deltas.get(delta_idx)
    {
        let delta_moving = if action.map(|a| a.kind) == Some(PlayerActionKind::Jump) {
            1.0
        } else {
            moving
        };
        apply_weapon_delta(&mut local, delta, &rig.upper_mask, duck, delta_moving);
    }

    // 4. Per-class jump takeoff / land additive impulses.
    if let Some(act) = action {
        if act.kind == PlayerActionKind::Jump
            && let Some(name) = &class_set.takeoff_clip
            && let Some(track) = rig.kit.action_clips.get(name)
        {
            apply_local_track(&mut local, track, act.age, None);
        } else if act.kind == PlayerActionKind::Land
            && let Some(name) = &class_set.land_clip
            && let Some(track) = rig.kit.action_clips.get(name)
        {
            apply_local_track(&mut local, track, act.age, None);
        }
    }

    // 5. Upper-body masked weapon action (fire, reload, deploy, grenade pullpin/throw, knife slash).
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

    // 6. Directional damage flinch overlay (head/neck when armed, upper body when unarmed).
    if action.map(|a| a.kind) != Some(PlayerActionKind::Death)
        && let Some(fl) = flinch
        && fl.age <= 1.0
    {
        let zone_idx = match fl.zone {
            FlinchZone::Head => 0,
            FlinchZone::Chest => 1,
            FlinchZone::Stomach => 2,
        };
        let dir_idx = match fl.direction {
            FlinchDirection::Front => 0,
            FlinchDirection::Rear => 1,
            FlinchDirection::Left => 2,
            FlinchDirection::Right => 3,
        };
        if let Some(clip_name) = &rig.flinch_clips[zone_idx][dir_idx]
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
        // Two-handed long guns keep the support hand on the weapon through the aim matrix,
        // except when an upper-body action (reload, deploy, throw, slash) intentionally detaches `hand_l`.
        let support_hand_busy = allow_weapon_action
            && weapon_action.is_some_and(|w| {
                !matches!(
                    w.kind,
                    WeaponActionKind::Fire | WeaponActionKind::DualFire { .. }
                )
            });
        let left_grip = (pose_class == NativePoseClass::Rifle
            && weapon_entry.is_some()
            && action_keeps_weapon_grip
            && !support_hand_busy)
            .then(|| capture_left_hand_grip(rig, &world))
            .flatten();
        let aim_yaw_delta = angle_delta_deg(body_yaw_deg, aim_yaw_deg);
        apply_spine_aim(rig, &mut local, &mut world, aim_pitch_deg, aim_yaw_delta);
        if let Some(grip) = left_grip {
            apply_left_hand_ik(rig, &mut world, grip);
        }
    }

    (local, world)
}

pub(super) fn layer_base_action(
    rig: &AnimRig,
    class_set: &ClassClipSet,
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

    if act.kind == PlayerActionKind::Death && rig.ragdoll_rig.is_none() {
        let preferred = match act.death_hit_zone {
            RagdollHitZone::Head => "death_poses_head",
            _ if duck >= CROUCH_THRESHOLD => "death_poses_crouch_body",
            RagdollHitZone::Stomach => "death_gut_a",
            RagdollHitZone::Chest => "death_chest_a",
        };
        if let Some(track) = [preferred, "death_chest_a", "death_chest_b"]
            .into_iter()
            .filter_map(|name| rig.kit.action_clips.get(name))
            .find(|track| !track.frames.is_empty())
        {
            acc.accumulate_frames(&track.frames, clip_phase(track.duration, act.age), 1.0);
            return 1.0;
        }
    }

    if act.kind == PlayerActionKind::Ladder {
        let branch = if duck > CROUCH_THRESHOLD {
            2
        } else {
            usize::from(act.ladder_speed.abs() > LADDER_FAST_SPEED)
        };
        let back_offset = usize::from(act.ladder_speed < 0.0) * 3;
        let clip_name = class_set.ladder_clips[branch + back_offset]
            .as_ref()
            .or(class_set.ladder_clips[branch].as_ref())
            .or(class_set.ladder_clips[0].as_ref());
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

pub(super) fn apply_weapon_delta(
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
