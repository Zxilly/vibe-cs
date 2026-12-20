//! Core Animgraph2 locomotion blending, stance/base actions, and weapon delta layering.

use glam::Quat;
use vibe_cs_source_assets::{
    NativeBoneTransform, NativeClassClip, NativeMotion, NativePoseClass, NativeWeaponDelta,
    NativeWeaponEntry,
};

use crate::{RenderPoseSample, ragdoll::RagdollHitZone, scene::RenderPose};

use super::ik::Grip;
use super::layers::{
    apply_local_track, apply_spine_aim, apply_weapon_action, merge_pose, merge_upper_body,
};
use super::math::{
    PoseAccum, angle_delta_deg, clip_phase, compose_skeleton, running_weight, smoothstep, wrap_deg,
};
use super::rig::ClassClipSet;
use super::{
    AIM_MAX_PITCH_DEG, ActiveWeaponTracks, AnimRig, CROUCH_THRESHOLD, FlinchDirection,
    FlinchSample, FlinchZone, JUMP_HOLD_PHASE, LADDER_ENTER_END, LADDER_ENTER_START,
    LADDER_FAST_SPEED, MOVE_FULL_SPEED, MOVE_START_SPEED, Mat4, PlayerActionKind,
    PlayerActionSample, STANCE_ENTER_END, STANCE_ENTER_START, WeaponActionKind, WeaponActionSample,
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
    recorded_pose: Option<&RenderPose>,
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

    // Reproduce the packet pose at a seek just as at a continuous playback
    // tick. For demos without a usable pose, the rig infers the gait from motion.
    let recorded = !matches!(
        action.map(|a| a.kind),
        Some(PlayerActionKind::Death | PlayerActionKind::Plant | PlayerActionKind::Defuse)
    ) && recorded_pose
        .is_some_and(|pose| accumulate_recorded_pose(rig, pose, &mut acc));
    let action_cover = if recorded {
        0.0
    } else {
        layer_base_action(rig, class_set, &mut acc, pose_class, action, duck)
    };
    let base_weight = if recorded {
        0.0
    } else {
        (1.0 - action_cover).max(0.0)
    };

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

    let packet = recorded_pose.filter(|_| recorded);
    // The movement hull can crouch in one tick during a jump. The grip
    // transition follows the in-air clips' blend weights instead.
    let duck = packet.and_then(airborne_crouch).unwrap_or(duck);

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

    // 4. The graph can restart the takeoff impulse as the crouch pose
    // blends in, well after the pawn has left the ground.
    if let Some(pose) = packet {
        apply_recorded_impulse(rig, &mut local, pose, |p| &p.jump);
    } else if let Some(act) = action {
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
    let recorded_action = allow_weapon_action
        && packet
            .is_some_and(|pose| apply_recorded_upper_body(rig, &mut local, pose, weapon_tracks));
    if allow_weapon_action && let Some(weapon) = weapon_entry {
        let has_recorded_shot = packet
            .is_some_and(|pose| apply_recorded_shot(rig, &mut local, weapon, pose, weapon_tracks));
        if !recorded_action
            && !has_recorded_shot
            && let Some(action) = weapon_action
        {
            apply_weapon_action(rig, &mut local, weapon, action, duck, weapon_tracks);
        }
    }

    // 6. The recorded reaction affects the entire skeleton, including the
    // arms. Only estimate a directional hit from events without a packet.
    if let Some(pose) = packet {
        apply_recorded_impulse(rig, &mut local, pose, |p| &p.flinch);
    } else if action.map(|a| a.kind) != Some(PlayerActionKind::Death)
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
        // Keep both hands on the grip through aim, except when a reload,
        // deploy, throw or slash intentionally detaches the support hand.
        let support_hand_busy = recorded_action
            || allow_weapon_action
                && weapon_action.is_some_and(|w| {
                    !matches!(
                        w.kind,
                        WeaponActionKind::Fire | WeaponActionKind::DualFire { .. }
                    )
                });
        let aim = packet.and_then(recorded_aim);
        let holds_weapon = weapon_entry.is_some() && action_keeps_weapon_grip && !support_hand_busy;
        let pistol = rig.pistol.as_ref().zip(aim.as_ref()).filter(|_| {
            holds_weapon
                && pose_class == NativePoseClass::Pistol
                && weapon_entry.is_some_and(|w| w.item != 2)
        });
        let grips = Grip::capture(
            rig,
            &world,
            [
                holds_weapon
                    && (pose_class == NativePoseClass::Rifle
                        || (pose_class == NativePoseClass::Pistol
                            && aim.is_some()
                            && weapon_entry.is_some_and(|w| w.item != 2))),
                holds_weapon && aim.is_some(),
            ],
            pistol.is_some(),
        );
        // A model-space action can override AimCS during a draw. Without a
        // full aim sample the authored orientation already drives the torso.
        if let Some((bones, aim)) = pistol {
            bones.apply(&world_skel.parents, &mut local, &mut world, aim);
        } else {
            let pitch = aim
                .as_ref()
                .map_or(if recorded_action { 0.0 } else { aim_pitch_deg }, |a| {
                    a.pitch
                });
            let aim_yaw_delta = angle_delta_deg(body_yaw_deg, aim_yaw_deg);
            apply_spine_aim(rig, &mut local, &mut world, pitch, aim_yaw_delta);
            if holds_weapon && let Some(aim) = aim {
                let offset = aim.offset.extend(0.0);
                for &bone in &rig.detached_weapon_bones {
                    world[bone].w_axis += offset;
                }
            }
        }
        // Transitions and the ragdoll launch recompose the local skeleton.
        // Preserve the solved joints and detached roots there too, so a
        // death cannot reset the wrists or snap the gun back to the pelvis.
        let mut store_joint = |bone: usize, world: &[Mat4]| {
            let relative =
                world_skel.parents[bone].map_or(world[bone], |p| world[p].inverse() * world[bone]);
            let (_, rotation, translation) = relative.to_scale_rotation_translation();
            local[bone].rotation = rotation.normalize().to_array();
            local[bone].translation = translation.to_array();
        };
        for &bone in &rig.detached_weapon_bones {
            if world_skel.parents[bone].is_none_or(|p| !rig.upper_mask[p]) {
                store_joint(bone, &world);
            }
        }
        for grip in grips.into_iter().flatten() {
            for joint in grip.solve(&mut world) {
                store_joint(joint, &world);
            }
        }
    }

    (local, world)
}

fn action_frames<'a>(rig: &'a AnimRig, name: &str) -> Option<&'a [Vec<NativeBoneTransform>]> {
    let clip = rig.kit.action_clips.get(name)?;
    (clip.skeleton_id == 0 && !clip.additive).then_some(clip.frames.as_slice())
}

fn recorded_phase(
    sample: &RenderPoseSample,
    from: &[RenderPoseSample],
    next: &[RenderPoseSample],
    alpha: f32,
) -> f32 {
    let unit = |phase| f32::from(phase) / f32::from(u16::MAX);
    // Takeoff can be held on its final key until a mid-air crouch restarts it.
    // If the next packet is already into the new cycle, play its early keys
    // while blending the two stance weights. An explicit zero is a boundary
    // pose itself, so blend the two recorded endpoints in that case.
    if alpha > 0.0
        && sample.clip.starts_with("jump_additive_")
        && from
            .iter()
            .any(|s| s.clip == sample.clip && s.phase == u16::MAX)
        && let Some(to) = next.iter().find(|s| s.clip == sample.clip)
        && (1..u16::MAX).contains(&to.phase)
    {
        return alpha * unit(to.phase);
    }
    unit(sample.phase)
}

/// Sample each recorded phase before blending so a wrap or a switch never
/// plays backwards. A missing clip invalidates its entire packet layer.
fn accumulate_recorded_layer<'a>(
    from: &[RenderPoseSample],
    to: Option<&[RenderPoseSample]>,
    alpha: f32,
    frames: impl Fn(&str) -> Option<&'a [Vec<NativeBoneTransform>]>,
    acc: &mut PoseAccum,
    mut tracks: Option<&mut ActiveWeaponTracks>,
) -> bool {
    let available = |samples: &[RenderPoseSample]| {
        samples
            .iter()
            .all(|s| frames(&s.clip).is_some_and(|f| !f.is_empty()))
    };
    if !available(from) {
        return false;
    }
    let (next, alpha) = match to {
        Some(samples) if available(samples) => (samples, alpha.clamp(0., 1.)),
        _ => (&[][..], 0.),
    };
    let samples = [(from, 1. - alpha), (next, alpha)]
        .into_iter()
        .flat_map(|(layer, fraction)| {
            layer
                .iter()
                .map(move |s| (s, fraction * f32::from(s.weight) / f32::from(u16::MAX)))
        })
        .filter(|&(_, weight)| weight > 1e-6);
    // Do not enqueue a secondary track when the pose itself faded out.
    if samples.clone().map(|(_, weight)| weight).sum::<f32>() <= 1e-5 {
        return false;
    }
    for (sample, weight) in samples {
        let phase = recorded_phase(sample, from, next, alpha);
        let clip = frames(&sample.clip).expect("checked complete pose");
        acc.accumulate_frames(clip, phase, weight);
        if let Some(tracks) = tracks.as_deref_mut() {
            tracks.push(&sample.clip, phase, weight);
        }
    }
    true
}

fn apply_recorded_impulse(
    rig: &AnimRig,
    local: &mut [NativeBoneTransform],
    pose: &RenderPose,
    layer: fn(&crate::RenderPoseFrame) -> &[RenderPoseSample],
) {
    let from = layer(&pose.from);
    let to = pose.to.as_ref().map(layer);
    if from.is_empty() && to.is_none_or(<[_]>::is_empty) {
        return;
    }
    let mut acc = PoseAccum::new(local.len());
    if accumulate_recorded_layer(
        from,
        to,
        pose.alpha,
        |name| {
            let track = rig.kit.action_clips.get(name)?;
            (track.skeleton_id == 0 && track.additive).then_some(track.frames.as_slice())
        },
        &mut acc,
        None,
    ) {
        let weight = acc.total_weight;
        merge_pose(local, &acc.finalize_pose(true), weight, true, None);
    }
}

pub(super) fn accumulate_recorded_pose(
    rig: &AnimRig,
    pose: &RenderPose,
    acc: &mut PoseAccum,
) -> bool {
    let from = &pose.from.samples;
    let to = pose.to.as_ref().map(|p| p.samples.as_slice());
    !from.is_empty()
        && accumulate_recorded_layer(
            from,
            to.filter(|s| !s.is_empty()),
            pose.alpha,
            |name| match rig.class_by_name.get(name) {
                Some(&i) => Some(rig.kit.class_clips[i].frames.as_slice()),
                None => action_frames(rig, name),
            },
            acc,
            None,
        )
}

/// An empty upper-body layer fades the action in or out. The outgoing
/// weapon can still animate after leaving the active equipment slot.
pub(super) fn apply_recorded_upper_body(
    rig: &AnimRig,
    local: &mut [NativeBoneTransform],
    pose: &RenderPose,
    tracks: &mut ActiveWeaponTracks,
) -> bool {
    let from = &pose.from.upper_body;
    let to = pose.to.as_ref().map(|p| p.upper_body.as_slice());
    if from.is_empty() && to.is_none_or(<[_]>::is_empty) {
        return false;
    }
    let mut acc = PoseAccum::new(local.len());
    if !accumulate_recorded_layer(
        from,
        to,
        pose.alpha,
        |name| action_frames(rig, name),
        &mut acc,
        Some(tracks),
    ) {
        return false;
    }
    let weight = acc.total_weight;
    merge_upper_body(rig, local, &acc.finalize(), weight);
    true
}

pub(super) struct Aim {
    pub yaw: f32,
    pub pitch: f32,
    pub crouch: f32,
    pub offset: glam::Vec3,
}

fn airborne_crouch(pose: &RenderPose) -> Option<f32> {
    let weight = |frame: &crate::RenderPoseFrame| {
        if !frame.samples.iter().all(|s| s.clip.starts_with("inair_")) {
            return None;
        }
        Some(
            frame
                .samples
                .iter()
                .filter(|s| s.clip.starts_with("inair_crouch_"))
                .map(|s| f32::from(s.weight) / f32::from(u16::MAX))
                .sum::<f32>(),
        )
    };
    let from = weight(&pose.from)?;
    let to = pose.to.as_ref().and_then(weight).unwrap_or(from);
    Some(from + (to - from) * pose.alpha)
}

/// A mid-air crouch raises the hull bottom by half its 18-unit resize,
/// whereas the skeleton catches up over 0.1 s. The in-air pose reaches
/// full weight in 0.2 s. Use the interpolated eye height to recover how
/// much of the hull change the observer has seen, including skipped packets.
pub(crate) fn airborne_root_offset(pose: &RenderPose, duck: f32, eye_z: f32) -> f32 {
    let Some(crouch) = airborne_crouch(pose) else {
        return 0.0;
    };
    let (progress, hull, sign) = if duck >= CROUCH_THRESHOLD {
        (crouch, 64.0 - eye_z, 1.0)
    } else {
        (1.0 - crouch, eye_z - 46.0, -1.0)
    };
    if progress <= 0.0 || progress >= 0.5 {
        return 0.0;
    }
    let displaced = hull.clamp(0.0, 9.0);
    sign * (18.0 * progress - displaced).min(0.0)
}

/// The planted skeleton follows the pawn pose clock, even for actions
/// without an AimCS task. Only infer its facing when rotation is absent.
pub(super) fn recorded_body_yaw(pose: &RenderPose, eye_yaw: f32) -> f32 {
    if let Some(from) = pose.from.body_yaw {
        let to = pose.to.as_ref().and_then(|p| p.body_yaw).unwrap_or(from);
        wrap_deg(from + angle_delta_deg(from, to) * pose.alpha)
    } else {
        wrap_deg(eye_yaw - recorded_aim(pose).map_or(0.0, |aim| aim.yaw))
    }
}

fn recorded_aim(pose: &RenderPose) -> Option<Aim> {
    let from = pose.from.aim?;
    let to = pose.to.as_ref().and_then(|p| p.aim).unwrap_or(from);
    let lerp = |a: f32, b: f32| a + (b - a) * pose.alpha;
    let angle = |a, b| lerp(f32::from(a), f32::from(b)) * (180.0 / f32::from(u16::MAX)) - 90.0;
    let pitch = angle(from.pitch, to.pitch);
    // Clearance is suppressed by the AimCS crouch weight, which can change
    // in a single packet while the animated crouch is still blending in.
    let unit = |v| f32::from(v) / f32::from(u8::MAX);
    let clearance =
        |a: crate::RenderAim| (unit(a.weapon_drop) * 20.0 - 10.0) * (1.0 - unit(a.crouch));
    let drop =
        lerp(clearance(from), clearance(to)) * (1.0 - (pitch.abs() / AIM_MAX_PITCH_DEG).min(1.0));
    Some(Aim {
        yaw: angle(from.yaw, to.yaw),
        pitch,
        crouch: lerp(unit(from.crouch), unit(to.crouch)),
        offset: glam::Vec3::new(-0.75 * drop.abs(), 0.0, -drop),
    })
}

/// A shooting track can outlast the event window and can restart before
/// reaching its end. Never scrub backwards from the old shot into a new one.
pub(super) fn apply_recorded_shot(
    rig: &AnimRig,
    local: &mut [NativeBoneTransform],
    weapon: &NativeWeaponEntry,
    pose: &RenderPose,
    tracks: &mut ActiveWeaponTracks,
) -> bool {
    let Some(shot) = &pose.from.fire else {
        return false;
    };
    if weapon.fire.as_ref() != Some(&shot.clip)
        && !weapon.world_actions.values().any(|name| *name == shot.clip)
    {
        return false;
    }
    let Some(clip) = rig.kit.action_clips.get(&shot.clip) else {
        return false;
    };
    if clip.skeleton_id != 0 || !clip.additive {
        return false;
    }
    let unit = |v| f32::from(v) / f32::from(u16::MAX);
    let first = unit(shot.phase);
    let phase = pose
        .to
        .as_ref()
        .and_then(|p| p.fire.as_ref())
        .filter(|s| s.clip == shot.clip && s.phase >= shot.phase)
        .map_or_else(
            || (first + pose.elapsed / clip.duration.max(1e-5)).min(1.0),
            |s| first + (unit(s.phase) - first) * pose.alpha,
        );
    let weight = unit(shot.weight);
    let mut acc = PoseAccum::new(local.len());
    acc.accumulate_frames(&clip.frames, phase, 1.0);
    merge_pose(
        local,
        &acc.finalize_pose(true),
        weight,
        true,
        Some(&rig.upper_mask),
    );
    tracks.push(&shot.clip, phase, weight);
    true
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RenderAim, RenderPoseFrame};

    #[test]
    fn skipped_jump_restart_plays_the_early_keys_but_preserves_explicit_endpoints() {
        let key = |phase| RenderPoseSample {
            clip: "jump_additive_start_pistol".into(),
            phase,
            weight: u16::MAX,
        };
        let from = [key(u16::MAX)];
        let next = [key(5120)];
        assert_eq!(recorded_phase(&from[0], &from, &next, 0.0), 1.0);
        for sample in [&from[0], &next[0]] {
            let phase = recorded_phase(sample, &from, &next, 0.5);
            assert_eq!(phase, 2560.0 / 65535.0);
        }
        assert_eq!(recorded_phase(&from[0], &from, &[key(0)], 0.5), 1.0);
        assert_eq!(recorded_phase(&from[0], &from, &from, 0.5), 1.0);
    }

    #[test]
    fn planted_feet_follow_the_short_arc_independently_of_eye_and_aim() {
        let frame = |yaw| RenderPoseFrame {
            body_yaw: Some(yaw),
            ..Default::default()
        };
        let mut pose = RenderPose {
            from: frame(178.0),
            to: Some(frame(-178.0)),
            alpha: 0.25,
            elapsed: 0.0,
        };
        assert_eq!(recorded_body_yaw(&pose, -150.0), 179.0);
        pose.alpha = 0.75;
        pose.from.aim = Some(RenderAim {
            yaw: 32768,
            pitch: 32768,
            weapon_drop: 128,
            crouch: 0,
        });
        assert_eq!(recorded_body_yaw(&pose, -120.0), -179.0);
        pose.to = None;
        assert_eq!(recorded_body_yaw(&pose, -120.0), 178.0);
    }

    #[test]
    fn airborne_root_follows_the_hull_while_aim_has_its_own_crouch_weight() {
        let sample = |clip: &str, weight: u16| RenderPoseSample {
            clip: clip.into(),
            phase: 0,
            weight: weight * 257,
        };
        let frame = |crouch, weapon_drop, aim_crouch| RenderPoseFrame {
            samples: vec![
                sample("inair_w_pistol", 255 - crouch),
                sample("inair_crouch_w_pistol", crouch),
            ],
            aim: Some(RenderAim {
                yaw: 32768,
                pitch: 43690, // 30 degrees down
                weapon_drop,
                crouch: aim_crouch,
            }),
            ..Default::default()
        };
        let mut pose = RenderPose {
            from: frame(20, 56, 255),
            to: Some(frame(80, 56, 255)),
            alpha: 0.5,
            elapsed: 0.0,
        };
        assert!((airborne_crouch(&pose).unwrap() - 50.0 / 255.0).abs() < 1e-5);
        assert_eq!(recorded_aim(&pose).unwrap().offset, glam::Vec3::ZERO);
        let correction = 9.0 - 18.0 * 50.0 / 255.0;
        assert!((airborne_root_offset(&pose, 1.0, 55.0) + correction).abs() < 1e-5);
        assert!((airborne_root_offset(&pose, 1.0, 57.0) + correction - 2.0).abs() < 1e-5);
        pose.from = frame(235, 56, 0);
        pose.to = Some(frame(175, 56, 0));
        assert!((airborne_root_offset(&pose, 0.0, 55.0) - correction).abs() < 1e-5);
        let signed = recorded_aim(&pose).unwrap().offset;
        assert!(signed.x < 0.0 && signed.z > 0.0);

        // A crouched base may still carry ordinary, positive clearance.
        pose.from = frame(255, 204, 0);
        pose.to = Some(frame(255, 56, 255));
        pose.alpha = 0.0;
        assert_eq!(airborne_root_offset(&pose, 1.0, 46.0), 0.0);
        let regular = recorded_aim(&pose).unwrap().offset;
        assert!(regular.abs_diff_eq(glam::Vec3::new(-2.571, 0.0, -3.429), 0.002));
        pose.alpha = 0.5;
        let aim = recorded_aim(&pose).unwrap();
        assert!(aim.offset.abs_diff_eq(regular * 0.5, 1e-5));
        assert_eq!(aim.crouch, 0.5);
        pose.from.samples = vec![sample("idle_pistol", 255)];
        assert_eq!(airborne_crouch(&pose), None);
        assert_eq!(airborne_root_offset(&pose, 1.0, 55.0), 0.0);
    }
}
