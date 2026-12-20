//! Upper-body weapon actions, spine aim rotation, and pose track merging.

use glam::Quat;
use vibe_cs_source_assets::{NativeBoneTransform, NativePoseTrack, NativeWeaponEntry};

use super::math::{PoseAccum, clip_mix, clip_phase, compose_skeleton};
use super::{
    AIM_GRIP_PITCH_SCALE, AIM_MAX_PITCH_DEG, ActiveWeaponTracks, AnimRig, CROUCH_THRESHOLD, Mat4,
    WeaponActionKind, WeaponActionSample,
};
pub(super) fn apply_weapon_action(
    rig: &AnimRig,
    local: &mut [NativeBoneTransform],
    weapon: &NativeWeaponEntry,
    action: &WeaponActionSample,
    duck: f32,
    out_tracks: &mut ActiveWeaponTracks,
) {
    match &action.kind {
        WeaponActionKind::Reload | WeaponActionKind::ReloadEmpty => {
            let empty = matches!(action.kind, WeaponActionKind::ReloadEmpty);
            let stand_name = if empty {
                weapon
                    .world_actions
                    .get("reload_empty")
                    .or_else(|| weapon.reload.as_ref().map(|r| &r.stand))
            } else {
                weapon.reload.as_ref().map(|r| &r.stand)
            };
            let crouch_name = if empty {
                weapon
                    .world_actions
                    .get("reload_empty_crouch")
                    .or_else(|| weapon.reload.as_ref().map(|r| &r.crouch))
                    .or(stand_name)
            } else {
                weapon.reload.as_ref().map(|r| &r.crouch).or(stand_name)
            };
            let (Some(s_name), Some(c_name)) = (stand_name, crouch_name) else {
                return;
            };
            let (Some(s_clip), Some(c_clip)) = (
                rig.kit.action_clips.get(s_name),
                rig.kit.action_clips.get(c_name),
            ) else {
                return;
            };
            let s_phase = clip_phase(s_clip.duration, action.age);
            let c_phase = clip_phase(c_clip.duration, action.age);
            let s_weight = (1.0 - duck) * clip_mix(s_clip, action.age, action.remaining, false);
            let c_weight = duck * clip_mix(c_clip, action.age, action.remaining, false);
            out_tracks.push(s_name, s_phase, s_weight);
            out_tracks.push(c_name, c_phase, c_weight);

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
        WeaponActionKind::Fire | WeaponActionKind::DualFire { .. } => {
            let clip_name = if let WeaponActionKind::DualFire { left } = action.kind {
                let branch = if left { "shoot_left" } else { "shoot_right" };
                weapon
                    .world_actions
                    .get(branch)
                    .or(weapon.fire.as_ref())
                    .or_else(|| weapon.world_actions.get("shoot"))
            } else {
                weapon
                    .fire
                    .as_ref()
                    .or_else(|| weapon.world_actions.get("shoot"))
            };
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
            out_tracks.push(name, phase, 1.0);
            if clip.skeleton_id == 0 {
                let mut acc = PoseAccum::new(local.len());
                acc.accumulate_frames(&clip.frames, phase, 1.0);
                let layer = acc.finalize_pose(clip.additive);
                merge_pose(local, &layer, 1.0, clip.additive, Some(&rig.upper_mask));
            }
        }
        WeaponActionKind::Deploy => {
            let branch =
                if duck > CROUCH_THRESHOLD && weapon.world_actions.contains_key("draw_crouch") {
                    "draw_crouch"
                } else {
                    "draw"
                };
            apply_named_world_weapon_action(rig, local, weapon, branch, action, out_tracks);
        }
        WeaponActionKind::GrenadePullpin => {
            let branch =
                if duck > CROUCH_THRESHOLD && weapon.world_actions.contains_key("pullpin_crouch") {
                    "pullpin_crouch"
                } else {
                    "pullpin"
                };
            let held = WeaponActionSample {
                hold: true,
                ..action.clone()
            };
            apply_named_world_weapon_action(rig, local, weapon, branch, &held, out_tracks);
        }
        WeaponActionKind::GrenadeThrow { underhand } => {
            let candidates: &[&str] = if duck > CROUCH_THRESHOLD {
                if *underhand {
                    &["crouch_throw_near", "throw_underhand", "throw"]
                } else {
                    &["crouch_throw_far", "throw_overhand", "throw"]
                }
            } else if *underhand {
                &["throw_underhand", "throw"]
            } else {
                &["throw_overhand", "throw"]
            };
            let branch = candidates
                .iter()
                .copied()
                .find(|name| weapon.world_actions.contains_key(*name))
                .unwrap_or(candidates[0]);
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

pub(super) fn apply_named_world_weapon_action(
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
    out_tracks.push(clip_name, phase, weight);
    if clip.skeleton_id == 0 {
        let mut acc = PoseAccum::new(local.len());
        acc.accumulate_frames(&clip.frames, phase, weight);
        let layer = acc.finalize_pose(clip.additive);
        merge_pose(local, &layer, weight, clip.additive, Some(&rig.upper_mask));
    }
}

pub(super) fn apply_local_track(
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
    let layer = acc.finalize_pose(track.additive);
    merge_pose(local, &layer, weight, track.additive, mask);
}

pub(super) fn apply_spine_aim(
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
    let down = pitch_deg
        .clamp(-AIM_MAX_PITCH_DEG, AIM_MAX_PITCH_DEG)
        .to_radians();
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

pub(super) fn rotate_local_aim(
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

/// Blend model-space rotations, keeping translations local as in a masked
/// AnimGraph action. The locomotion pelvis can be turned relative to the
/// action pelvis. A local copy at the mask boundary would turn the head
/// and arms a second time, especially during strafes.
pub(super) fn merge_upper_body(
    rig: &AnimRig,
    base: &mut [NativeBoneTransform],
    action: &[NativeBoneTransform],
    weight: f32,
) {
    let parents = &rig.world_skeleton().parents;
    let mut rotations: Vec<[Quat; 3]> = Vec::with_capacity(base.len());
    let weight = weight.min(1.0);
    for (i, (dst, src)) in base.iter_mut().zip(action).enumerate() {
        let [base_parent, action_parent, mixed_parent] =
            parents[i].map_or([Quat::IDENTITY; 3], |p| rotations[p]);
        let a = (base_parent * Quat::from_array(dst.rotation)).normalize();
        let b = (action_parent * Quat::from_array(src.rotation)).normalize();
        let mixed = if rig.upper_mask[i] {
            let q = a.slerp(b, weight).normalize();
            dst.rotation = (mixed_parent.conjugate() * q).normalize().to_array();
            for (to, from) in dst.translation.iter_mut().zip(src.translation) {
                *to += (from - *to) * weight;
            }
            dst.scale += (src.scale - dst.scale) * weight;
            q
        } else {
            a
        };
        rotations.push([a, b, mixed]);
    }
}

pub(super) fn merge_pose(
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
            let mixed =
                Quat::from_xyzw(qa.x * w, qa.y * w, qa.z * w, qa.w * w + (1.0 - w)).normalize();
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
