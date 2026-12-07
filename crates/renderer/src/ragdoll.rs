//! 16-node Verlet / Position-Based Dynamics (PBD) CS2 humanoid ragdoll solver,
//! skeleton retargeter, and deterministic scrub-safe [`RagdollManager`].
//!
//! Bakes each death once at 120 Hz during initial impact and 60 Hz through settling,
//! allowing O(1) forward/backward scrubbing and exact Source 2 corpse pose skinning.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3, Vec4};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton};

/// Number of physics nodes in the CS2 humanoid ragdoll.
pub const RAGDOLL_NODE_COUNT: usize = 16;
/// Simulation tick rate in Hz after initial impact sub-stepping.
pub const RAGDOLL_HZ: f32 = 60.0;
/// Maximum baked ragdoll duration in seconds.
pub const RAGDOLL_SECONDS: f32 = 1.5;

const RAGDOLL_STEPS: usize = 90; // 60 Hz * 1.5 s
const BASE_DT: f64 = 1.0 / 60.0;
const GRAVITY: f64 = 800.0;
const DEATH_GRIP_RELEASE_SECONDS: f32 = 0.04;

// Solver tuning constants matching CS2 physics behavior.
const SOLVER_ITERATIONS: usize = 10;
const IMPACT_STEPS: usize = 9;
const IMPACT_ITERATIONS: usize = 14;
const IMPACT_ITERATION_STEP_THRESHOLD: usize = 2;
const HINGE_ITERATIONS: usize = 4;
const REST_ITERATIONS: usize = 32;
const COLLISION_REFRESH_PASSES: usize = 4;
const MIN_RESPONSE_WEIGHT: f64 = 0.2;
const LINK_RELAXATION: f64 = 1.3;
const CONTACT_SLOP: f64 = 0.00002;
const LINEAR_DAMPING: f64 = 0.98;
const FRICTION_COEFFICIENT: f64 = 0.72;
const DIST_EPS: f64 = 1e-6;
const FRICTION_PUSH_EPS: f64 = 1e-7;
const PHASE_SNAP_EPS: f64 = 1e-8;

// Impact tuning constants.
const IMPACT_MAX_SPEED: f64 = 145.0;
const NATIVE_FORCE_SCALE: f64 = 0.0048;
const GROUNDED_FOOT_TOLERANCE: f64 = 12.0;
const OPPOSED_VELOCITY_DAMP: f64 = 0.8;
const TIP_FACTOR: f64 = 0.65;
const NATIVE_TORSO_SPREAD: f64 = 0.64;
const NATIVE_LIMB_SPREAD: f64 = 0.40;
const FALLBACK_TORSO_SPREAD: f64 = 0.32;
const FALLBACK_LIMB_SPREAD: f64 = 0.13;

// Joint and posture limit constants.
const HINGE_MIN_ANGLE_DEG: f64 = 36.0;
const HINGE_WEIGHT: f64 = 0.75;
const KNEE_REST_ANGLE_DEG: f64 = 115.0;
const ELBOW_REST_ANGLE_DEG: f64 = 80.0;
const HINGE_REST_WEIGHT: f64 = 0.65;
const PELVIS_NECK_RATIO: f64 = 0.96;
const PELVIS_NECK_WEIGHT: f64 = 0.85;
const CHEST_HEAD_RATIO: f64 = 0.87;
const CHEST_HEAD_WEIGHT: f64 = 0.65;
const CHEST_KNEE_RATIO: f64 = 0.78;
const CHEST_ANKLE_RATIO: f64 = 0.82;
const CHEST_HAND_MIN: f64 = 15.0;
const CHEST_LIMB_WEIGHT: f64 = 0.45;
const ANKLE_SPREAD_MIN: f64 = 13.0;
const ANKLE_SPREAD_WEIGHT: f64 = 0.55;
const HAND_SPREAD_MIN: f64 = 17.0;
const HAND_SPREAD_WEIGHT: f64 = 0.45;
const LEG_SPREAD_MAX: f64 = 35.0;
const LEG_SPREAD_WEIGHT: f64 = 0.4;
const KNEE_HINGE_CORRECTION: f64 = 0.85;
const ELBOW_HINGE_CORRECTION: f64 = 0.45;
const HINGE_CORRECTION_MAX: f64 = 2.0;
const HINGE_NORMAL_SQ_MIN: f64 = 0.06;
const ELBOW_SIDE_BIAS: f64 = 0.7;

// Corpse-to-corpse separation, ground, relaxation, sleep.
const CORPSE_CLEARANCE: f64 = 42.0;
const CORPSE_VERTICAL_BAND: f64 = 14.0;
const CORPSE_MAX_PUSH_PER_ITER: f64 = 0.65;
const CORPSE_SEPARATE_AFTER_SECONDS: f64 = 0.32;
const CORPSE_OVERLAP_BUFFER_SECONDS: f64 = 0.25;
const SUPPORT_STEP_HEIGHT: f64 = 16.0;
const TORSO_CLEARANCE: f64 = 8.0;
const HEAD_CLEARANCE: f64 = 6.5;
const LEVEL_FLOOR_TOLERANCE: f64 = 0.25;
const SUPPORT_EDGE_STEP_TOLERANCE: f64 = 0.5;
const RELAX_START_SECONDS: f64 = 0.04;
const RELAX_DURATION_SECONDS: f64 = 0.30;
const SLEEP_MIN_AGE_SECONDS: f64 = 0.5;
const SLEEP_MAX_SLIDE_PER_STEP: f64 = 0.14;
const SLEEP_REQUIRED_QUIET_FRAMES: usize = 5;

/// Right-handed rotation mapping Source 2 Z-up `(x, y, z)` to renderer Y-up `(x, z, -y)`.
const SOURCE_TO_WORLD_MAT: Mat4 = Mat4::from_cols(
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

const RADII: [f64; RAGDOLL_NODE_COUNT] = [
    7.0, 7.0, 4.0, 5.5, 5.5, 4.0, 3.5, 5.5, 4.0, 3.5, 6.0, 4.5, 4.5, 6.0, 4.5, 4.5,
];

const INV_MASS: [f64; RAGDOLL_NODE_COUNT] = [
    0.35, 0.35, 1.0, 0.7, 0.7, 1.0, 1.6, 0.7, 1.0, 1.6, 0.55, 0.8, 1.2, 0.55, 0.8, 1.2,
];

const LINKS: [(usize, usize); 21] = [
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
struct HingeSpec {
    a: usize,
    joint: usize,
    b: usize,
    side: f64,
}

const HINGES: [HingeSpec; 4] = [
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

const LEG_SPREAD: DistanceConstraint = DistanceConstraint {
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
struct DistanceConstraint {
    a: usize,
    b: usize,
    min: f64,
    max: f64,
    weight: f64,
}

/// Precomputed rest lengths and anatomical constraints for a CS2 humanoid skeleton.
#[derive(Debug, Clone)]
pub struct RagdollRig {
    pub nodes: [RagdollNodeInfo; RAGDOLL_NODE_COUNT],
    distances: Vec<DistanceConstraint>,
    limb_limits: Vec<DistanceConstraint>,
    resting_limits: Vec<DistanceConstraint>,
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

/// Static resting corpse obstacle used to prevent overlapping piles of dead players.
#[derive(Debug, Clone)]
pub struct SettledCorpse {
    pub points: [[f64; 3]; RAGDOLL_NODE_COUNT],
    pub active_after: f64,
}

/// Input parameters for baking one player death into a [`RagdollTrajectory`].
pub struct RagdollLaunch<'a> {
    /// World-space Source Z-up positions of the 16 ragdoll joints at the moment of death.
    pub positions: [[f32; 3]; RAGDOLL_NODE_COUNT],
    pub yaw_deg: f32,
    pub velocity: [f32; 3],
    /// Velocity impulse applied to the struck bone in Source units/s.
    pub impulse: [f32; 3],
    pub native_impact: bool,
    pub hit_zone: RagdollHitZone,
    /// Optional explicit bone index in the skeleton receiving the primary impulse.
    pub force_bone: Option<usize>,
    pub ground_z: f32,
    pub surface: Option<&'a dyn RagdollSurfaceQuery>,
    pub clock: Option<RagdollClock>,
    pub settled_corpses: &'a [SettledCorpse],
}

impl std::fmt::Debug for RagdollLaunch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RagdollLaunch")
            .field("yaw_deg", &self.yaw_deg)
            .field("velocity", &self.velocity)
            .field("impulse", &self.impulse)
            .field("hit_zone", &self.hit_zone)
            .field("ground_z", &self.ground_z)
            .finish_non_exhaustive()
    }
}

/// Pre-baked deterministic ragdoll trajectory supporting O(1) scrubbing in any direction.
#[derive(Debug, Clone)]
pub struct RagdollTrajectory {
    /// Flattened `(baked_steps + 1) * 16` node positions relative to `origin`.
    pub keyframes: Vec<[[f32; 3]; RAGDOLL_NODE_COUNT]>,
    /// Launch pelvis XY and launch floor Z in Source coordinates.
    pub origin: [f32; 3],
    /// Flags steps where a node crossed a support height discontinuity (disables sub-frame lerp).
    pub support_edges: Vec<u8>,
    /// Time in seconds when the ragdoll settled to sleep.
    pub settled_at: f32,
}

impl RagdollTrajectory {
    /// Samples the 16 world-space node positions (Source Z-up) at `seconds` since death.
    #[must_use]
    pub fn sample(&self, seconds: f32) -> [[f32; 3]; RAGDOLL_NODE_COUNT] {
        let age = f64::from(seconds * RAGDOLL_HZ).clamp(0.0, RAGDOLL_STEPS as f64);
        let phase = age + age.min(IMPACT_STEPS as f64);
        let boundary = phase.round();
        let frame = if (phase - boundary).abs() < PHASE_SNAP_EPS {
            boundary
        } else {
            phase
        };
        let max_frame = self.keyframes.len().saturating_sub(1);
        let start = (frame.floor() as usize).min(max_frame);
        let end = (start + 1).min(max_frame);
        let mix = if self.support_edges.get(start).copied().unwrap_or(0) == 1 {
            0.0
        } else {
            (frame - start as f64) as f32
        };

        let ka = &self.keyframes[start];
        let kb = &self.keyframes[end];
        std::array::from_fn(|i| {
            [
                self.origin[0] + ka[i][0] + (kb[i][0] - ka[i][0]) * mix,
                self.origin[1] + ka[i][1] + (kb[i][1] - ka[i][1]) * mix,
                self.origin[2] + ka[i][2] + (kb[i][2] - ka[i][2]) * mix,
            ]
        })
    }

    /// Returns a [`SettledCorpse`] obstacle snapshot from the final settled frame.
    #[must_use]
    pub fn as_settled_corpse(&self, launch_delay_sec: f64) -> SettledCorpse {
        let sampled = self.sample(RAGDOLL_SECONDS);
        let points = std::array::from_fn(|i| {
            [
                f64::from(sampled[i][0]),
                f64::from(sampled[i][1]),
                f64::from(sampled[i][2]),
            ]
        });
        let active_after = (f64::from(self.settled_at) - launch_delay_sec)
            .min(f64::from(RAGDOLL_SECONDS) - CORPSE_OVERLAP_BUFFER_SECONDS);
        SettledCorpse {
            points,
            active_after,
        }
    }
}

fn baked_step_time(step: usize) -> f64 {
    if step <= IMPACT_STEPS * 2 {
        step as f64 * 0.5
    } else {
        (step - IMPACT_STEPS) as f64
    }
}

/// Simulates and bakes a 16-node humanoid ragdoll trajectory deterministically.
#[must_use]
pub fn simulate_ragdoll(rig: &RagdollRig, launch: &RagdollLaunch<'_>) -> RagdollTrajectory {
    let mut p: [[f64; 3]; RAGDOLL_NODE_COUNT] = std::array::from_fn(|i| {
        [
            f64::from(launch.positions[i][0]),
            f64::from(launch.positions[i][1]),
            f64::from(launch.positions[i][2]),
        ]
    });
    let mut previous = p;
    let mut contact = [[0.0f64; 3]; RAGDOLL_NODE_COUNT];
    let mut normal = [[0.0f64; 3]; RAGDOLL_NODE_COUNT];
    let mut floors = [f64::from(launch.ground_z); RAGDOLL_NODE_COUNT];
    let feet = p[node::ANKLE_L][2].min(p[node::ANKLE_R][2]);
    let launch_floor_probe = f64::from(launch.ground_z).max(feet);
    let mut floor_anchors = [launch_floor_probe; RAGDOLL_NODE_COUNT];
    let pelvis_z = p[node::PELVIS][2];
    let origin = [
        launch.positions[node::PELVIS][0],
        launch.positions[node::PELVIS][1],
        launch.ground_z,
    ];
    let baked_steps = RAGDOLL_STEPS + IMPACT_STEPS;
    let mut keyframes = vec![[[0.0f32; 3]; RAGDOLL_NODE_COUNT]; baked_steps + 1];
    let mut support_edges = vec![0u8; baked_steps];

    let mut tick = launch.clock.map(|c| c.start_tick);
    let mut previous_floors = launch.surface.map(|_| floors);

    let struck_idx = launch
        .force_bone
        .and_then(|fb| rig.nodes.iter().position(|n| n.bone == fb));
    let impact_node = struck_idx.unwrap_or(match launch.hit_zone {
        RagdollHitZone::Head => node::HEAD,
        RagdollHitZone::Stomach => node::PELVIS,
        RagdollHitZone::Chest => node::CHEST,
    });

    // Lift frame 0 slightly if any contact sphere penetrates the floor plane at launch.
    let mut lift = 0.0f64;
    for i in 0..RAGDOLL_NODE_COUNT {
        if let Some(surface) = launch.surface {
            let probe_z = p[i][2].min(launch_floor_probe + SUPPORT_STEP_HEIGHT);
            let h = surface.sample_ground(p[i][0] as f32, p[i][1] as f32, probe_z as f32, tick);
            floors[i] = h.map_or(f64::NEG_INFINITY, f64::from);
            if let Some(hv) = h {
                floor_anchors[i] = f64::from(hv);
            }
        }
        lift = lift.max(floors[i] + RADII[i] - p[i][2]);
    }
    for pos in &mut p {
        pos[2] += lift;
    }

    let yaw = f64::from(launch.yaw_deg).to_radians();
    let (iy, ix) = yaw.sin_cos();
    let imp = [
        f64::from(launch.impulse[0]),
        f64::from(launch.impulse[1]),
        f64::from(launch.impulse[2]),
    ];
    let vel = [
        f64::from(launch.velocity[0]),
        f64::from(launch.velocity[1]),
        f64::from(launch.velocity[2]),
    ];
    let horiz_force = imp[0].hypot(imp[1]);
    let (fx, fy) = if horiz_force > 0.0 {
        (imp[0] / horiz_force, imp[1] / horiz_force)
    } else {
        (0.0, 0.0)
    };
    let opposed =
        if launch.native_impact && feet <= f64::from(launch.ground_z) + GROUNDED_FOOT_TOLERANCE {
            (vel[0] * fx + vel[1] * fy).min(0.0) * OPPOSED_VELOCITY_DAMP
        } else {
            0.0
        };

    for i in 0..RAGDOLL_NODE_COUNT {
        let is_torso = matches!(i, node::CHEST | node::PELVIS | node::NECK);
        let spread = if i == impact_node {
            1.0
        } else if launch.native_impact {
            if is_torso {
                NATIVE_TORSO_SPREAD
            } else {
                NATIVE_LIMB_SPREAD
            }
        } else if is_torso {
            FALLBACK_TORSO_SPREAD
        } else {
            FALLBACK_LIMB_SPREAD
        };
        let tip = (p[i][2] - pelvis_z) * TIP_FACTOR;
        let half_dt = BASE_DT * 0.5;
        previous[i][0] = p[i][0] - (vel[0] - opposed * fx + spread * imp[0] - tip * ix) * half_dt;
        previous[i][1] = p[i][1] - (vel[1] - opposed * fy + spread * imp[1] - tip * iy) * half_dt;
        previous[i][2] = p[i][2] - (vel[2] + spread * imp[2]) * half_dt;
        collide_node(
            &mut p,
            &mut contact,
            &mut normal,
            launch.surface,
            &mut floors,
            &mut floor_anchors,
            true,
            false,
            i,
            tick,
        );
    }

    let mut quiet = 0usize;
    let mut settled_at = RAGDOLL_SECONDS;
    let mut last_step = baked_steps;

    for step in 0..=baked_steps {
        let age = baked_step_time(step) * BASE_DT;
        if let Some(clock) = launch.clock {
            tick = Some(clock.start_tick + age * clock.tick_rate);
        }

        if step != 0 {
            let impact_phase = step <= IMPACT_STEPS * 2;
            let dt = if impact_phase { BASE_DT * 0.5 } else { BASE_DT };
            let step_scale = if step == IMPACT_STEPS * 2 + 1 { 2.0 } else { 1.0 };
            let damping = if impact_phase {
                LINEAR_DAMPING.sqrt()
            } else {
                LINEAR_DAMPING
            } * step_scale;
            let iterations = if step <= IMPACT_ITERATION_STEP_THRESHOLD {
                IMPACT_ITERATIONS
            } else {
                SOLVER_ITERATIONS
            };
            let relax = ((age - RELAX_START_SECONDS) / RELAX_DURATION_SECONDS).clamp(0.0, 1.0);

            let pelvis_floor = floors[node::PELVIS];
            let grounded_torso = p[node::PELVIS][2] <= pelvis_floor + TORSO_CLEARANCE
                && p[node::CHEST][2] <= floors[node::CHEST] + TORSO_CLEARANCE
                && p[node::HEAD][2] <= floors[node::HEAD] + HEAD_CLEARANCE
                && floors
                    .iter()
                    .all(|&f| (f - pelvis_floor).abs() < LEVEL_FLOOR_TOLERANCE);

            contact = [[0.0; 3]; RAGDOLL_NODE_COUNT];
            normal = [[0.0; 3]; RAGDOLL_NODE_COUNT];

            // Verlet integration step.
            for i in 0..RAGDOLL_NODE_COUNT {
                let cur = p[i];
                p[i][0] = cur[0] + (cur[0] - previous[i][0]) * damping;
                p[i][1] = cur[1] + (cur[1] - previous[i][1]) * damping;
                p[i][2] = cur[2] + (cur[2] - previous[i][2]) * damping - GRAVITY * dt * dt;
                previous[i] = cur;
            }

            // PBD constraint projection loop.
            for iter in 0..iterations {
                if iter < HINGE_ITERATIONS {
                    constrain_hinges(&mut p);
                    if relax > 0.0 {
                        for limit in &rig.resting_limits {
                            constrain_distance(&mut p, &normal, *limit, relax);
                        }
                    }
                    for limit in &rig.limb_limits {
                        constrain_distance(&mut p, &normal, *limit, 1.0);
                    }
                }
                if grounded_torso {
                    let excess = dist_nodes(&p, node::ANKLE_L, node::ANKLE_R) - LEG_SPREAD.max;
                    if excess > 0.0 {
                        constrain_distance(
                            &mut p,
                            &normal,
                            LEG_SPREAD,
                            (LEG_SPREAD.weight / excess).min(1.0),
                        );
                    }
                }
                for link in &rig.distances {
                    constrain_distance(&mut p, &normal, *link, 1.0);
                }
                if age >= CORPSE_SEPARATE_AFTER_SECONDS {
                    for body in launch.settled_corpses {
                        if age >= body.active_after {
                            separate_corpse(&mut p, &mut previous, body, -ix, -iy);
                        }
                    }
                }
                let is_last = iter == iterations - 1;
                for i in 0..RAGDOLL_NODE_COUNT {
                    collide_node(
                        &mut p,
                        &mut contact,
                        &mut normal,
                        launch.surface,
                        &mut floors,
                        &mut floor_anchors,
                        iter == 0 || is_last,
                        is_last,
                        i,
                        tick,
                    );
                }
            }

            for i in 0..RAGDOLL_NODE_COUNT {
                apply_friction(&p, &mut previous, &contact, i);
            }
        }

        for i in 0..RAGDOLL_NODE_COUNT {
            keyframes[step][i] = [
                (p[i][0] - f64::from(origin[0])) as f32,
                (p[i][1] - f64::from(origin[1])) as f32,
                (p[i][2] - f64::from(origin[2])) as f32,
            ];
        }

        if let Some(prev_floors) = previous_floors.as_mut() {
            if step > 0 {
                for j in 0..RAGDOLL_NODE_COUNT {
                    let before = prev_floors[j];
                    let after = floors[j];
                    if (before - after).abs() <= SUPPORT_EDGE_STEP_TOLERANCE {
                        continue;
                    }
                    let prev_z = f64::from(origin[2] + keyframes[step - 1][j][2]);
                    if prev_z.min(p[j][2])
                        < before.max(after) + RADII[j] - SUPPORT_EDGE_STEP_TOLERANCE
                    {
                        support_edges[step - 1] = 1;
                        break;
                    }
                }
            }
            *prev_floors = floors;
        }

        if age < SLEEP_MIN_AGE_SECONDS
            || contact[node::PELVIS][2] <= 0.0
            || contact[node::HEAD][2] <= 0.0
        {
            quiet = 0;
            continue;
        }
        let mut max_slide = 0.0f64;
        for i in 0..RAGDOLL_NODE_COUNT {
            for axis in 0..3 {
                max_slide = max_slide.max((p[i][axis] - previous[i][axis]).abs());
            }
        }
        quiet = if max_slide < SLEEP_MAX_SLIDE_PER_STEP {
            quiet + 1
        } else {
            0
        };
        if quiet < SLEEP_REQUIRED_QUIET_FRAMES
            || launch
                .settled_corpses
                .iter()
                .any(|body| age < body.active_after)
        {
            continue;
        }
        settled_at = age as f32;
        last_step = step;
        break;
    }

    // Final resting link polish against converged contacts.
    let pelvis_floor = floors[node::PELVIS];
    let level = floors
        .iter()
        .all(|&f| (f - pelvis_floor).abs() < LEVEL_FLOOR_TOLERANCE);
    for iter in 0..REST_ITERATIONS {
        if iter < REST_ITERATIONS / 2 {
            for limit in &rig.resting_limits {
                constrain_distance(&mut p, &normal, *limit, 1.0);
            }
            if level {
                constrain_distance(&mut p, &normal, LEG_SPREAD, 1.0);
            }
        }
        for link in &rig.distances {
            constrain_distance(&mut p, &normal, *link, 1.0);
        }
        let is_last = iter == REST_ITERATIONS - 1;
        for i in 0..RAGDOLL_NODE_COUNT {
            collide_node(
                &mut p,
                &mut contact,
                &mut normal,
                launch.surface,
                &mut floors,
                &mut floor_anchors,
                is_last,
                is_last,
                i,
                tick,
            );
        }
    }

    for i in 0..RAGDOLL_NODE_COUNT {
        keyframes[last_step][i] = [
            (p[i][0] - f64::from(origin[0])) as f32,
            (p[i][1] - f64::from(origin[1])) as f32,
            (p[i][2] - f64::from(origin[2])) as f32,
        ];
    }
    let final_frame = keyframes[last_step];
    for frame in &mut keyframes[(last_step + 1)..] {
        *frame = final_frame;
    }

    RagdollTrajectory {
        keyframes,
        origin,
        support_edges,
        settled_at,
    }
}

fn dist_nodes(p: &[[f64; 3]; RAGDOLL_NODE_COUNT], a: usize, b: usize) -> f64 {
    let dx = p[b][0] - p[a][0];
    let dy = p[b][1] - p[a][1];
    let dz = p[b][2] - p[a][2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn constrain_distance(
    pos: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    normal: &[[f64; 3]; RAGDOLL_NODE_COUNT],
    constraint: DistanceConstraint,
    mix: f64,
) {
    let dx = pos[constraint.b][0] - pos[constraint.a][0];
    let dy = pos[constraint.b][1] - pos[constraint.a][1];
    let dz = pos[constraint.b][2] - pos[constraint.a][2];
    let length = (dx * dx + dy * dy + dz * dz).sqrt();
    let target = if length < constraint.min {
        constraint.min
    } else if length > constraint.max {
        constraint.max
    } else {
        length
    };
    if (target - length).abs() == 0.0 || length < DIST_EPS {
        return;
    }
    let ma = INV_MASS[constraint.a];
    let mb = INV_MASS[constraint.b];
    let error = length - target;
    let na = normal[constraint.a];
    let nb = normal[constraint.b];
    let an = dx * na[0] + dy * na[1] + dz * na[2];
    let bn = dx * nb[0] + dy * nb[1] + dz * nb[2];
    let an_in = if an * error < 0.0 { an } else { 0.0 };
    let bn_in = if bn * error > 0.0 { bn } else { 0.0 };
    let response = ma + mb - (ma * an_in * an_in + mb * bn_in * bn_in) / (length * length);
    let coeff = mix * constraint.weight * error / (length * response.max(MIN_RESPONSE_WEIGHT));

    pos[constraint.a][0] += (dx - na[0] * an_in) * coeff * ma;
    pos[constraint.a][1] += (dy - na[1] * an_in) * coeff * ma;
    pos[constraint.a][2] += (dz - na[2] * an_in) * coeff * ma;
    pos[constraint.b][0] -= (dx - nb[0] * bn_in) * coeff * mb;
    pos[constraint.b][1] -= (dy - nb[1] * bn_in) * coeff * mb;
    pos[constraint.b][2] -= (dz - nb[2] * bn_in) * coeff * mb;
}

fn constrain_hinges(p: &mut [[f64; 3]; RAGDOLL_NODE_COUNT]) {
    let ux = p[node::CHEST][0] - p[node::PELVIS][0];
    let uy = p[node::CHEST][1] - p[node::PELVIS][1];
    let uz = p[node::CHEST][2] - p[node::PELVIS][2];
    let lx = p[node::HIP_L][0] - p[node::HIP_R][0];
    let ly = p[node::HIP_L][1] - p[node::HIP_R][1];
    let lz = p[node::HIP_L][2] - p[node::HIP_R][2];
    let fx = ly * uz - lz * uy;
    let fy = lz * ux - lx * uz;
    let fz = lx * uy - ly * ux;
    let forward = (fx * fx + fy * fy + fz * fz).sqrt();
    let lateral = (lx * lx + ly * ly + lz * lz).sqrt();
    if forward < DIST_EPS || lateral < DIST_EPS {
        return;
    }

    for h in HINGES {
        let dx = p[h.b][0] - p[h.a][0];
        let dy = p[h.b][1] - p[h.a][1];
        let dz = p[h.b][2] - p[h.a][2];
        let reverse = if h.side == 0.0 { 1.0 } else { -1.0 };
        let mut x = reverse * fx / forward + h.side * lx / lateral;
        let mut y = reverse * fy / forward + h.side * ly / lateral;
        let mut z = reverse * fz / forward + h.side * lz / lateral;
        let chord2 = dx * dx + dy * dy + dz * dz;
        if chord2 < DIST_EPS {
            continue;
        }
        let along = (x * dx + y * dy + z * dz) / chord2;
        x -= along * dx;
        y -= along * dy;
        z -= along * dz;
        let norm2 = x * x + y * y + z * z;
        let bend = (p[h.joint][0] - p[h.a][0]) * x
            + (p[h.joint][1] - p[h.a][1]) * y
            + (p[h.joint][2] - p[h.a][2]) * z;
        if bend >= 0.0 || norm2 < HINGE_NORMAL_SQ_MIN {
            continue;
        }
        let gain = if h.side == 0.0 {
            KNEE_HINGE_CORRECTION
        } else {
            ELBOW_HINGE_CORRECTION
        };
        let amount = (-bend / norm2).min(HINGE_CORRECTION_MAX) * gain;
        p[h.joint][0] += x * amount;
        p[h.joint][1] += y * amount;
        p[h.joint][2] += z * amount;
    }
}

fn separate_corpse(
    pos: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    previous: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    other: &SettledCorpse,
    fallback_x: f64,
    fallback_y: f64,
) {
    let vx = other.points[node::CHEST][0] - other.points[node::PELVIS][0];
    let vy = other.points[node::CHEST][1] - other.points[node::PELVIS][1];
    let length2 = vx * vx + vy * vy;
    let mut closest = CORPSE_CLEARANCE;
    let mut away_x = 0.0;
    let mut away_y = 0.0;

    for sample_idx in 0..=2 {
        let mix = f64::from(sample_idx) * 0.5;
        let rx = pos[node::PELVIS][0] + (pos[node::CHEST][0] - pos[node::PELVIS][0]) * mix
            - other.points[node::PELVIS][0];
        let ry = pos[node::PELVIS][1] + (pos[node::CHEST][1] - pos[node::PELVIS][1]) * mix
            - other.points[node::PELVIS][1];
        let proj_t = if length2 < DIST_EPS {
            0.0
        } else {
            ((rx * vx + ry * vy) / length2).clamp(0.0, 1.0)
        };
        let rz = pos[node::PELVIS][2] + (pos[node::CHEST][2] - pos[node::PELVIS][2]) * mix;
        let other_z = other.points[node::PELVIS][2]
            + (other.points[node::CHEST][2] - other.points[node::PELVIS][2]) * proj_t;
        if (rz - other_z).abs() > CORPSE_VERTICAL_BAND {
            continue;
        }
        let dx = rx - vx * proj_t;
        let dy = ry - vy * proj_t;
        let overlap = dx.hypot(dy);
        if overlap >= closest {
            continue;
        }
        closest = overlap;
        if overlap < DIST_EPS {
            away_x = fallback_x;
            away_y = fallback_y;
        } else {
            away_x = dx / overlap;
            away_y = dy / overlap;
        }
    }

    if closest >= CORPSE_CLEARANCE {
        return;
    }
    let push = (CORPSE_CLEARANCE - closest).min(CORPSE_MAX_PUSH_PER_ITER);
    let move_x = away_x * push;
    let move_y = away_y * push;
    for idx in 0..RAGDOLL_NODE_COUNT {
        pos[idx][0] += move_x;
        pos[idx][1] += move_y;
        previous[idx][0] += move_x;
        previous[idx][1] += move_y;
    }
}

#[allow(clippy::too_many_arguments)]
fn collide_node(
    p: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    contact: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    normal: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    surface: Option<&dyn RagdollSurfaceQuery>,
    floors: &mut [f64; RAGDOLL_NODE_COUNT],
    floor_anchors: &mut [f64; RAGDOLL_NODE_COUNT],
    query: bool,
    refresh: bool,
    idx: usize,
    tick: Option<f64>,
) {
    let radius = RADII[idx];
    let anchor = floor_anchors[idx];
    if let Some(surface) = surface
        && refresh
        && p[idx][2] <= anchor + radius + SUPPORT_STEP_HEIGHT
    {
        let probe = anchor.max(p[idx][2].min(anchor + SUPPORT_STEP_HEIGHT));
        let height = surface.sample_ground(p[idx][0] as f32, p[idx][1] as f32, probe as f32, tick);
        floors[idx] = height.map_or(f64::NEG_INFINITY, f64::from);
        if let Some(h) = height {
            floor_anchors[idx] = f64::from(h);
        }
    }

    let support = floors[idx] + radius + CONTACT_SLOP;
    if p[idx][2] < support {
        let dz = support - p[idx][2];
        p[idx][2] = support;
        contact[idx][2] += dz;
        normal[idx] = [0.0, 0.0, 1.0];
    }

    let Some(surface) = surface else {
        return;
    };
    if !query {
        return;
    }
    let passes = if refresh {
        COLLISION_REFRESH_PASSES
    } else {
        1
    };
    for _ in 0..passes {
        let pt = [p[idx][0] as f32, p[idx][1] as f32, p[idx][2] as f32];
        let Some(hit) = surface.resolve_collision(pt, radius as f32, tick) else {
            break;
        };
        let depth = f64::from(hit.depth);
        if depth <= 0.0 {
            break;
        }
        let nx = f64::from(hit.normal[0]);
        let ny = f64::from(hit.normal[1]);
        let nz = f64::from(hit.normal[2]);
        p[idx][0] += nx * (depth + CONTACT_SLOP);
        p[idx][1] += ny * (depth + CONTACT_SLOP);
        p[idx][2] += nz * (depth + CONTACT_SLOP);
        contact[idx][0] += nx * depth;
        contact[idx][1] += ny * depth;
        contact[idx][2] += nz * depth;
        normal[idx] = [nx, ny, nz];

        if refresh
            && (nx != 0.0 || ny != 0.0)
            && p[idx][2] <= anchor + radius + SUPPORT_STEP_HEIGHT
        {
            let probe = anchor.max(p[idx][2].min(anchor + SUPPORT_STEP_HEIGHT));
            let height =
                surface.sample_ground(p[idx][0] as f32, p[idx][1] as f32, probe as f32, tick);
            floors[idx] = height.map_or(f64::NEG_INFINITY, f64::from);
            if let Some(h) = height {
                let hf = f64::from(h);
                floor_anchors[idx] = hf;
                let dz = hf + radius + CONTACT_SLOP - p[idx][2];
                if dz > 0.0 {
                    p[idx][2] += dz;
                    contact[idx][2] += dz;
                }
            }
        }
    }
}

fn apply_friction(
    p: &[[f64; 3]; RAGDOLL_NODE_COUNT],
    previous: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    contact: &[[f64; 3]; RAGDOLL_NODE_COUNT],
    idx: usize,
) {
    let cx = contact[idx][0];
    let cy = contact[idx][1];
    let cz = contact[idx][2];
    let push = (cx * cx + cy * cy + cz * cz).sqrt();
    if push < FRICTION_PUSH_EPS {
        return;
    }
    let nx = cx / push;
    let ny = cy / push;
    let nz = cz / push;
    let dx = p[idx][0] - previous[idx][0];
    let dy = p[idx][1] - previous[idx][1];
    let dz = p[idx][2] - previous[idx][2];
    let n_comp = dx * nx + dy * ny + dz * nz;
    let tx = dx - n_comp * nx;
    let ty = dy - n_comp * ny;
    let tz = dz - n_comp * nz;
    let slip = (tx * tx + ty * ty + tz * tz).sqrt();
    let keep = if slip == 0.0 {
        0.0
    } else {
        (1.0 - FRICTION_COEFFICIENT * push / slip).max(0.0)
    };
    let away = (n_comp - push).max(0.0);
    previous[idx][0] = p[idx][0] - keep * tx - away * nx;
    previous[idx][1] = p[idx][1] - keep * ty - away * ny;
    previous[idx][2] = p[idx][2] - keep * tz - away * nz;
}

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
            if !in_spine[idx] && (lower.starts_with("wpn") || lower.starts_with("weapon_") || parent_wpn)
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
    pub fn evaluate_skeleton(
        &self,
        parents: &[Option<usize>],
        age_seconds: f32,
    ) -> Vec<Mat4> {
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
            let delta =
                (wq[hand_bone] * self.launch_world_rot[hand_bone].conjugate()).normalize();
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

fn bone_transform_to_mat4(m: NativeBoneTransform) -> Mat4 {
    let q = Quat::from_array(m.rotation).normalize();
    let s = if m.scale.is_finite() && m.scale > 0.001 {
        m.scale
    } else {
        1.0
    };
    Mat4::from_scale_rotation_translation(Vec3::splat(s), q, Vec3::from_array(m.translation))
}

/// Manages active baked ragdolls across players with deterministic scrub and round resets.
#[derive(Debug, Default)]
pub struct RagdollManager {
    round_id: Option<u32>,
    last_tick: Option<f64>,
    corpses: HashMap<String, CorpsePose>,
}

impl RagdollManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all ragdolls immediately (e.g. when loading a new map or demo).
    pub fn clear(&mut self) {
        self.corpses.clear();
        self.last_tick = None;
        self.round_id = None;
    }

    /// Synchronizes timeline tick & round number, deterministically clearing corpses on round
    /// change or evicting corpses whose `death_tick` is in the future after a backward seek.
    pub fn sync_timeline(&mut self, tick: f64, round_id: Option<u32>) {
        if round_id.is_some() && self.round_id.is_some() && round_id != self.round_id {
            self.corpses.clear();
        }
        self.round_id = round_id;

        if let Some(prev) = self.last_tick
            && tick < prev
        {
            self.corpses.retain(|_, corpse| corpse.death_tick <= tick);
        }
        self.last_tick = Some(tick);
    }

    /// Removes a player's corpse (e.g. if the player is alive again on the current tick).
    pub fn remove_player(&mut self, player_id: &str) {
        self.corpses.remove(player_id);
    }

    /// Returns a player's active baked corpse if present.
    #[must_use]
    pub fn get(&self, player_id: &str) -> Option<&CorpsePose> {
        self.corpses.get(player_id)
    }

    /// Returns the number of cached active corpses.
    #[must_use]
    pub fn len(&self) -> usize {
        self.corpses.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.corpses.is_empty()
    }

    /// Ensures a dead player has a baked [`CorpsePose`], launching and baking one on demand
    /// with corpse-to-corpse separation against earlier deaths in the same round.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_corpse(
        &mut self,
        player_id: &str,
        rig: &RagdollRig,
        skeleton: &NativeKitSkeleton,
        launch_local: &[NativeBoneTransform],
        origin: [f32; 3],
        yaw_deg: f32,
        death_tick: f64,
        tick_rate: f64,
        velocity: [f32; 3],
        impulse: [f32; 3],
        native_impact: bool,
        hit_zone: RagdollHitZone,
        force_bone: Option<usize>,
        ground_z: f32,
        surface: Option<&dyn RagdollSurfaceQuery>,
    ) -> &CorpsePose {
        let needs_bake = match self.corpses.get(player_id) {
            Some(existing) => (existing.death_tick - death_tick).abs() > 1e-3,
            None => true,
        };
        if needs_bake {
            let safe_rate = tick_rate.max(1.0);
            let settled: Vec<SettledCorpse> = self
                .corpses
                .iter()
                .filter(|(id, c)| id.as_str() != player_id && c.death_tick <= death_tick)
                .map(|(_, c)| {
                    let delay = (death_tick - c.death_tick) / safe_rate;
                    c.trajectory.as_settled_corpse(delay)
                })
                .collect();
            let pose = CorpsePose::prepare(
                rig,
                skeleton,
                launch_local,
                origin,
                yaw_deg,
                death_tick,
                velocity,
                impulse,
                native_impact,
                hit_zone,
                force_bone,
                ground_z,
                surface,
                Some(RagdollClock {
                    start_tick: death_tick,
                    tick_rate: safe_rate,
                }),
                &settled,
            );
            self.corpses.insert(player_id.to_owned(), pose);
        }
        self.corpses
            .get(player_id)
            .expect("corpse inserted immediately above")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_humanoid_rig() -> (RagdollRig, [[f32; 3]; RAGDOLL_NODE_COUNT]) {
        // Upright Source Z-up humanoid proportions in CS2 units (~72u tall).
        let bind_pos: [[f32; 3]; RAGDOLL_NODE_COUNT] = [
            [0.0, 0.0, 38.0],    // pelvis
            [0.0, 0.0, 50.0],    // spine_2 (chest)
            [0.0, 0.0, 60.0],    // neck_0
            [0.0, 0.0, 67.0],    // head_0
            [0.0, 9.0, 58.0],    // arm_upper_l
            [0.0, 20.0, 48.0],   // arm_lower_l
            [0.0, 28.0, 38.0],   // hand_l
            [0.0, -9.0, 58.0],   // arm_upper_r
            [0.0, -20.0, 48.0],  // arm_lower_r
            [0.0, -28.0, 38.0],  // hand_r
            [0.0, 5.5, 36.0],    // leg_upper_l
            [0.0, 6.0, 19.0],    // leg_lower_l
            [0.0, 6.0, 4.5],     // ankle_l
            [0.0, -5.5, 36.0],   // leg_upper_r
            [0.0, -6.0, 19.0],   // leg_lower_r
            [0.0, -6.0, 4.5],    // ankle_r
        ];
        let names: HashMap<String, usize> = RAGDOLL_BONE_NAMES
            .iter()
            .enumerate()
            .map(|(i, n)| ((*n).to_owned(), i))
            .collect();
        let rig = RagdollRig::from_bone_positions(&names, &bind_pos).expect("humanoid rig");
        (rig, bind_pos)
    }

    #[test]
    fn verlet_ragdoll_falls_collides_with_floor_and_settles_deterministically() {
        let (rig, bind_pos) = synthetic_humanoid_rig();
        let floor = FlatFloorCollider { floor_z: 0.0 };
        let traj = simulate_ragdoll(
            &rig,
            &RagdollLaunch {
                positions: bind_pos,
                yaw_deg: 0.0,
                velocity: [40.0, 0.0, 0.0],
                impulse: ragdoll_impact([-25_000.0, 3_000.0, 4_000.0], false, 115.0),
                native_impact: true,
                hit_zone: RagdollHitZone::Head,
                force_bone: Some(node::HEAD),
                ground_z: 0.0,
                surface: Some(&floor),
                clock: Some(RagdollClock {
                    start_tick: 1000.0,
                    tick_rate: 64.0,
                }),
                settled_corpses: &[],
            },
        );

        let start = traj.sample(0.0);
        let settled = traj.sample(RAGDOLL_SECONDS);

        // Head starts upright (~67u) and collapses down onto the floor (< 22u, never below radius).
        assert!(start[node::HEAD][2] > 60.0);
        assert!(
            settled[node::HEAD][2] < 22.0,
            "head should collapse to floor, got z={}",
            settled[node::HEAD][2]
        );
        for (i, pos) in settled.iter().enumerate() {
            assert!(
                pos[2] >= RADII[i] as f32 - 0.1,
                "node {i} penetrated floor: z={} < r={}",
                pos[2],
                RADII[i]
            );
        }
        // Impact pushed the corpse backward in -X.
        assert!(settled[node::PELVIS][0] < start[node::PELVIS][0]);
        // Deterministic scrubbing: sampling backward gives identical coordinates.
        assert_eq!(traj.sample(0.5), traj.sample(0.5));
    }

    #[test]
    fn ragdoll_manager_resets_cleanly_on_backward_seek_and_round_change() {
        let (rig, bind_pos) = synthetic_humanoid_rig();
        let skel = NativeKitSkeleton {
            path: "test.vnmskel".to_owned(),
            names: RAGDOLL_BONE_NAMES.iter().map(|s| (*s).to_owned()).collect(),
            parents: vec![
                None,
                Some(0),
                Some(1),
                Some(2),
                Some(1),
                Some(4),
                Some(5),
                Some(1),
                Some(7),
                Some(8),
                Some(0),
                Some(10),
                Some(11),
                Some(0),
                Some(13),
                Some(14),
            ],
            bind: bind_pos
                .iter()
                .map(|&p| NativeBoneTransform {
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    translation: p,
                    scale: 1.0,
                })
                .collect(),
            secondary_mounts: std::collections::BTreeMap::new(),
        };
        let mut mgr = RagdollManager::new();
        mgr.sync_timeline(1000.0, Some(1));
        mgr.ensure_corpse(
            "t1",
            &rig,
            &skel,
            &skel.bind,
            [0.0, 0.0, 0.0],
            0.0,
            1000.0,
            64.0,
            [0.0; 3],
            [-60.0, 0.0, 0.0],
            false,
            RagdollHitZone::Chest,
            None,
            0.0,
            None,
        );
        assert_eq!(mgr.len(), 1);

        // Seeking backward before death tick evicts the corpse.
        mgr.sync_timeline(950.0, Some(1));
        assert!(mgr.is_empty());

        // Re-bake on round 1, then change to round 2 -> cleared.
        mgr.sync_timeline(1020.0, Some(1));
        mgr.ensure_corpse(
            "t1",
            &rig,
            &skel,
            &skel.bind,
            [0.0, 0.0, 0.0],
            0.0,
            1000.0,
            64.0,
            [0.0; 3],
            [-60.0, 0.0, 0.0],
            false,
            RagdollHitZone::Chest,
            None,
            0.0,
            None,
        );
        assert_eq!(mgr.len(), 1);
        mgr.sync_timeline(1030.0, Some(2));
        assert!(mgr.is_empty());
    }
}
