//! Deterministic Source-space rigid-body corpse baking and skeleton retargeting.

mod deaths;
mod manager;
mod physics_spec;
mod retarget;
mod rig;
mod solver;
#[cfg(test)]
mod tests;
mod trajectory;
mod world;

use glam::{Mat4, Vec4};

pub use self::deaths::ViewportCamera;
pub(crate) use self::deaths::{RecordedDeaths, RecordedPlayerDeath};
pub use self::manager::RagdollManager;
pub use self::physics_spec::{
    RagdollBodySpec, RagdollJointFrame, RagdollJointLimits, RagdollJointSpec, RagdollPhysicsSpec,
    RagdollShape,
};
pub use self::retarget::CorpsePose;
pub use self::rig::{RagdollRig, ragdoll_impact};
pub use self::solver::{RagdollLaunch, simulate_ragdoll};
pub use self::trajectory::{RagdollBodyPose, RagdollTrajectory, SettledCorpse};

/// Number of canonical humanoid bones accepted by the position-only launch API.
pub const RAGDOLL_NODE_COUNT: usize = 16;
/// Simulation tick rate after the impact phase.
pub const RAGDOLL_HZ: f32 = 60.0;
/// Maximum baked duration in seconds.
pub const RAGDOLL_SECONDS: f32 = 2.0;

pub(super) const SOURCE_TO_WORLD_MAT: Mat4 = Mat4::from_cols(
    Vec4::new(1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.0, 1.0),
);

/// Canonical humanoid bone slots, independent of skeleton and physics body indices.
pub mod node {
    pub const PELVIS: usize = 0;
    pub const CHEST: usize = 1;
    pub const NECK: usize = 2;
    pub const HEAD: usize = 3;
    pub const SHOULDER_L: usize = 4;
    pub const ELBOW_L: usize = 5;
    pub const HAND_L: usize = 6;
    pub const SHOULDER_R: usize = 7;
    pub const ELBOW_R: usize = 8;
    pub const HAND_R: usize = 9;
    pub const HIP_L: usize = 10;
    pub const KNEE_L: usize = 11;
    pub const ANKLE_L: usize = 12;
    pub const HIP_R: usize = 13;
    pub const KNEE_R: usize = 14;
    pub const ANKLE_R: usize = 15;
}

pub const RAGDOLL_BONE_NAMES: [&str; RAGDOLL_NODE_COUNT] = [
    "pelvis",
    "spine_2",
    "neck_0",
    "head_0",
    "arm_upper_l",
    "arm_lower_l",
    "hand_l",
    "arm_upper_r",
    "arm_lower_r",
    "hand_r",
    "leg_upper_l",
    "leg_lower_l",
    "ankle_l",
    "leg_upper_r",
    "leg_lower_r",
    "ankle_r",
];

/// Tick at which a dying player releases their weapon grip.
#[must_use]
pub fn death_grip_release_tick(death_tick: f64, tick_rate: f64) -> f64 {
    death_tick + 0.04 * tick_rate
}

/// Sphere contact reported by a map surface in Source Z-up coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollContact {
    pub normal: [f32; 3],
    pub depth: f32,
}

/// Map collision inputs in Source Z-up coordinates.
pub trait RagdollSurfaceQuery {
    /// Returns the floor Z height directly below the probe.
    fn sample_ground(&self, x: f32, y: f32, z: f32, tick: Option<f64>) -> Option<f32>;

    /// Sphere contact against geometry for point queries.
    fn resolve_collision(
        &self,
        _point: [f32; 3],
        _radius: f32,
        _tick: Option<f64>,
    ) -> Option<RagdollContact> {
        None
    }

    /// Returns complete collision triangles intersecting the Source-space AABB, in stable order.
    fn local_triangles(&self, _min: [f32; 3], _max: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
        Vec::new()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FlatFloorCollider {
    pub floor_z: f32,
}

impl RagdollSurfaceQuery for FlatFloorCollider {
    fn sample_ground(&self, _x: f32, _y: f32, _z: f32, _tick: Option<f64>) -> Option<f32> {
        Some(self.floor_z)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RagdollHitZone {
    Head,
    Chest,
    Stomach,
}

#[derive(Debug, Clone, Copy)]
pub struct RagdollClock {
    pub start_tick: f64,
    pub tick_rate: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct RagdollNodeInfo {
    pub bone: usize,
    pub name: &'static str,
    pub radius: f64,
}
