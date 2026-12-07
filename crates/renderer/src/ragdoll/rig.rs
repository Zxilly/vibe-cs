//! Humanoid ragdoll rig construction from Source 2 kit skeletons and impact impulse scaling.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton};

use super::{
    ANKLE_SPREAD_MIN, ANKLE_SPREAD_WEIGHT, CHEST_ANKLE_RATIO, CHEST_HAND_MIN, CHEST_HEAD_RATIO,
    CHEST_HEAD_WEIGHT, CHEST_KNEE_RATIO, CHEST_LIMB_WEIGHT, DistanceConstraint,
    ELBOW_REST_ANGLE_DEG, HAND_SPREAD_MIN, HAND_SPREAD_WEIGHT, HINGE_MIN_ANGLE_DEG,
    HINGE_REST_WEIGHT, HINGE_WEIGHT, HINGES, IMPACT_MAX_SPEED, KNEE_REST_ANGLE_DEG,
    LINK_RELAXATION, LINKS, NATIVE_FORCE_SCALE, PELVIS_NECK_RATIO, PELVIS_NECK_WEIGHT, RADII,
    RAGDOLL_BONE_NAMES, RAGDOLL_NODE_COUNT, RagdollNodeInfo, node,
};
/// Precomputed rest lengths and anatomical constraints for a CS2 humanoid skeleton.
#[derive(Debug, Clone)]
pub struct RagdollRig {
    pub nodes: [RagdollNodeInfo; RAGDOLL_NODE_COUNT],
    pub(super) distances: Vec<DistanceConstraint>,
    pub(super) limb_limits: Vec<DistanceConstraint>,
    pub(super) resting_limits: Vec<DistanceConstraint>,
}

impl RagdollRig {
    /// Builds a [`RagdollRig`] from a [`NativeKitSkeleton`]'s bind pose.
    #[must_use]
    pub fn from_kit_skeleton(skeleton: &NativeKitSkeleton) -> Option<Self> {
        let mut world = vec![Mat4::IDENTITY; skeleton.bind.len()];
        for i in 0..skeleton.bind.len() {
            let local = bone_transform_to_mat4(skeleton.bind[i]);
            world[i] = skeleton.parents[i].map_or(local, |p| world[p] * local);
        }
        let positions: Vec<[f32; 3]> = world
            .iter()
            .map(|m| m.w_axis.truncate().to_array())
            .collect();
        let names: HashMap<String, usize> = skeleton
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_ascii_lowercase(), i))
            .collect();
        Self::from_bone_positions(&names, &positions)
    }

    /// Builds a [`RagdollRig`] from lowercase bone name map and bind-pose world positions (Source space).
    #[must_use]
    pub fn from_bone_positions(
        names: &HashMap<String, usize>,
        bind_positions: &[[f32; 3]],
    ) -> Option<Self> {
        let mut bones = [0usize; RAGDOLL_NODE_COUNT];
        for (i, &name) in RAGDOLL_BONE_NAMES.iter().enumerate() {
            bones[i] = *names.get(name)?;
        }
        let nodes = std::array::from_fn(|i| RagdollNodeInfo {
            bone: bones[i],
            name: RAGDOLL_BONE_NAMES[i],
            radius: RADII[i],
        });
        let rest_len = |a: usize, b: usize| -> f64 {
            let pa = bind_positions[bones[a]];
            let pb = bind_positions[bones[b]];
            let dx = f64::from(pb[0] - pa[0]);
            let dy = f64::from(pb[1] - pa[1]);
            let dz = f64::from(pb[2] - pa[2]);
            (dx * dx + dy * dy + dz * dz).sqrt()
        };

        let mut distances: Vec<DistanceConstraint> = LINKS
            .iter()
            .map(|&(a, b)| {
                let rest = rest_len(a, b);
                DistanceConstraint {
                    a,
                    b,
                    min: rest,
                    max: rest,
                    weight: LINK_RELAXATION,
                }
            })
            .collect();
        // Project shorter links last so contact corrections are proportionally cleaner.
        distances.sort_by(|a, b| b.min.total_cmp(&a.min));

        let mut limb_limits = Vec::with_capacity(6);
        let mut resting_limits = Vec::with_capacity(12);
        let min_only = |a: usize, b: usize, min: f64, weight: f64| DistanceConstraint {
            a,
            b,
            min,
            max: f64::INFINITY,
            weight,
        };

        for h in HINGES {
            let upper = rest_len(h.a, h.joint);
            let lower = rest_len(h.joint, h.b);
            let chord = |angle_deg: f64| -> f64 {
                (upper * upper + lower * lower
                    - 2.0 * upper * lower * angle_deg.to_radians().cos())
                .max(0.0)
                .sqrt()
            };
            limb_limits.push(DistanceConstraint {
                a: h.a,
                b: h.b,
                min: chord(HINGE_MIN_ANGLE_DEG),
                max: upper + lower,
                weight: HINGE_WEIGHT,
            });
            let rest_angle = if h.side == 0.0 {
                KNEE_REST_ANGLE_DEG
            } else {
                ELBOW_REST_ANGLE_DEG
            };
            resting_limits.push(min_only(h.a, h.b, chord(rest_angle), HINGE_REST_WEIGHT));
        }

        limb_limits.push(min_only(
            node::PELVIS,
            node::NECK,
            rest_len(node::PELVIS, node::NECK) * PELVIS_NECK_RATIO,
            PELVIS_NECK_WEIGHT,
        ));
        limb_limits.push(min_only(
            node::CHEST,
            node::HEAD,
            rest_len(node::CHEST, node::HEAD) * CHEST_HEAD_RATIO,
            CHEST_HEAD_WEIGHT,
        ));

        for (knee, ankle, hand) in [
            (node::KNEE_L, node::ANKLE_L, node::HAND_L),
            (node::KNEE_R, node::ANKLE_R, node::HAND_R),
        ] {
            resting_limits.push(min_only(
                node::CHEST,
                knee,
                rest_len(node::CHEST, knee) * CHEST_KNEE_RATIO,
                CHEST_LIMB_WEIGHT,
            ));
            resting_limits.push(min_only(
                node::CHEST,
                ankle,
                rest_len(node::CHEST, ankle) * CHEST_ANKLE_RATIO,
                CHEST_LIMB_WEIGHT,
            ));
            resting_limits.push(min_only(
                node::CHEST,
                hand,
                CHEST_HAND_MIN,
                CHEST_LIMB_WEIGHT,
            ));
        }
        resting_limits.push(min_only(
            node::ANKLE_L,
            node::ANKLE_R,
            ANKLE_SPREAD_MIN,
            ANKLE_SPREAD_WEIGHT,
        ));
        resting_limits.push(min_only(
            node::HAND_L,
            node::HAND_R,
            HAND_SPREAD_MIN,
            HAND_SPREAD_WEIGHT,
        ));

        Some(Self {
            nodes,
            distances,
            limb_limits,
            resting_limits,
        })
    }
}

/// Converts a CS2 death force vector into a clamped impact velocity impulse (Source units/s).
#[must_use]
pub fn ragdoll_impact(force: [f32; 3], direction_only: bool, strength: f32) -> [f32; 3] {
    let fx = f64::from(force[0]);
    let fy = f64::from(force[1]);
    let fz = f64::from(force[2]);
    let mag = (fx * fx + fy * fy + fz * fz).sqrt();
    if mag < 1e-8 {
        return [0.0; 3];
    }
    let raw_scale = if direction_only {
        f64::from(strength)
    } else {
        NATIVE_FORCE_SCALE
    };
    let scale = raw_scale.min(IMPACT_MAX_SPEED / mag);
    [(fx * scale) as f32, (fy * scale) as f32, (fz * scale) as f32]
}

pub(super) fn bone_transform_to_mat4(m: NativeBoneTransform) -> Mat4 {
    let q = Quat::from_array(m.rotation).normalize();
    let s = if m.scale.is_finite() && m.scale > 0.001 {
        m.scale
    } else {
        1.0
    };
    Mat4::from_scale_rotation_translation(Vec3::splat(s), q, Vec3::from_array(m.translation))
}
