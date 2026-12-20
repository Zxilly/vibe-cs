//! Baked rigid-body transforms and static obstacles for later deaths.

use glam::{Quat, Vec3};
use rapier3d::prelude::{Pose, Rotation, SharedShape, Vector};

use super::{RAGDOLL_HZ, RAGDOLL_NODE_COUNT, RAGDOLL_SECONDS};

pub(super) const IMPACT_STEPS: usize = 18;
const INTERVAL_STEPS: usize = (RAGDOLL_HZ * RAGDOLL_SECONDS) as usize;
pub(super) const FRAME_STEPS: usize = INTERVAL_STEPS + IMPACT_STEPS / 2;
pub(super) const MAX_FRAME_STEPS: usize = FRAME_STEPS + INTERVAL_STEPS;

pub(super) fn step_time(step: usize) -> f32 {
    (step as f32 - step.min(IMPACT_STEPS) as f32 * 0.5) / RAGDOLL_HZ
}

/// A rigid body's Source-space bone pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollBodyPose {
    pub position: Vec3,
    pub rotation: Quat,
}

impl RagdollBodyPose {
    pub(super) fn from_rapier(pose: Pose) -> Self {
        Self {
            position: Vec3::from_array(pose.translation.to_array()),
            rotation: Quat::from_array(pose.rotation.to_array()),
        }
    }

    pub(super) fn rapier_pose(self) -> Pose {
        Pose::from_parts(
            Vector::from_array(self.position.to_array()),
            Rotation::from_array(self.rotation.to_array()),
        )
    }
}

#[derive(Debug, Clone)]
pub struct SettledCorpse {
    pub(super) colliders: Vec<(Pose, SharedShape)>,
    pub active_after: f64,
}

/// Rigid-body frames indexed directly by time at 120 Hz during impact and 60 Hz afterward.
#[derive(Debug, Clone)]
pub struct RagdollTrajectory {
    pub(super) frames: Vec<Vec<RagdollBodyPose>>,
    pub(super) body_by_bone: Vec<Option<usize>>,
    pub(super) shapes: Vec<SharedShape>,
    pub(super) canonical: [Option<(usize, Vec3)>; RAGDOLL_NODE_COUNT],
    pub(super) canonical_launch: [[f32; 3]; RAGDOLL_NODE_COUNT],
    pub settled_at: f32,
}

impl RagdollTrajectory {
    fn frame_pair(&self, seconds: f32) -> (&[RagdollBodyPose], &[RagdollBodyPose], f32) {
        let time = seconds.max(0.0) * RAGDOLL_HZ;
        let index = time + time.min(IMPACT_STEPS as f32 * 0.5);
        let start = (index as usize).min(self.frames.len() - 1);
        let end = (start + 1).min(self.frames.len() - 1);
        (
            &self.frames[start],
            &self.frames[end],
            if start == end { 0.0 } else { index.fract() },
        )
    }

    /// Samples a body by kit skeleton bone index.
    #[must_use]
    pub fn sample_bone(&self, seconds: f32, bone: usize) -> Option<RagdollBodyPose> {
        let body = self.body_by_bone.get(bone).copied().flatten()?;
        let (a, b, t) = self.frame_pair(seconds);
        Some(interpolate(a[body], b[body], t))
    }

    /// Writes all driven bones for one playback time using a single frame lookup.
    pub(super) fn sample_into(
        &self,
        seconds: f32,
        mut set_bone: impl FnMut(usize, RagdollBodyPose),
    ) {
        let (a, b, t) = self.frame_pair(seconds);
        for (bone, &body) in self.body_by_bone.iter().enumerate() {
            if let Some(body) = body {
                set_bone(bone, interpolate(a[body], b[body], t));
            }
        }
    }

    /// Samples one of the canonical Source-space bone positions by its humanoid slot.
    #[must_use]
    pub fn sample_node(&self, seconds: f32, slot: usize) -> [f32; 3] {
        self.canonical[slot].map_or(self.canonical_launch[slot], |(body, local)| {
            let (a, b, t) = self.frame_pair(seconds);
            let pose = interpolate(a[body], b[body], t);
            (pose.position + pose.rotation * local).to_array()
        })
    }

    /// Samples all canonical humanoid bone positions (Source Z-up).
    #[must_use]
    pub fn sample(&self, seconds: f32) -> [[f32; 3]; RAGDOLL_NODE_COUNT] {
        std::array::from_fn(|slot| self.sample_node(seconds, slot))
    }

    /// Makes the final body shapes available to later ragdolls as static colliders.
    #[must_use]
    pub fn as_settled_corpse(&self, launch_delay_sec: f64) -> SettledCorpse {
        let final_frame = self
            .frames
            .last()
            .expect("a trajectory includes its launch frame");
        SettledCorpse {
            colliders: final_frame
                .iter()
                .zip(&self.shapes)
                .map(|(pose, shape)| (pose.rapier_pose(), shape.clone()))
                .collect(),
            active_after: f64::from(self.settled_at) - launch_delay_sec,
        }
    }
}

fn interpolate(a: RagdollBodyPose, b: RagdollBodyPose, t: f32) -> RagdollBodyPose {
    if t == 0.0 {
        return a;
    }
    RagdollBodyPose {
        position: a.position.lerp(b.position, t),
        rotation: a.rotation.slerp(b.rotation, t),
    }
}
