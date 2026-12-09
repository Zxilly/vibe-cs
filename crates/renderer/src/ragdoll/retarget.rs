//! Skeleton retargeting from 16 ragdoll nodes to full CS2 bone palettes.

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton};

use super::rig::bone_transform_to_mat4;
use super::{
    RAGDOLL_NODE_COUNT, RagdollClock, RagdollHitZone, RagdollLaunch, RagdollRig,
    RagdollSurfaceQuery, RagdollTrajectory, SOURCE_TO_WORLD_MAT, SettledCorpse, node,
    simulate_ragdoll,
};
// ---------------------------------------------------------------------------
// Skeleton retargeting (16 ragdoll nodes -> full CS2 skeleton bone palette)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct JointDrive {
    bone: usize,
    node_idx: usize,
    primary: (usize, usize),
    lateral: Option<(usize, usize)>,
    carrier: Option<usize>,
}

type NodeDriveSpec = (usize, (usize, usize), Option<(usize, usize)>, Option<usize>);

const NODE_DRIVES: [NodeDriveSpec; RAGDOLL_NODE_COUNT] = [
    (
        node::PELVIS,
        (node::PELVIS, node::CHEST),
        Some((node::HIP_R, node::HIP_L)),
        None,
    ),
    (
        node::CHEST,
        (node::CHEST, node::NECK),
        Some((node::SHOULDER_R, node::SHOULDER_L)),
        None,
    ),
    (
        node::NECK,
        (node::NECK, node::HEAD),
        Some((node::SHOULDER_R, node::SHOULDER_L)),
        None,
    ),
    (node::HEAD, (node::NECK, node::HEAD), None, Some(node::NECK)),
    (
        node::SHOULDER_L,
        (node::SHOULDER_L, node::ELBOW_L),
        None,
        Some(node::CHEST),
    ),
    (
        node::ELBOW_L,
        (node::ELBOW_L, node::HAND_L),
        None,
        Some(node::SHOULDER_L),
    ),
    (
        node::HAND_L,
        (node::ELBOW_L, node::HAND_L),
        None,
        Some(node::ELBOW_L),
    ),
    (
        node::SHOULDER_R,
        (node::SHOULDER_R, node::ELBOW_R),
        None,
        Some(node::CHEST),
    ),
    (
        node::ELBOW_R,
        (node::ELBOW_R, node::HAND_R),
        None,
        Some(node::SHOULDER_R),
    ),
    (
        node::HAND_R,
        (node::ELBOW_R, node::HAND_R),
        None,
        Some(node::ELBOW_R),
    ),
    (
        node::HIP_L,
        (node::HIP_L, node::KNEE_L),
        None,
        Some(node::PELVIS),
    ),
    (
        node::KNEE_L,
        (node::KNEE_L, node::ANKLE_L),
        None,
        Some(node::HIP_L),
    ),
    (
        node::ANKLE_L,
        (node::KNEE_L, node::ANKLE_L),
        None,
        Some(node::KNEE_L),
    ),
    (
        node::HIP_R,
        (node::HIP_R, node::KNEE_R),
        None,
        Some(node::PELVIS),
    ),
    (
        node::KNEE_R,
        (node::KNEE_R, node::ANKLE_R),
        None,
        Some(node::HIP_R),
    ),
    (
        node::ANKLE_R,
        (node::KNEE_R, node::ANKLE_R),
        None,
        Some(node::KNEE_R),
    ),
];

/// Complete baked corpse pose combining the launch skeleton and its 16-node ragdoll trajectory.
#[derive(Debug, Clone)]
pub struct CorpsePose {
    pub death_tick: f64,
    pub origin: [f32; 3],
    pub yaw_deg: f32,
    pub launch_local: Vec<NativeBoneTransform>,
    pub launch_world_pos: Vec<Vec3>,
    pub launch_world_rot: Vec<Quat>,
    pub launch_world_scale: Vec<f32>,
    pub launch_points_local: [[f32; 3]; RAGDOLL_NODE_COUNT],
    pub trajectory: RagdollTrajectory,
    drives: [JointDrive; RAGDOLL_NODE_COUNT],
    driven_mask: Vec<bool>,
    hand_r_bone: Option<usize>,
    detached_weapon_bones: Vec<usize>,
}

impl CorpsePose {
    /// Prepares a deterministic [`CorpsePose`] from the player's last living skeleton pose.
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
        surface: Option<&dyn RagdollSurfaceQuery>,
        clock: Option<RagdollClock>,
        settled_corpses: &[SettledCorpse],
    ) -> Self {
        let bone_count = skeleton.names.len();
        let (launch_world_pos, launch_world_rot, launch_world_scale) =
            compose_trs(&skeleton.parents, launch_local);

        let yaw = yaw_deg.to_radians();
        let (s, c) = yaw.sin_cos();

        let mut launch_points_local = [[0.0f32; 3]; RAGDOLL_NODE_COUNT];
        let mut launch_points_world = [[0.0f32; 3]; RAGDOLL_NODE_COUNT];
        let mut driven_mask = vec![false; bone_count];

        let mut detached_weapon_bones = Vec::new();
        let mut in_spine = vec![false; bone_count];
        for (idx, name) in skeleton.names.iter().enumerate() {
            let lower = name.to_ascii_lowercase();
            let parent_spine = skeleton.parents[idx].is_some_and(|p| in_spine[p]);
            in_spine[idx] = lower == "spine_0" || parent_spine;
            let parent_wpn = skeleton.parents[idx].is_some_and(|p| driven_mask[p]);
            if !in_spine[idx]
                && (lower.starts_with("wpn") || lower.starts_with("weapon_") || parent_wpn)
            {
                detached_weapon_bones.push(idx);
                driven_mask[idx] = true;
            }
        }

        let drives = std::array::from_fn(|i| {
            let (node_idx, primary, lateral, carrier) = NODE_DRIVES[i];
            let bone = rig.nodes[node_idx].bone;
            let p = launch_world_pos[bone];
            launch_points_local[node_idx] = p.to_array();
            launch_points_world[node_idx] = [
                origin[0] + p.x * c - p.y * s,
                origin[1] + p.x * s + p.y * c,
                origin[2] + p.z,
            ];
            driven_mask[bone] = true;
            JointDrive {
                bone,
                node_idx,
                primary,
                lateral,
                carrier,
            }
        });

        let hand_r_bone = skeleton.bone("hand_r");
        let force_bone = force_bone.and_then(|mut bone| {
            loop {
                if rig.nodes.iter().any(|node| node.bone == bone) {
                    break Some(bone);
                }
                bone = skeleton.parents.get(bone).copied().flatten()?;
            }
        });

        let trajectory = simulate_ragdoll(
            rig,
            &RagdollLaunch {
                positions: launch_points_world,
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
            },
        );

        Self {
            death_tick,
            origin,
            yaw_deg,
            launch_local: launch_local.to_vec(),
            launch_world_pos,
            launch_world_rot,
            launch_world_scale,
            launch_points_local,
            trajectory,
            drives,
            driven_mask,
            hand_r_bone,
            detached_weapon_bones,
        }
    }

    /// Evaluates the full skeleton's model-space matrices (Source Z-up) at `age_seconds` after death.
    #[must_use]
    pub fn evaluate_skeleton(&self, parents: &[Option<usize>], age_seconds: f32) -> Vec<Mat4> {
        let bone_count = self.launch_local.len();
        let mut wt = self.launch_world_pos.clone();
        let mut wq = self.launch_world_rot.clone();
        let mut ws = self.launch_world_scale.clone();

        let world_pts = self.trajectory.sample(age_seconds);
        let yaw = self.yaw_deg.to_radians();
        let (sin_y, cos_y) = yaw.sin_cos();

        let local_pts: [Vec3; RAGDOLL_NODE_COUNT] = std::array::from_fn(|i| {
            let x = world_pts[i][0] - self.origin[0];
            let y = world_pts[i][1] - self.origin[1];
            let z = world_pts[i][2] - self.origin[2];
            Vec3::new(x * cos_y + y * sin_y, y * cos_y - x * sin_y, z)
        });
        let before_pts: [Vec3; RAGDOLL_NODE_COUNT] =
            std::array::from_fn(|i| Vec3::from_array(self.launch_points_local[i]));

        let mut turns = [Quat::IDENTITY; RAGDOLL_NODE_COUNT];
        for (i, drive) in self.drives.iter().enumerate() {
            let carrier_turn = drive.carrier.map(|c| turns[c]);
            let turn = aim_joint(&before_pts, &local_pts, *drive, carrier_turn);
            turns[i] = turn;
            wt[drive.bone] = local_pts[drive.node_idx];
            wq[drive.bone] = (turn * self.launch_world_rot[drive.bone]).normalize();
        }

        // Carry detached weapon hand bones with `hand_r`.
        if let Some(hand_bone) = self.hand_r_bone {
            let delta = (wq[hand_bone] * self.launch_world_rot[hand_bone].conjugate()).normalize();
            let hand_pos = wt[hand_bone];
            let launch_hand_pos = self.launch_world_pos[hand_bone];
            for &bone in &self.detached_weapon_bones {
                let offset = self.launch_world_pos[bone] - launch_hand_pos;
                wt[bone] = hand_pos + delta * offset;
                wq[bone] = (delta * self.launch_world_rot[bone]).normalize();
            }
        }

        // Propagate non-driven child bones (fingers, face, gear) from their driven parents.
        for bone in 0..bone_count {
            if self.driven_mask[bone] {
                continue;
            }
            let local = self.launch_local[bone];
            let lt = Vec3::from_array(local.translation);
            let lq = Quat::from_array(local.rotation).normalize();
            let ls = if local.scale.is_finite() && local.scale > 0.001 {
                local.scale
            } else {
                1.0
            };
            if let Some(parent) = parents[bone] {
                wt[bone] = wt[parent] + wq[parent] * (lt * ws[parent]);
                wq[bone] = (wq[parent] * lq).normalize();
                ws[bone] = ws[parent] * ls;
            } else {
                wt[bone] = lt;
                wq[bone] = lq;
                ws[bone] = ls;
            }
        }

        (0..bone_count)
            .map(|i| Mat4::from_scale_rotation_translation(Vec3::splat(ws[i]), wq[i], wt[i]))
            .collect()
    }

    /// Generates GPU skinning matrices (`player_world * model_bone_world * inverse_bind`) for a corpse.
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

        let bone_count = model_bone_bind.len();
        let mut model_world = vec![Mat4::IDENTITY; bone_count];
        for i in 0..bone_count {
            if let Some(skel_idx) = skel_map.get(i).copied().flatten()
                && let Some(&sw) = skel_world.get(skel_idx)
            {
                model_world[i] = sw;
            } else {
                let local = bone_transform_to_mat4(model_bone_bind[i]);
                model_world[i] = model_bone_parents
                    .get(i)
                    .copied()
                    .flatten()
                    .and_then(|p| model_world.get(p).copied())
                    .map_or(local, |pm| pm * local);
            }
        }

        model_world
            .iter()
            .zip(inverse_binds)
            .map(|(mw, inv)| (player_world * *mw * *inv).to_cols_array_2d())
            .collect()
    }
}

fn aim_joint(
    before: &[Vec3; RAGDOLL_NODE_COUNT],
    after: &[Vec3; RAGDOLL_NODE_COUNT],
    drive: JointDrive,
    carrier: Option<Quat>,
) -> Quat {
    let a = (before[drive.primary.1] - before[drive.primary.0]).normalize_or_zero();
    let b = (after[drive.primary.1] - after[drive.primary.0]).normalize_or_zero();
    if a.length_squared() < 1e-8 || b.length_squared() < 1e-8 {
        return carrier.unwrap_or(Quat::IDENTITY);
    }
    let a_carried = carrier.map_or(a, |c| c * a);
    let mut turn = swing_quat(a_carried, b);
    if let Some(c) = carrier {
        turn = (turn * c).normalize();
    }
    if let Some((lat_from, lat_to)) = drive.lateral {
        let from_lat = turn * (before[lat_to] - before[lat_from]);
        let to_lat = after[lat_to] - after[lat_from];
        let from_perp = b.cross(from_lat).normalize_or_zero();
        let to_perp = b.cross(to_lat).normalize_or_zero();
        if from_perp.length_squared() > 1e-8 && to_perp.length_squared() > 1e-8 {
            let sin_t = b.dot(from_perp.cross(to_perp));
            let cos_t = from_perp.dot(to_perp);
            let twist = Quat::from_axis_angle(b, sin_t.atan2(cos_t));
            turn = (twist * turn).normalize();
        }
    }
    turn
}

fn swing_quat(a: Vec3, b: Vec3) -> Quat {
    let w = 1.0 + a.dot(b);
    if w < 1e-6 {
        let ortho_axis = if a.x.abs() < 0.8 { Vec3::X } else { Vec3::Y };
        let axis = a.cross(ortho_axis).normalize_or_zero();
        return Quat::from_xyzw(axis.x, axis.y, axis.z, 0.0);
    }
    let v = a.cross(b);
    Quat::from_xyzw(v.x, v.y, v.z, w).normalize()
}

fn compose_trs(
    parents: &[Option<usize>],
    local: &[NativeBoneTransform],
) -> (Vec<Vec3>, Vec<Quat>, Vec<f32>) {
    let n = local.len();
    let mut wt = vec![Vec3::ZERO; n];
    let mut wq = vec![Quat::IDENTITY; n];
    let mut ws = vec![1.0f32; n];
    for i in 0..n {
        let lt = Vec3::from_array(local[i].translation);
        let lq = Quat::from_array(local[i].rotation).normalize();
        let ls = if local[i].scale.is_finite() && local[i].scale > 0.001 {
            local[i].scale
        } else {
            1.0
        };
        if let Some(p) = parents[i] {
            wt[i] = wt[p] + wq[p] * (lt * ws[p]);
            wq[i] = (wq[p] * lq).normalize();
            ws[i] = ws[p] * ls;
        } else {
            wt[i] = lt;
            wq[i] = lq;
            ws[i] = ls;
        }
    }
    (wt, wq, ws)
}
