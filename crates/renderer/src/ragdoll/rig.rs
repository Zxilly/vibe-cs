//! Source skeleton binding and impact scaling.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton};

use super::{
    RAGDOLL_BONE_NAMES, RAGDOLL_NODE_COUNT, RagdollBodyPose, RagdollNodeInfo, RagdollPhysicsSpec,
};

const RADII: [f64; RAGDOLL_NODE_COUNT] = [
    6.5, 7.5, 3.2, 5.5, 3.6, 3.0, 2.7, 3.6, 3.0, 2.7, 4.5, 3.7, 3.5, 4.5, 3.7, 3.5,
];

/// Binds anatomical or authored physics bodies to Source skeleton bones.
#[derive(Debug, Clone)]
pub struct RagdollRig {
    pub nodes: [RagdollNodeInfo; RAGDOLL_NODE_COUNT],
    pub(super) bind: Vec<RagdollBodyPose>,
    pub(super) physics_spec: Option<RagdollPhysicsSpec>,
}

impl RagdollRig {
    #[must_use]
    pub fn from_kit_skeleton(skeleton: &NativeKitSkeleton) -> Option<Self> {
        let (positions, rotations, _) = compose_trs(&skeleton.parents, &skeleton.bind);
        let bind = positions
            .into_iter()
            .zip(rotations)
            .map(|(position, rotation)| RagdollBodyPose { position, rotation })
            .collect();
        let names = skeleton
            .names
            .iter()
            .enumerate()
            .map(|(i, name)| (name.to_ascii_lowercase(), i))
            .collect();
        Self::from_bind(&names, bind)
    }

    /// Builds a rig from lowercase bone names and Source-space bind positions.
    #[must_use]
    pub fn from_bone_positions(
        names: &HashMap<String, usize>,
        bind_positions: &[[f32; 3]],
    ) -> Option<Self> {
        let bind = bind_positions
            .iter()
            .map(|&position| RagdollBodyPose {
                position: Vec3::from_array(position),
                rotation: Quat::IDENTITY,
            })
            .collect();
        Self::from_bind(names, bind)
    }

    fn from_bind(names: &HashMap<String, usize>, bind: Vec<RagdollBodyPose>) -> Option<Self> {
        let mut bones = [0; RAGDOLL_NODE_COUNT];
        for (slot, name) in RAGDOLL_BONE_NAMES.iter().enumerate() {
            let bone = *names.get(*name)?;
            if !bind.get(bone)?.position.is_finite() || bones[..slot].contains(&bone) {
                return None;
            }
            bones[slot] = bone;
        }

        Some(Self {
            nodes: std::array::from_fn(|slot| RagdollNodeInfo {
                bone: bones[slot],
                name: RAGDOLL_BONE_NAMES[slot],
                radius: RADII[slot],
            }),
            bind,
            physics_spec: None,
        })
    }

    /// Attaches authored collision shapes and joint frames after validating the skeleton binding.
    /// Convert VPhys shapes and joint frames to their corresponding skeleton bone frames first.
    #[must_use]
    pub fn with_physics_spec(mut self, spec: RagdollPhysicsSpec) -> Option<Self> {
        if !spec.is_valid(self.bind.len()) {
            return None;
        }
        self.physics_spec = Some(spec);
        Some(self)
    }
}

/// Converts a CS2 death force vector into a clamped impact velocity (Source units/s).
#[must_use]
pub fn ragdoll_impact(force: [f32; 3], direction_only: bool, strength: f32) -> [f32; 3] {
    let force = Vec3::from_array(force).as_dvec3();
    let magnitude = force.length();
    if !magnitude.is_finite() || magnitude < 1e-8 {
        return [0.0; 3];
    }
    let scale = if direction_only {
        f64::from(strength)
    } else {
        0.0048
    };
    (force * scale.min(145.0 / magnitude)).as_vec3().to_array()
}

fn bone_scale(bone: NativeBoneTransform) -> f32 {
    if bone.scale.is_finite() && bone.scale > 0.001 {
        bone.scale
    } else {
        1.0
    }
}

pub(super) fn bone_transform_to_mat4(bone: NativeBoneTransform) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        Vec3::splat(bone_scale(bone)),
        Quat::from_array(bone.rotation).normalize(),
        Vec3::from_array(bone.translation),
    )
}

pub(super) fn place_bone(
    local: NativeBoneTransform,
    parent: Option<(Vec3, Quat, f32)>,
) -> (Vec3, Quat, f32) {
    let translation = Vec3::from_array(local.translation);
    let rotation = Quat::from_array(local.rotation).normalize();
    let scale = bone_scale(local);
    parent.map_or((translation, rotation, scale), |(p, q, s)| {
        (
            p + q * (translation * s),
            (q * rotation).normalize(),
            s * scale,
        )
    })
}

pub(super) fn compose_trs(
    parents: &[Option<usize>],
    local: &[NativeBoneTransform],
) -> (Vec<Vec3>, Vec<Quat>, Vec<f32>) {
    let mut positions = vec![Vec3::ZERO; local.len()];
    let mut rotations = vec![Quat::IDENTITY; local.len()];
    let mut scales = vec![1.0; local.len()];
    for (i, &bone) in local.iter().enumerate() {
        let parent = parents[i].map(|p| (positions[p], rotations[p], scales[p]));
        (positions[i], rotations[i], scales[i]) = place_bone(bone, parent);
    }
    (positions, rotations, scales)
}
