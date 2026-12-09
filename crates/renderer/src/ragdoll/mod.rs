//! 16-node Verlet / Position-Based Dynamics (PBD) CS2 humanoid ragdoll solver,
//! skeleton retargeter, and deterministic scrub-safe [`RagdollManager`].
//!
//! Bakes each death once at 120 Hz during initial impact and 60 Hz through settling,
//! allowing O(1) forward/backward scrubbing and exact Source 2 corpse pose skinning.

mod constraints;
mod deaths;
mod manager;
mod retarget;
mod rig;
mod solver;
#[cfg(test)]
mod tests;

pub(crate) use self::deaths::{RecordedDeaths, RecordedPlayerDeath};
pub use self::deaths::ViewportCamera;
pub use self::manager::RagdollManager;
pub use self::retarget::CorpsePose;
pub use self::rig::{RagdollRig, ragdoll_impact};
pub use self::solver::{RagdollLaunch, RagdollTrajectory, SettledCorpse, simulate_ragdoll};
use glam::{Mat4, Vec4};

/// Number of physics nodes in the CS2 humanoid ragdoll.
pub const RAGDOLL_NODE_COUNT: usize = 16;
/// Simulation tick rate in Hz after initial impact sub-stepping.
pub const RAGDOLL_HZ: f32 = 60.0;
/// Maximum baked ragdoll duration in seconds.
pub const RAGDOLL_SECONDS: f32 = 1.5;

pub(super) const RAGDOLL_STEPS: usize = 90; // 60 Hz * 1.5 s
pub(super) const BASE_DT: f64 = 1.0 / 60.0;
pub(super) const GRAVITY: f64 = 800.0;
const DEATH_GRIP_RELEASE_SECONDS: f32 = 0.04;

// Solver tuning constants matching CS2 physics behavior.
pub(super) const SOLVER_ITERATIONS: usize = 10;
pub(super) const IMPACT_STEPS: usize = 9;
pub(super) const IMPACT_ITERATIONS: usize = 14;
pub(super) const IMPACT_ITERATION_STEP_THRESHOLD: usize = 2;
pub(super) const HINGE_ITERATIONS: usize = 4;
pub(super) const REST_ITERATIONS: usize = 32;
pub(super) const COLLISION_REFRESH_PASSES: usize = 4;
pub(super) const MIN_RESPONSE_WEIGHT: f64 = 0.2;
pub(super) const LINK_RELAXATION: f64 = 1.3;
pub(super) const CONTACT_SLOP: f64 = 0.00002;
pub(super) const LINEAR_DAMPING: f64 = 0.98;
pub(super) const FRICTION_COEFFICIENT: f64 = 0.72;
pub(super) const DIST_EPS: f64 = 1e-6;
pub(super) const FRICTION_PUSH_EPS: f64 = 1e-7;
pub(super) const PHASE_SNAP_EPS: f64 = 1e-8;

// Impact tuning constants.
pub(super) const IMPACT_MAX_SPEED: f64 = 145.0;
pub(super) const NATIVE_FORCE_SCALE: f64 = 0.0048;
pub(super) const GROUNDED_FOOT_TOLERANCE: f64 = 12.0;
pub(super) const OPPOSED_VELOCITY_DAMP: f64 = 0.8;
pub(super) const TIP_FACTOR: f64 = 0.65;
pub(super) const NATIVE_TORSO_SPREAD: f64 = 0.64;
pub(super) const NATIVE_LIMB_SPREAD: f64 = 0.40;
pub(super) const FALLBACK_TORSO_SPREAD: f64 = 0.32;
pub(super) const FALLBACK_LIMB_SPREAD: f64 = 0.13;

// Joint and posture limit constants.
pub(super) const HINGE_MIN_ANGLE_DEG: f64 = 36.0;
pub(super) const HINGE_WEIGHT: f64 = 0.75;
pub(super) const KNEE_REST_ANGLE_DEG: f64 = 115.0;
pub(super) const ELBOW_REST_ANGLE_DEG: f64 = 80.0;
pub(super) const HINGE_REST_WEIGHT: f64 = 0.65;
pub(super) const PELVIS_NECK_RATIO: f64 = 0.96;
pub(super) const PELVIS_NECK_WEIGHT: f64 = 0.85;
pub(super) const CHEST_HEAD_RATIO: f64 = 0.87;
pub(super) const CHEST_HEAD_WEIGHT: f64 = 0.65;
pub(super) const CHEST_KNEE_RATIO: f64 = 0.78;
pub(super) const CHEST_ANKLE_RATIO: f64 = 0.82;
pub(super) const CHEST_HAND_MIN: f64 = 15.0;
pub(super) const CHEST_LIMB_WEIGHT: f64 = 0.45;
pub(super) const ANKLE_SPREAD_MIN: f64 = 13.0;
pub(super) const ANKLE_SPREAD_WEIGHT: f64 = 0.55;
pub(super) const HAND_SPREAD_MIN: f64 = 17.0;
pub(super) const HAND_SPREAD_WEIGHT: f64 = 0.45;
pub(super) const LEG_SPREAD_MAX: f64 = 35.0;
pub(super) const LEG_SPREAD_WEIGHT: f64 = 0.4;
pub(super) const KNEE_HINGE_CORRECTION: f64 = 0.85;
pub(super) const ELBOW_HINGE_CORRECTION: f64 = 0.45;
pub(super) const HINGE_CORRECTION_MAX: f64 = 2.0;
pub(super) const HINGE_NORMAL_SQ_MIN: f64 = 0.06;
pub(super) const ELBOW_SIDE_BIAS: f64 = 0.7;

// Corpse-to-corpse separation, ground, relaxation, sleep.
pub(super) const CORPSE_CLEARANCE: f64 = 42.0;
pub(super) const CORPSE_VERTICAL_BAND: f64 = 14.0;
pub(super) const CORPSE_MAX_PUSH_PER_ITER: f64 = 0.65;
pub(super) const CORPSE_SEPARATE_AFTER_SECONDS: f64 = 0.32;
pub(super) const CORPSE_OVERLAP_BUFFER_SECONDS: f64 = 0.25;
pub(super) const SUPPORT_STEP_HEIGHT: f64 = 16.0;
pub(super) const TORSO_CLEARANCE: f64 = 8.0;
pub(super) const HEAD_CLEARANCE: f64 = 6.5;
pub(super) const LEVEL_FLOOR_TOLERANCE: f64 = 0.25;
pub(super) const SUPPORT_EDGE_STEP_TOLERANCE: f64 = 0.5;
pub(super) const RELAX_START_SECONDS: f64 = 0.04;
pub(super) const RELAX_DURATION_SECONDS: f64 = 0.30;
pub(super) const SLEEP_MIN_AGE_SECONDS: f64 = 0.5;
pub(super) const SLEEP_MAX_SLIDE_PER_STEP: f64 = 0.14;
pub(super) const SLEEP_REQUIRED_QUIET_FRAMES: usize = 5;

/// Right-handed rotation mapping Source 2 Z-up `(x, y, z)` to renderer Y-up `(x, z, -y)`.
pub(super) const SOURCE_TO_WORLD_MAT: Mat4 = Mat4::from_cols(
    Vec4::new(1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.0, 1.0),
);

/// Canonical node indices in the 16-node ragdoll.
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

/// Bone names for the 16 humanoid ragdoll nodes in canonical order.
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

pub(super) const RADII: [f64; RAGDOLL_NODE_COUNT] = [
    7.0, 7.0, 4.0, 5.5, 5.5, 4.0, 3.5, 5.5, 4.0, 3.5, 6.0, 4.5, 4.5, 6.0, 4.5, 4.5,
];

pub(super) const INV_MASS: [f64; RAGDOLL_NODE_COUNT] = [
    0.35, 0.35, 1.0, 0.7, 0.7, 1.0, 1.6, 0.7, 1.0, 1.6, 0.55, 0.8, 1.2, 0.55, 0.8, 1.2,
];

pub(super) const LINKS: [(usize, usize); 21] = [
    (node::PELVIS, node::CHEST),
    (node::CHEST, node::NECK),
    (node::NECK, node::HEAD),
    (node::NECK, node::SHOULDER_L),
    (node::NECK, node::SHOULDER_R),
    (node::CHEST, node::SHOULDER_L),
    (node::CHEST, node::SHOULDER_R),
    (node::SHOULDER_L, node::SHOULDER_R),
    (node::SHOULDER_L, node::ELBOW_L),
    (node::ELBOW_L, node::HAND_L),
    (node::SHOULDER_R, node::ELBOW_R),
    (node::ELBOW_R, node::HAND_R),
    (node::PELVIS, node::HIP_L),
    (node::PELVIS, node::HIP_R),
    (node::HIP_L, node::HIP_R),
    (node::CHEST, node::HIP_L),
    (node::CHEST, node::HIP_R),
    (node::HIP_L, node::KNEE_L),
    (node::KNEE_L, node::ANKLE_L),
    (node::HIP_R, node::KNEE_R),
    (node::KNEE_R, node::ANKLE_R),
];

#[derive(Debug, Clone, Copy)]
pub(super) struct HingeSpec {
    pub(super) a: usize,
    pub(super) joint: usize,
    pub(super) b: usize,
    pub(super) side: f64,
}

pub(super) const HINGES: [HingeSpec; 4] = [
    HingeSpec {
        a: node::HIP_L,
        joint: node::KNEE_L,
        b: node::ANKLE_L,
        side: 0.0,
    },
    HingeSpec {
        a: node::HIP_R,
        joint: node::KNEE_R,
        b: node::ANKLE_R,
        side: 0.0,
    },
    HingeSpec {
        a: node::SHOULDER_L,
        joint: node::ELBOW_L,
        b: node::HAND_L,
        side: ELBOW_SIDE_BIAS,
    },
    HingeSpec {
        a: node::SHOULDER_R,
        joint: node::ELBOW_R,
        b: node::HAND_R,
        side: -ELBOW_SIDE_BIAS,
    },
];

pub(super) const LEG_SPREAD: DistanceConstraint = DistanceConstraint {
    a: node::ANKLE_L,
    b: node::ANKLE_R,
    min: 0.0,
    max: LEG_SPREAD_MAX,
    weight: LEG_SPREAD_WEIGHT,
};

/// Tick at which a dying player releases their weapon grip.
#[must_use]
pub fn death_grip_release_tick(death_tick: f64, tick_rate: f64) -> f64 {
    death_tick + f64::from(DEATH_GRIP_RELEASE_SECONDS) * tick_rate
}

/// Sphere collision contact returned by a map height/mesh collider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollContact {
    /// Unit normal pointing out of solid geometry in Source Z-up coordinates.
    pub normal: [f32; 3],
    /// Penetration depth in Source units (`> 0`).
    pub depth: f32,
}

/// Map surface & collision query interface for ragdoll simulation (Source Z-up coordinates).
pub trait RagdollSurfaceQuery {
    /// Returns the floor Z height directly below `(x, y, z)` if supported.
    fn sample_ground(&self, x: f32, y: f32, z: f32, tick: Option<f64>) -> Option<f32>;

    /// Optional sphere contact against map geometry (walls, stairs, props).
    fn resolve_collision(
        &self,
        _point: [f32; 3],
        _radius: f32,
        _tick: Option<f64>,
    ) -> Option<RagdollContact> {
        None
    }
}

/// Simple flat-floor surface collider for testing or fallback when map physics are absent.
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

#[derive(Debug, Clone, Copy)]
pub(super) struct DistanceConstraint {
    pub(super) a: usize,
    pub(super) b: usize,
    pub(super) min: f64,
    pub(super) max: f64,
    pub(super) weight: f64,
}
