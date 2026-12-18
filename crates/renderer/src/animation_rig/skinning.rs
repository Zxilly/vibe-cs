//! Agent skinning palette construction, weapon/dual-berettas skinning, and mount transforms.

use glam::{EulerRot, Mat4, Quat, Vec3};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton, NativeWeaponEntry};

use crate::camera::source_to_world;

use super::math::{PoseAccum, compose_skeleton, find_secondary_track, motion_to_mat4};
use super::{
    ActiveWeaponTracks, AnimRig, DualGripSplit, EvaluatedPlayerPose, SOURCE_TO_WORLD_MAT,
    SecondaryMountSlot,
};

impl AnimRig {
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

    /// Evaluate the held model's secondary rig in model space, shared by
    /// single- and dual-grip weapons and muzzle/attachment queries.
    pub(crate) fn weapon_bones(
        &self,
        rig_path: Option<&str>,
        tracks: &ActiveWeaponTracks,
        bone_names: &[String],
        parents: &[Option<usize>],
        bind: &[NativeBoneTransform],
    ) -> Vec<Mat4> {
        let Some((id, skel)) = rig_path.and_then(|path| self.kit.skeleton_by_path(path)) else {
            return compose_skeleton(parents, bind);
        };
        let mut mixed = None;
        for (name, phase, weight) in [
            (&tracks.first_clip, tracks.first_phase, tracks.first_weight),
            (
                &tracks.second_clip,
                tracks.second_phase,
                tracks.second_weight,
            ),
        ] {
            let Some(track) = name
                .as_ref()
                .and_then(|name| self.kit.action_clips.get(name))
                .and_then(|clip| find_secondary_track(clip, id))
                .filter(|track| !track.frames.is_empty() && weight > 0.0)
            else {
                continue;
            };
            let acc = mixed.get_or_insert_with(|| PoseAccum::new(skel.bind.len()));
            if track.additive {
                // A zero delta on the magazine means keep its bind transform.
                // Treating the delta as an absolute pose moves it to the origin.
                let mut delta = PoseAccum::new(skel.bind.len());
                delta.accumulate_frames(&track.frames, phase, 1.0);
                let mut absolute = skel.bind.clone();
                super::layers::merge_pose(
                    &mut absolute,
                    &delta.finalize_pose(true),
                    1.0,
                    true,
                    None,
                );
                acc.accumulate_slice(&absolute, weight);
            } else {
                acc.accumulate_frames(&track.frames, phase, weight);
            }
        }
        let Some(mut mixed) = mixed else {
            return compose_skeleton(parents, bind);
        };
        mixed.accumulate_slice(&skel.bind, 1.0 - mixed.total_weight);
        let sampled = mixed.finalize();

        // Retarget the VNMSKEL motion onto the VMDL bind, applying its offset once.
        let mut local = bind.to_vec();
        for (bone, name) in local.iter_mut().zip(bone_names) {
            let Some(i) = skel.bone(name) else { continue };
            let src = skel.bind[i];
            let pose = sampled[i];
            for axis in 0..3 {
                bone.translation[axis] += pose.translation[axis] - src.translation[axis];
            }
            let dst = Quat::from_array(bone.rotation).normalize();
            let rest = Quat::from_array(src.rotation).normalize();
            let current = Quat::from_array(pose.rotation).normalize();
            bone.rotation = (dst * rest.conjugate() * current).normalize().to_array();
            bone.scale *= pose.scale / src.scale.max(1e-4);
        }
        compose_skeleton(parents, &local)
    }

    /// Resolves the world-skeleton mount bone for a held third-person weapon: prefers the
    /// weapon rig's authored `secondary_mounts` bone (e.g. `wpn` or `weapon_hand_l` for C4/nade)
    /// and falls back to `wpn` — never the palm-axis `weapon_hand_r` bone, which flips guns 180°.
    #[must_use]
    pub fn held_weapon_mount_bone(&self, weapon_rig_path: Option<&str>) -> Option<usize> {
        let rig_id = weapon_rig_path
            .and_then(|path| self.kit.skeleton_by_path(path))
            .map(|(id, _)| id);
        rig_id
            .and_then(|id| self.world_skeleton().secondary_mounts.get(&id).copied())
            .or(self.wpn_bone)
    }

    /// Computes the renderer Y-up world matrix for a held third-person weapon.
    #[must_use]
    pub fn held_weapon_world_matrix(
        &self,
        pose: &EvaluatedPlayerPose,
        weapon_rig_path: Option<&str>,
        attach_inv_bind: Mat4,
    ) -> Mat4 {
        let mount_m = self
            .held_weapon_mount_bone(weapon_rig_path)
            .and_then(|idx| pose.world_bones.get(idx).copied())
            .unwrap_or(Mat4::IDENTITY);
        pose.player_world * mount_m * attach_inv_bind
    }

    /// Computes `[left, body, right]` placement prefixes for Dual Berettas world models using
    /// calibrated `wpnhand_l` / `wpnhand_r` palm bones (`968dc392:playerFigures.ts::placeHand`).
    #[must_use]
    pub fn dual_grip_side_matrices(
        &self,
        pose: &EvaluatedPlayerPose,
        split: &DualGripSplit,
        weapon_world: Mat4,
        inverse_binds: &[Mat4],
    ) -> [Mat4; 3] {
        let place_hand = |hand_bone: Option<usize>, adj: Mat4, attach_idx: usize| -> Mat4 {
            let Some(hand_m) = hand_bone.and_then(|idx| pose.world_bones.get(idx).copied()) else {
                return weapon_world;
            };
            let inv = inverse_binds
                .get(attach_idx)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            pose.player_world * hand_m * adj * inv
        };
        let left = place_hand(
            self.wpnhand_l,
            self.dual_grip_adjustments[0],
            split.weapon_hand_l,
        );
        let right = place_hand(
            self.wpnhand_r,
            self.dual_grip_adjustments[1],
            split.weapon_hand_r,
        );
        [left, weapon_world, right]
    }

    /// Approximate a mount only if the agent has no matching MDAT attachment.
    pub(crate) fn fallback_mount(
        &self,
        pose: &EvaluatedPlayerPose,
        slot: SecondaryMountSlot,
    ) -> Mat4 {
        let spec = slot.spec();
        let bone = self
            .bone_index
            .get(spec.bone)
            .and_then(|&idx| pose.world_bones.get(idx).copied())
            .unwrap_or(Mat4::IDENTITY);
        pose.player_world
            * bone
            * Mat4::from_translation(Vec3::from_array(spec.position))
            * Mat4::from_euler(EulerRot::ZYX, spec.yaw, spec.pitch, 0.0)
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
    let src_rot =
        Mat4::from_rotation_z(yaw) * Mat4::from_rotation_y(pitch) * Mat4::from_rotation_x(roll);
    Mat4::from_translation(world_pos) * SOURCE_TO_WORLD_MAT * src_rot * attach_inv_bind
}
