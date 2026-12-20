//! Source-space shapes, mass, and articulation frames for a skeletal ragdoll.

use glam::{Quat, Vec3};
use rapier3d::prelude::{ColliderBuilder, Vector};
use vibe_cs_source_assets::{NativeRagdollDynamics, NativeRagdollJointKind, NativeRagdollPhysics};

use super::{
    RAGDOLL_NODE_COUNT, RagdollBodyPose, RagdollRig,
    node::{
        ANKLE_L, ANKLE_R, CHEST, ELBOW_L, ELBOW_R, HAND_L, HAND_R, HEAD, HIP_L, HIP_R, KNEE_L,
        KNEE_R, NECK, PELVIS, SHOULDER_L, SHOULDER_R,
    },
};

/// A convex collider in the owning bone's local coordinates, in Source units.
#[derive(Debug, Clone)]
pub enum RagdollShape {
    Capsule { start: Vec3, end: Vec3, radius: f32 },
    Sphere { center: Vec3, radius: f32 },
    ConvexHull { vertices: Vec<Vec3> },
}

impl RagdollShape {
    pub(super) fn collider(&self) -> Option<ColliderBuilder> {
        match self {
            &Self::Capsule { start, end, radius }
                if valid_radius(radius) && start.is_finite() && end.is_finite() =>
            {
                Some(if start.distance_squared(end) <= f32::EPSILON {
                    ColliderBuilder::ball(radius).translation(Vector::from_array(start.to_array()))
                } else {
                    ColliderBuilder::capsule_from_endpoints(
                        Vector::from_array(start.to_array()),
                        Vector::from_array(end.to_array()),
                        radius,
                    )
                })
            }
            &Self::Sphere { center, radius } if valid_radius(radius) && center.is_finite() => Some(
                ColliderBuilder::ball(radius).translation(Vector::from_array(center.to_array())),
            ),
            Self::ConvexHull { vertices } if vertices.iter().all(|p| p.is_finite()) => {
                let points: Vec<_> = vertices
                    .iter()
                    .map(|v| Vector::from_array(v.to_array()))
                    .collect();
                ColliderBuilder::convex_hull(&points)
            }
            _ => None,
        }
    }
}

fn valid_radius(radius: f32) -> bool {
    radius.is_finite() && radius > 0.0
}

#[derive(Debug, Clone)]
pub struct RagdollBodySpec {
    /// Index in the kit skeleton. The rigid body origin and axes follow this bone.
    pub bone: usize,
    /// Total mass in kilograms, distributed over the shapes by volume.
    pub mass: f32,
    /// Material and mass properties from the agent's Rubikon aggregate.
    pub dynamics: Option<NativeRagdollDynamics>,
    pub shapes: Vec<RagdollShape>,
}

/// Joint frame expressed in the local space of the parent or child body.
#[derive(Debug, Clone, Copy)]
pub struct RagdollJointFrame {
    pub anchor: Vec3,
    pub rotation: Quat,
}

/// Ranges in radians, about the axes of the joint frames.
#[derive(Debug, Clone, Copy)]
pub enum RagdollJointLimits {
    /// Revolute joint around frame X. An absent range permits free rotation around X.
    Hinge { angle: Option<[f32; 2]> },
    /// Independently limited twist around X and swing around Y and Z.
    SwingTwist {
        twist: [f32; 2],
        swing_y: [f32; 2],
        swing_z: [f32; 2],
    },
    /// Spherical joint with optional conical swing and X-axis twist limits.
    Cone {
        swing: Option<[f32; 2]>,
        twist: Option<[f32; 2]>,
    },
}

impl RagdollJointLimits {
    fn is_valid(self) -> bool {
        let range = |[min, max]: [f32; 2]| min.is_finite() && max.is_finite() && min <= max;
        match self {
            Self::Hinge { angle } => angle.is_none_or(range),
            Self::SwingTwist {
                twist,
                swing_y,
                swing_z,
            } => range(twist) && range(swing_y) && range(swing_z),
            Self::Cone { swing, twist } => swing.is_none_or(range) && twist.is_none_or(range),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RagdollJointSpec {
    /// Indices into the physics spec's bodies.
    pub parent: usize,
    pub child: usize,
    pub parent_frame: RagdollJointFrame,
    pub child_frame: RagdollJointFrame,
    pub limits: RagdollJointLimits,
    /// Authored Rubikon resistance to relative motion about the joint.
    pub friction: f32,
}

/// Authored or anatomical rigid bodies and joints for one skeleton.
#[derive(Debug, Clone)]
pub struct RagdollPhysicsSpec {
    pub bodies: Vec<RagdollBodySpec>,
    pub joints: Vec<RagdollJointSpec>,
    /// Additional noncolliding pairs, indexed into bodies. Joint neighbors are always excluded.
    pub disabled_collision_pairs: Vec<[usize; 2]>,
}

const PARENTS: [usize; RAGDOLL_NODE_COUNT - 1] = [
    PELVIS, CHEST, NECK, CHEST, SHOULDER_L, ELBOW_L, CHEST, SHOULDER_R, ELBOW_R, PELVIS, HIP_L,
    KNEE_L, PELVIS, HIP_R, KNEE_R,
];

impl RagdollPhysicsSpec {
    /// Re-expresses Valve's body-local colliders and joint frames in the kit bone spaces.
    /// Preserves Valve part order so joints and collision pairs keep their authored indices.
    #[must_use]
    pub fn from_native(native: &NativeRagdollPhysics, rig: &RagdollRig) -> Option<Self> {
        let mut bodies = Vec::with_capacity(native.bodies.len());
        let mut body_to_bone = Vec::with_capacity(native.bodies.len());
        for part in &native.bodies {
            let bone = rig
                .nodes
                .iter()
                .find(|node| node.name.eq_ignore_ascii_case(&part.bone_name))?
                .bone;
            let bind = rig.bind[bone];
            let rotation = Quat::from_array(part.bind_rotation);
            if !rotation.is_normalized() || !bind.rotation.is_normalized() {
                return None;
            }
            let inverse = bind.rotation.conjugate();
            let frame = RagdollBodyPose {
                position: inverse * (Vec3::from_array(part.bind_translation) - bind.position),
                rotation: (inverse * rotation).normalize(),
            };
            let point = |p| frame.position + frame.rotation * Vec3::from_array(p);
            let capsules = part.capsules.iter().map(|shape| RagdollShape::Capsule {
                start: point(shape.start),
                end: point(shape.end),
                radius: shape.radius,
            });
            let spheres = part.spheres.iter().map(|shape| RagdollShape::Sphere {
                center: point(shape.center),
                radius: shape.radius,
            });
            let hulls = part
                .hull_points
                .iter()
                .map(|hull| RagdollShape::ConvexHull {
                    vertices: hull.iter().copied().map(point).collect(),
                });
            bodies.push(RagdollBodySpec {
                bone,
                mass: part.mass,
                dynamics: Some(part.dynamics),
                shapes: capsules.chain(spheres).chain(hulls).collect(),
            });
            body_to_bone.push(frame);
        }

        // Source 2's twist / revolute axis is frame Z. Rapier measures both
        // about X. Rebase both ends together, preserving the bind angle and
        // limit signs. Without this the knees twist along the shins.
        let rapier_to_source = Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2);
        let local_frame = |body, pos, rot| {
            let frame: &RagdollBodyPose = body_to_bone.get(body)?;
            let rotation = Quat::from_array(rot);
            rotation.is_normalized().then(|| RagdollJointFrame {
                anchor: frame.position + frame.rotation * Vec3::from_array(pos),
                rotation: (frame.rotation * rotation * rapier_to_source).normalize(),
            })
        };
        let joints = native.joints.iter().map(|joint| {
            let parent = usize::from(joint.parent_body);
            let child = usize::from(joint.child_body);
            let limits = match joint.kind {
                NativeRagdollJointKind::Revolute => RagdollJointLimits::Hinge {
                    angle: joint.twist_limit_rad,
                },
                NativeRagdollJointKind::Spherical | NativeRagdollJointKind::Conical => {
                    RagdollJointLimits::Cone {
                        swing: joint.swing_limit_rad,
                        twist: joint.twist_limit_rad,
                    }
                }
            };
            Some(RagdollJointSpec {
                parent,
                child,
                parent_frame: local_frame(parent, joint.parent_frame_pos, joint.parent_frame_rot)?,
                child_frame: local_frame(child, joint.child_frame_pos, joint.child_frame_rot)?,
                limits,
                friction: joint.friction,
            })
        });
        let spec = Self {
            bodies,
            joints: joints.collect::<Option<_>>()?,
            disabled_collision_pairs: native
                .disabled_collision_pairs
                .iter()
                .map(|pair| pair.map(usize::from))
                .collect(),
        };
        spec.is_valid(rig.bind.len()).then_some(spec)
    }

    /// Builds anatomical collision geometry and joint limits from the rig's bind pose.
    #[must_use]
    pub fn from_rig(rig: &RagdollRig) -> Self {
        let bind = rig.nodes.map(|node| rig.bind[node.bone]);
        let pos = bind.map(|pose| pose.position);
        let bodies = rig
            .nodes
            .iter()
            .enumerate()
            .map(|(slot, node)| {
                let local = |offset| bind[slot].rotation.conjugate() * offset;
                let radius = node.radius as f32;
                let capsule = |start, end| RagdollShape::Capsule {
                    start: local(start),
                    end: local(end),
                    radius,
                };
                let sphere = |offset| RagdollShape::Sphere {
                    center: local(offset),
                    radius,
                };
                let segment = |next: usize| {
                    let delta = pos[next] - pos[slot];
                    let inset = (radius / delta.length()).min(0.5);
                    capsule(delta * inset, delta * (1.0 - inset))
                };
                let (mass, shape) = match slot {
                    PELVIS => (
                        13.0,
                        capsule(
                            (pos[HIP_L] - pos[slot]) * 0.55 + Vec3::Z * 0.5,
                            (pos[HIP_R] - pos[slot]) * 0.55 + Vec3::Z * 0.5,
                        ),
                    ),
                    CHEST => (
                        22.0,
                        capsule(
                            (pos[PELVIS] - pos[slot]) * 0.29,
                            (pos[NECK] - pos[slot]) * 0.23,
                        ),
                    ),
                    NECK => (1.0, sphere((pos[HEAD] - pos[slot]) * 0.23)),
                    HEAD => (5.0, sphere(Vec3::Z * 1.6)),
                    SHOULDER_L => (2.6, segment(ELBOW_L)),
                    SHOULDER_R => (2.6, segment(ELBOW_R)),
                    ELBOW_L => (1.6, segment(HAND_L)),
                    ELBOW_R => (1.6, segment(HAND_R)),
                    HAND_L | HAND_R => (0.6, sphere(Vec3::ZERO)),
                    HIP_L => (7.5, segment(KNEE_L)),
                    HIP_R => (7.5, segment(KNEE_R)),
                    KNEE_L => (3.5, segment(ANKLE_L)),
                    KNEE_R => (3.5, segment(ANKLE_R)),
                    ANKLE_L | ANKLE_R => (1.1, capsule(Vec3::NEG_X * 1.1, Vec3::X * 4.2)),
                    _ => unreachable!(),
                };
                RagdollBodySpec {
                    bone: node.bone,
                    mass,
                    dynamics: None,
                    shapes: vec![shape],
                }
            })
            .collect();

        let joints = PARENTS
            .iter()
            .enumerate()
            .map(|(index, &parent)| {
                let child = index + 1;
                let (axis, limits) = joint_axes(child, &pos, parent);
                let rotation = Quat::from_rotation_arc(Vec3::X, axis);
                let local_frame = |slot| {
                    let body: super::RagdollBodyPose = bind[slot];
                    let inverse = body.rotation.conjugate();
                    RagdollJointFrame {
                        anchor: inverse * (pos[child] - body.position),
                        rotation: (inverse * rotation).normalize(),
                    }
                };
                RagdollJointSpec {
                    parent,
                    child,
                    parent_frame: local_frame(parent),
                    child_frame: local_frame(child),
                    limits,
                    friction: 0.0,
                }
            })
            .collect();

        Self {
            bodies,
            joints,
            disabled_collision_pairs: vec![[NECK, SHOULDER_L], [NECK, SHOULDER_R], [HIP_L, HIP_R]],
        }
    }

    pub(super) fn is_valid(&self, bone_count: usize) -> bool {
        let mut driven = vec![false; bone_count];
        let frame = |f: RagdollJointFrame| f.anchor.is_finite() && f.rotation.is_normalized();
        let pair = |a, b| a != b && a < self.bodies.len() && b < self.bodies.len();
        !self.bodies.is_empty()
            && self.bodies.iter().all(|body| {
                let Some(seen) = driven.get_mut(body.bone) else {
                    return false;
                };
                !std::mem::replace(seen, true)
                    && valid_radius(body.mass)
                    && body.dynamics.is_none_or(|d| {
                        valid_radius(d.inertia_scale)
                            && [
                                d.linear_damping,
                                d.angular_damping,
                                d.friction,
                                d.restitution,
                            ]
                            .iter()
                            .all(|&v| v.is_finite() && v >= 0.0)
                    })
                    && !body.shapes.is_empty()
                    && body.shapes.iter().all(|shape| shape.collider().is_some())
            })
            && self.joints.iter().all(|j| {
                pair(j.parent, j.child)
                    && frame(j.parent_frame)
                    && frame(j.child_frame)
                    && j.limits.is_valid()
                    && j.friction.is_finite()
                    && j.friction >= 0.0
            })
            && self
                .disabled_collision_pairs
                .iter()
                .all(|&[a, b]| pair(a, b))
    }
}

fn joint_axes(
    child: usize,
    pos: &[Vec3; RAGDOLL_NODE_COUNT],
    parent: usize,
) -> (Vec3, RagdollJointLimits) {
    let swing = |twist: f32, y: f32, z: f32| RagdollJointLimits::SwingTwist {
        twist: [-twist.to_radians(), twist.to_radians()],
        swing_y: [-y.to_radians(), y.to_radians()],
        swing_z: [-z.to_radians(), z.to_radians()],
    };
    let hinge = |next: usize, bend: Vec3, max: f32| {
        let upper = (pos[child] - pos[parent]).normalize_or_zero();
        let lower = (pos[next] - pos[child]).normalize_or_zero();
        let axis = lower.cross(bend).try_normalize().unwrap_or(Vec3::Y);
        let bind_flexion = upper.cross(lower).dot(axis).atan2(upper.dot(lower));
        let limits = RagdollJointLimits::Hinge {
            angle: Some([
                (-4.0f32).to_radians() - bind_flexion,
                max.to_radians() - bind_flexion,
            ]),
        };
        (axis, limits)
    };
    let axis = (pos[child] - pos[parent])
        .try_normalize()
        .unwrap_or(Vec3::Z);
    match child {
        ELBOW_L => hinge(HAND_L, Vec3::X, 142.0),
        ELBOW_R => hinge(HAND_R, Vec3::X, 142.0),
        KNEE_L => hinge(ANKLE_L, Vec3::NEG_X, 137.0),
        KNEE_R => hinge(ANKLE_R, Vec3::NEG_X, 137.0),
        SHOULDER_L | SHOULDER_R => (axis, swing(65.0, 78.0, 87.0)),
        HIP_L | HIP_R => (axis, swing(32.0, 75.0, 48.0)),
        ANKLE_L | ANKLE_R => (axis, swing(23.0, 34.0, 28.0)),
        HAND_L | HAND_R => (axis, swing(42.0, 48.0, 36.0)),
        HEAD => (axis, swing(35.0, 28.0, 31.0)),
        NECK => (axis, swing(22.0, 22.0, 24.0)),
        _ => (axis, swing(19.0, 22.0, 20.0)),
    }
}
