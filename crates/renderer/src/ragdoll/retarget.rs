//! Retargets baked body transforms to the complete player skeleton and GPU skin palette.

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton};

use super::{
    RagdollBodyPose, RagdollClock, RagdollHitZone, RagdollLaunch, RagdollRig, RagdollSurfaceQuery,
    RagdollTrajectory, SOURCE_TO_WORLD_MAT, SettledCorpse,
    rig::{bone_transform_to_mat4, compose_trs, place_bone},
    solver::simulate_with_pose,
};

/// Baked corpse pose, starting from the player's last living skeleton pose.
#[derive(Debug, Clone)]
pub struct CorpsePose {
    pub death_tick: f64,
    pub origin: [f32; 3],
    pub yaw_deg: f32,
    pub trajectory: RagdollTrajectory,
    pub launch_local: Vec<NativeBoneTransform>,
    launch_world_pos: Vec<Vec3>,
    launch_world_rot: Vec<Quat>,
    launch_world_scale: Vec<f32>,
    hand_r_bone: Option<usize>,
    detached_weapon_bones: Vec<bool>,
}

impl CorpsePose {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn prepare(
        rig: &RagdollRig,
        skeleton: &NativeKitSkeleton,
        launch_local: &[NativeBoneTransform],
        origin: [f32; 3],
        yaw_deg: f32,
        death_tick: f64,
        velocity: [f32; 3],
        impulse: [f32; 3],
        native_impact: bool,
        hit_zone: RagdollHitZone,
        force_bone: Option<usize>,
        impact_position: Option<[f32; 3]>,
        ground_z: f32,
        surface: Option<std::sync::Arc<dyn RagdollSurfaceQuery>>,
        clock: Option<RagdollClock>,
        settled_corpses: &[SettledCorpse],
    ) -> Self {
        let (launch_world_pos, launch_world_rot, launch_world_scale) =
            compose_trs(&skeleton.parents, launch_local);

        let yaw = Quat::from_rotation_z(yaw_deg.to_radians());
        let translation = Vec3::from_array(origin);
        let live: Vec<_> = launch_world_pos
            .iter()
            .zip(&launch_world_rot)
            .map(|(&position, &rotation)| RagdollBodyPose {
                position: translation + yaw * position,
                rotation: (yaw * rotation).normalize(),
            })
            .collect();
        let launch = RagdollLaunch {
            positions: rig.nodes.map(|node| live[node.bone].position.to_array()),
            yaw_deg,
            velocity,
            impulse,
            native_impact,
            hit_zone,
            force_bone,
            impact_position,
            ground_z,
            surface,
            clock,
            settled_corpses,
        };
        let trajectory = simulate_with_pose(rig, &launch, &live, &skeleton.parents);

        Self {
            death_tick,
            origin,
            yaw_deg,
            trajectory,
            launch_local: launch_local.to_vec(),
            launch_world_pos,
            launch_world_rot,
            launch_world_scale,
            hand_r_bone: skeleton.bone("hand_r"),
            detached_weapon_bones: detached_weapon_bones(skeleton),
        }
    }

    /// Evaluates the complete skeleton in model-space Source Z-up.
    #[must_use]
    pub fn evaluate_skeleton(&self, parents: &[Option<usize>], age_seconds: f32) -> Vec<Mat4> {
        let mut positions = self.launch_world_pos.clone();
        let mut rotations = self.launch_world_rot.clone();
        let mut scales = self.launch_world_scale.clone();
        let inverse_yaw = Quat::from_rotation_z(-self.yaw_deg.to_radians());
        let origin = Vec3::from_array(self.origin);

        let mut driven = vec![false; self.launch_local.len()];
        self.trajectory.sample_into(age_seconds, |bone, pose| {
            positions[bone] = inverse_yaw * (pose.position - origin);
            rotations[bone] = (inverse_yaw * pose.rotation).normalize();
            driven[bone] = true;
        });

        for (bone, &local) in self.launch_local.iter().enumerate() {
            if driven[bone] || (self.hand_r_bone.is_some() && self.detached_weapon_bones[bone]) {
                continue;
            }
            let parent = parents[bone].map(|p| (positions[p], rotations[p], scales[p]));
            (positions[bone], rotations[bone], scales[bone]) = place_bone(local, parent);
        }
        // Carry detached weapon bones with the right hand, even if authored outside its branch.
        if let Some(hand) = self.hand_r_bone {
            let delta = (rotations[hand] * self.launch_world_rot[hand].conjugate()).normalize();
            for (bone, &detached) in self.detached_weapon_bones.iter().enumerate() {
                if detached && !driven[bone] {
                    let offset = self.launch_world_pos[bone] - self.launch_world_pos[hand];
                    positions[bone] = positions[hand] + delta * offset;
                    rotations[bone] = (delta * self.launch_world_rot[bone]).normalize();
                }
            }
        }

        positions
            .into_iter()
            .zip(rotations)
            .zip(scales)
            .map(|((position, rotation), scale)| {
                Mat4::from_scale_rotation_translation(Vec3::splat(scale), rotation, position)
            })
            .collect()
    }

    /// Generates GPU skinning matrices for a corpse.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn build_skin_palette(
        &self,
        skeleton_parents: &[Option<usize>],
        age_seconds: f32,
        model_bone_parents: &[Option<usize>],
        model_bone_bind: &[NativeBoneTransform],
        skel_map: &[Option<usize>],
        inverse_binds: &[Mat4],
    ) -> Vec<[[f32; 4]; 4]> {
        let skel_world = self.evaluate_skeleton(skeleton_parents, age_seconds);
        let foot = Vec3::new(self.origin[0], self.origin[2], -self.origin[1]);
        let player_world = Mat4::from_translation(foot)
            * Mat4::from_rotation_y(self.yaw_deg.to_radians())
            * SOURCE_TO_WORLD_MAT;

        let mut model_world = vec![Mat4::IDENTITY; model_bone_bind.len()];
        for (i, &bind) in model_bone_bind.iter().enumerate() {
            if let Some(&world) = skel_map
                .get(i)
                .copied()
                .flatten()
                .and_then(|bone| skel_world.get(bone))
            {
                model_world[i] = world;
            } else {
                let local = bone_transform_to_mat4(bind);
                model_world[i] = model_bone_parents
                    .get(i)
                    .copied()
                    .flatten()
                    .map_or(local, |p| model_world[p] * local);
            }
        }

        model_world
            .iter()
            .zip(inverse_binds)
            .map(|(world, inv)| (player_world * *world * *inv).to_cols_array_2d())
            .collect()
    }
}

fn detached_weapon_bones(skeleton: &NativeKitSkeleton) -> Vec<bool> {
    let mut in_spine = vec![false; skeleton.names.len()];
    let mut weapon = vec![false; skeleton.names.len()];
    for (bone, name) in skeleton.names.iter().enumerate() {
        let lower = name.to_ascii_lowercase();
        let parent = skeleton.parents[bone];
        in_spine[bone] = lower == "spine_0" || parent.is_some_and(|p| in_spine[p]);
        weapon[bone] = !in_spine[bone]
            && (lower.starts_with("wpn")
                || lower.starts_with("weapon_")
                || parent.is_some_and(|p| weapon[p]));
    }
    weapon
}
