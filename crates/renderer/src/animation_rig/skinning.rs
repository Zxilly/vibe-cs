//! Agent skinning palette construction, weapon/dual-berettas skinning, and mount transforms.

use glam::{EulerRot, Mat4, Quat, Vec3};
use vibe_cs_source_assets::{
    NativeBoneTransform, NativeKitSkeleton, NativeSkinnedModel, NativeWeaponEntry,
};

use crate::camera::source_to_world;

use super::math::{
    PoseAccum, compose_skeleton, find_secondary_track, motion_to_mat4, rows3x4_to_mat4,
};
use super::{
    ActiveWeaponTracks, AnimRig, DualGripSplit, EvaluatedPlayerPose, NativePoseTrack,
    SOURCE_TO_WORLD_MAT, SecondaryMountSlot,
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
            let inv = inverse_binds.get(attach_idx).copied().unwrap_or(Mat4::IDENTITY);
            pose.player_world * hand_m * adj * inv
        };
        let left = place_hand(self.wpnhand_l, self.dual_grip_adjustments[0], split.weapon_hand_l);
        let right = place_hand(self.wpnhand_r, self.dual_grip_adjustments[1], split.weapon_hand_r);
        [left, weapon_world, right]
    }

    /// Computes skinning matrices for Dual Berettas split across `wpnhand_l` and `wpnhand_r`.
    #[must_use]
    pub fn evaluate_dual_berettas_skin(
        &self,
        model: &NativeSkinnedModel,
        split: &DualGripSplit,
        pose: &EvaluatedPlayerPose,
    ) -> Option<Vec<[[f32; 4]; 4]>> {
        let attach_inv = rows3x4_to_mat4(model.attach_inv_bind);
        let weapon_world = self.held_weapon_world_matrix(pose, model.rig.as_deref(), attach_inv);
        let inverse_binds: Vec<Mat4> = model
            .inverse_binds
            .iter()
            .map(|r| rows3x4_to_mat4(*r))
            .collect();
        let sides = self.dual_grip_side_matrices(pose, split, weapon_world, &inverse_binds);
        let local_pal = self.evaluate_weapon_skin(model, &pose.weapon_tracks, Mat4::IDENTITY);

        Some(
            local_pal
                .into_iter()
                .enumerate()
                .map(|(i, cols)| {
                    let side = split.bone_sides.get(i).copied().unwrap_or(0);
                    let prefix = sides[(side + 1).clamp(0, 2) as usize];
                    (prefix * Mat4::from_cols_array_2d(&cols)).to_cols_array_2d()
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
        let authored = agent_bone_names.zip(agent_model_world).and_then(|(names, worlds)| {
            spec.authored.iter().find_map(|wanted| {
                let idx = names.iter().position(|n| n.eq_ignore_ascii_case(wanted))?;
                worlds.get(idx).copied()
            })
        });
        // Authored agent mounts already carry the CS2 placement; the guessed body-bone offset is
        // only a fallback for agents that do not ship the attachment.
        let mount = authored.unwrap_or_else(|| {
            let bone_mat = self
                .bone_index
                .get(spec.bone)
                .and_then(|&idx| pose.world_bones.get(idx).copied())
                .unwrap_or(Mat4::IDENTITY);
            bone_mat
                * Mat4::from_translation(Vec3::from_array(spec.position))
                * Mat4::from_euler(EulerRot::ZYX, spec.yaw, spec.pitch, 0.0)
        });
        pose.player_world * mount * weapon_attach_inv_bind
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
