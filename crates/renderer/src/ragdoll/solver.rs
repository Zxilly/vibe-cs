//! Rapier rigid-body baking in Source units and stable body order.

use glam::{Quat, Vec3};
use rapier3d::prelude::{
    ActiveHooks, ColliderBuilder, GenericJointBuilder, JointAxesMask, JointAxis, PhysicsWorld,
    Pose, RigidBody, RigidBodyBuilder, RigidBodyHandle, Rotation, SharedShape, Vector,
};

use super::{
    RAGDOLL_HZ, RAGDOLL_NODE_COUNT, RAGDOLL_SECONDS, RagdollBodyPose, RagdollClock, RagdollHitZone,
    RagdollJointLimits, RagdollJointSpec, RagdollPhysicsSpec, RagdollRig, RagdollSurfaceQuery,
    RagdollTrajectory, SettledCorpse, node, ragdoll_impact,
    trajectory::{FRAME_STEPS, IMPACT_STEPS, step_time},
    world::{BodyContactFilter, insert_corpse, insert_map, material},
};

/// Inputs for baking one death. Positions and velocities use Source Z-up coordinates.
pub struct RagdollLaunch<'a> {
    /// World-space positions of the canonical humanoid bones at death.
    pub positions: [[f32; 3]; RAGDOLL_NODE_COUNT],
    pub yaw_deg: f32,
    pub velocity: [f32; 3],
    /// Recorded CS2 force for native impacts, otherwise a synthesized velocity impulse.
    pub impulse: [f32; 3],
    pub native_impact: bool,
    pub hit_zone: RagdollHitZone,
    /// Kit skeleton bone index receiving the primary impulse.
    pub force_bone: Option<usize>,
    pub impact_position: Option<[f32; 3]>,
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

/// Bakes a position-only launch, using the rig's bind orientations rotated by launch yaw.
#[must_use]
pub fn simulate_ragdoll(rig: &RagdollRig, launch: &RagdollLaunch<'_>) -> RagdollTrajectory {
    let yaw = Quat::from_rotation_z(launch.yaw_deg.to_radians());
    let pelvis = rig.bind[rig.nodes[node::PELVIS].bone].position;
    let origin = Vec3::from_array(launch.positions[node::PELVIS]) - yaw * pelvis;
    let mut poses: Vec<_> = rig
        .bind
        .iter()
        .map(|bind| RagdollBodyPose {
            position: origin + yaw * bind.position,
            rotation: yaw * bind.rotation,
        })
        .collect();
    for (node, &position) in rig.nodes.iter().zip(&launch.positions) {
        poses[node.bone].position = Vec3::from_array(position);
    }
    simulate_with_pose(rig, launch, &poses, &[])
}

pub(super) fn simulate_with_pose(
    rig: &RagdollRig,
    launch: &RagdollLaunch<'_>,
    live: &[RagdollBodyPose],
    parents: &[Option<usize>],
) -> RagdollTrajectory {
    let anatomical;
    let spec = if let Some(authored) = rig.physics_spec.as_ref() {
        authored
    } else {
        anatomical = RagdollPhysicsSpec::from_rig(rig);
        &anatomical
    };

    let frame: Vec<_> = spec.bodies.iter().map(|body| live[body.bone]).collect();
    let mut body_by_bone = vec![None; live.len()];
    for (index, body) in spec.bodies.iter().enumerate() {
        body_by_bone[body.bone] = Some(index);
    }
    let ancestor_body = |mut bone: usize| loop {
        if let Some(body) = body_by_bone.get(bone).copied().flatten() {
            break Some(body);
        }
        bone = parents.get(bone).copied().flatten()?;
    };
    let canonical = rig.nodes.map(|node| {
        let body = ancestor_body(node.bone)?;
        let offset =
            frame[body].rotation.conjugate() * (live[node.bone].position - frame[body].position);
        Some((body, offset))
    });

    let mut world = PhysicsWorld::new();
    world.gravity = Vector::new(0.0, 0.0, -800.0);
    world.integration_parameters.length_unit = 39.37; // Source units per meter.
    world.integration_parameters.num_solver_iterations = 12;
    world.integration_parameters.max_ccd_substeps = 4;

    insert_map(&mut world, launch, &frame);
    let velocity = Vector::from_array(launch.velocity);
    let (handles, shapes): (Vec<_>, Vec<_>) = spec
        .bodies
        .iter()
        .zip(&frame)
        .enumerate()
        .map(|(index, (body, pose))| insert_body(&mut world, index, body, *pose, velocity))
        .unzip();

    for joint in &spec.joints {
        insert_joint(
            &mut world,
            &handles,
            joint,
            &frame,
            rig.physics_spec.is_none(),
        );
    }

    let hit_slot = match launch.hit_zone {
        RagdollHitZone::Head => node::HEAD,
        RagdollHitZone::Chest => node::CHEST,
        RagdollHitZone::Stomach => node::PELVIS,
    };
    let struck = launch
        .force_bone
        .and_then(ancestor_body)
        .or_else(|| canonical[hit_slot].map(|(body, _)| body))
        .unwrap_or_else(|| closest_body(&frame, Vec3::from_array(launch.positions[hit_slot])));
    apply_impact(&mut world.bodies[handles[struck]], launch);

    let mut trajectory = RagdollTrajectory {
        frames: Vec::with_capacity(FRAME_STEPS + 1),
        body_by_bone,
        shapes,
        canonical,
        canonical_launch: launch.positions,
        settled_at: RAGDOLL_SECONDS,
    };
    trajectory.frames.push(frame);
    bake_frames(
        &mut world,
        &handles,
        spec,
        launch.settled_corpses,
        &mut trajectory,
    );
    trajectory
}

fn closest_body(frame: &[RagdollBodyPose], point: Vec3) -> usize {
    frame
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            a.position
                .distance_squared(point)
                .total_cmp(&b.position.distance_squared(point))
        })
        .expect("physics spec has a body")
        .0
}

fn insert_body(
    world: &mut PhysicsWorld,
    index: usize,
    body: &super::RagdollBodySpec,
    pose: RagdollBodyPose,
    velocity: Vector,
) -> (RigidBodyHandle, SharedShape) {
    let handle = world.insert_body(
        RigidBodyBuilder::dynamic()
            .pose(pose.rapier_pose())
            .linvel(velocity)
            .linear_damping(0.45)
            .angular_damping(1.2)
            .ccd_enabled(true),
    );

    let mut shapes: Vec<_> = body
        .shapes
        .iter()
        .map(|shape| {
            let collider = shape.collider().expect("valid ragdoll shape");
            (collider.position, collider.shape)
        })
        .collect();
    let collider = if shapes.len() == 1 && shapes[0].0 == Pose::IDENTITY {
        ColliderBuilder::new(shapes.remove(0).1)
    } else {
        // Folding shape offsets into the compound keeps the collider frame at the bone.
        ColliderBuilder::compound(shapes)
    };
    let shape = collider.shape.clone();
    world.insert_collider(
        material(collider)
            .mass(body.mass)
            .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS)
            .user_data(index as u128 + 1),
        Some(handle),
    );
    // Impact is applied before the first step, when Rapier usually refreshes these properties.
    world.bodies[handle].recompute_mass_properties_from_colliders(&world.colliders);
    (handle, shape)
}

fn insert_joint(
    world: &mut PhysicsWorld,
    handles: &[RigidBodyHandle],
    joint: &RagdollJointSpec,
    frame: &[RagdollBodyPose],
    use_live_anchor: bool,
) {
    let mut parent_anchor = joint.parent_frame.anchor;
    if use_live_anchor {
        let parent = frame[joint.parent];
        parent_anchor =
            parent.rotation.conjugate() * (frame[joint.child].position - parent.position);
    }
    let pose = |anchor: Vec3, rotation: Quat| {
        Pose::from_parts(
            Vector::from_array(anchor.to_array()),
            Rotation::from_array(rotation.to_array()),
        )
    };
    let locked = if matches!(joint.limits, RagdollJointLimits::Hinge { .. }) {
        JointAxesMask::LOCKED_REVOLUTE_AXES
    } else {
        JointAxesMask::LOCKED_SPHERICAL_AXES
    };
    let mut data = GenericJointBuilder::new(locked)
        .local_frame1(pose(parent_anchor, joint.parent_frame.rotation))
        .local_frame2(pose(joint.child_frame.anchor, joint.child_frame.rotation))
        .contacts_enabled(false)
        .build();
    match joint.limits {
        RagdollJointLimits::Hinge { angle: Some(angle) } => {
            data.set_limits(JointAxis::AngX, angle);
        }
        RagdollJointLimits::Hinge { angle: None } => {}
        RagdollJointLimits::SwingTwist {
            twist,
            swing_y,
            swing_z,
        } => {
            data.set_limits(JointAxis::AngX, twist)
                .set_limits(JointAxis::AngY, swing_y)
                .set_limits(JointAxis::AngZ, swing_z);
        }
        RagdollJointLimits::Cone { swing, twist } => {
            if let Some(range) = swing {
                data.coupled_axes = JointAxesMask::ANG_Y | JointAxesMask::ANG_Z;
                data.set_limits(JointAxis::AngY, range);
            }
            if let Some(range) = twist {
                data.set_limits(JointAxis::AngX, range);
            }
        }
    }
    world.insert_impulse_joint(handles[joint.parent], handles[joint.child], data);
}

fn apply_impact(body: &mut RigidBody, launch: &RagdollLaunch<'_>) {
    let speed = if launch.native_impact {
        ragdoll_impact(launch.impulse, false, 0.0)
    } else {
        launch.impulse
    };
    let point = launch
        .impact_position
        .map(Vector::from_array)
        .filter(|p| p.is_finite())
        .unwrap_or_else(|| {
            let height = match launch.hit_zone {
                RagdollHitZone::Head => 3.0,
                RagdollHitZone::Chest => 5.0,
                RagdollHitZone::Stomach => 2.0,
            };
            body.center_of_mass() + Vector::Z * height
        });
    body.apply_impulse_at_point(Vector::from_array(speed) * body.mass(), point, true);
}

/// Bodies count as settled once every body stays below these speeds for `SETTLE_FRAMES`
/// consecutive steps after the impact window.
const SETTLE_AFTER: f32 = 0.25;
const SETTLE_LINEAR: f32 = 3.0;
const SETTLE_ANGULAR: f32 = 0.35;
const SETTLE_FRAMES: usize = 10;

fn bake_frames(
    world: &mut PhysicsWorld,
    handles: &[RigidBodyHandle],
    spec: &RagdollPhysicsSpec,
    corpses: &[SettledCorpse],
    trajectory: &mut RagdollTrajectory,
) {
    let filter = BodyContactFilter::new(spec);
    let mut pending: Vec<_> = corpses.iter().collect();
    pending.sort_by(|a, b| a.active_after.total_cmp(&b.active_after));
    let mut pending = pending.into_iter().peekable();
    let mut quiet = 0;
    for step in 1..=FRAME_STEPS {
        let previous_time = f64::from(step_time(step - 1));
        while pending
            .peek()
            .is_some_and(|corpse| corpse.active_after <= previous_time)
        {
            insert_corpse(world, pending.next().expect("corpse just peeked"));
        }

        world.integration_parameters.dt = if step <= IMPACT_STEPS {
            0.5 / RAGDOLL_HZ
        } else {
            1.0 / RAGDOLL_HZ
        };
        world.step_with_events(&filter, &());
        trajectory.frames.push(
            handles
                .iter()
                .map(|&handle| RagdollBodyPose::from_rapier(*world.bodies[handle].position()))
                .collect(),
        );
        let still = handles.iter().all(|&handle| {
            let body = &world.bodies[handle];
            body.linvel().length() < SETTLE_LINEAR && body.angvel().length() < SETTLE_ANGULAR
        });
        quiet = if still && step_time(step) >= SETTLE_AFTER {
            quiet + 1
        } else {
            0
        };
        if pending.peek().is_none() && quiet >= SETTLE_FRAMES {
            trajectory.settled_at = step_time(step);
            let settled = trajectory.frames[step].clone();
            trajectory.frames.resize(FRAME_STEPS + 1, settled);
            break;
        }
    }
}
