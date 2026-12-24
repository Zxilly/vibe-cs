//! Rapier rigid-body baking in Source units and stable body order.

use std::sync::{Arc, LazyLock, Mutex, mpsc};

use glam::{Quat, Vec3};
use rapier3d::prelude::{
    ActiveHooks, ColliderBuilder, GenericJoint, GenericJointBuilder, JointAxesMask, JointAxis,
    PhysicsWorld, Pose, RigidBody, RigidBodyBuilder, RigidBodyHandle, Rotation, SharedShape,
    Vector,
};

use super::{
    RAGDOLL_HZ, RAGDOLL_NODE_COUNT, RagdollBodyPose, RagdollClock, RagdollHitZone,
    RagdollJointLimits, RagdollJointSpec, RagdollPhysicsSpec, RagdollRig, RagdollSurfaceQuery,
    RagdollTrajectory, SettledCorpse, node,
    trajectory::{FRAME_STEPS, Frames, IMPACT_STEPS, MAX_FRAME_STEPS, step_time},
    world::{BodyContactFilter, LowerMap, insert_corpse, insert_map, material},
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
    pub surface: Option<Arc<dyn RagdollSurfaceQuery>>,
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

    let mass = spec.bodies.iter().map(|body| body.mass).sum();
    let planted = [node::ANKLE_L, node::ANKLE_R]
        .map(|slot| (launch.positions[slot][2] - launch.ground_z <= 9.0).then_some(slot));
    let grounded = planted.iter().any(Option::is_some);
    let planted_bodies = planted.map(|slot| slot.and_then(|slot| canonical[slot].map(|(i, _)| i)));
    let (shared, local) = impact_momentum(launch, mass, grounded);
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

    // A planted character can transmit an off-centre hit through the pelvis.
    // Both shares must act along the same line to conserve angular momentum.
    // A hit already on the pelvis has no second link to carry that couple.
    let support_hit = canonical[node::PELVIS]
        .map(|(pelvis, _)| pelvis)
        .filter(|&pelvis| {
            grounded
                && local != Vec3::ZERO
                && pelvis != struck
                && spec.bodies[struck].dynamics.is_some()
        })
        .zip(
            launch
                .impact_position
                .map(Vector::from_array)
                .filter(|p| p.is_finite()),
        );
    let velocity = Vec3::from_array(launch.velocity);
    let lower_map = insert_map(&mut world, launch, &frame, velocity + shared + local / mass);
    // Bleed off the violent rotation of a recorded hit without braking
    // ordinary falls or changing the descent of an airborne player.
    let resistance = if grounded {
        (local.length() / (25.0 * mass)).min(1.0)
    } else {
        0.0
    };
    let velocity = if support_hit.is_some() {
        velocity
    } else {
        velocity + shared
    };
    let velocity = Vector::from_array(velocity.to_array());
    let (handles, shapes): (Vec<_>, Vec<_>) = spec
        .bodies
        .iter()
        .zip(&frame)
        .enumerate()
        .map(|(index, (body, pose))| {
            insert_body(
                &mut world,
                index,
                body,
                *pose,
                velocity,
                resistance,
                support_hit.is_some(),
            )
        })
        .unzip();

    for joint in &spec.joints {
        let load = if support_hit.is_some() {
            carried_mass(spec, joint.child, struck, planted_bodies, mass)
        } else if resistance > 0.0 {
            mass
        } else {
            0.0
        };
        let support = -world.gravity.z * load;
        insert_joint(
            &mut world,
            &handles,
            joint,
            &frame,
            rig.physics_spec.is_none(),
            support,
        );
    }

    if let Some((pelvis, point)) = support_hit {
        let impulse = Vector::from_array((shared * mass).to_array());
        world.bodies[handles[pelvis]].apply_impulse_at_point(impulse, point, true);
    }
    apply_impact(&mut world.bodies[handles[struck]], launch, local);

    let lowest_z = lowest_body(&frame);
    let frames = Frames::new(frame);
    BAKERS
        .send(Box::new(Bake {
            world,
            handles,
            mass,
            filter: BodyContactFilter::new(spec),
            corpses: launch.settled_corpses.to_vec(),
            lower_map,
            lowest_z,
            frames: Arc::clone(&frames),
        }))
        .expect("ragdoll workers available");
    RagdollTrajectory {
        frames,
        body_by_bone,
        shapes,
        canonical,
        canonical_launch: launch.positions,
    }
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
    resistance: f32,
    supported_hit: bool,
) -> (RigidBodyHandle, SharedShape) {
    let dynamics = body.dynamics.filter(|_| supported_hit);
    let (linear, angular) = dynamics
        .map_or((0.45 + 4.55 * resistance, 1.2 + 4.8 * resistance), |d| {
            (d.linear_damping, d.angular_damping)
        });
    let handle = world.insert_body(
        RigidBodyBuilder::dynamic()
            .pose(pose.rapier_pose())
            .linvel(velocity)
            .linear_damping(linear)
            .angular_damping(angular)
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
    let collider = if let Some(d) = dynamics {
        // Keep the compound's centre of mass and its translational mass. The
        // authored inertia multiplier only affects the response to torque.
        let mut properties = shape.mass_properties(1.0);
        properties.set_mass(body.mass, true);
        properties.inv_principal_inertia /= d.inertia_scale;
        collider
            .mass_properties(properties)
            .friction(d.friction)
            .restitution(d.restitution)
    } else {
        material(collider).mass(body.mass)
    };
    world.insert_collider(
        collider
            .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS)
            .user_data(index as u128 + 1),
        Some(handle),
    );
    // Impact is applied before the first step, when Rapier usually refreshes these properties.
    world.bodies[handle].recompute_mass_properties_from_colliders(&world.colliders);
    (handle, shape)
}

/// Effective mass for the joint's friction limit. The hit path transfers
/// momentum to the pelvis. A planted leg can support the opposite side of
/// the joint, but a dangling arm carries only its own branch.
pub(super) fn carried_mass(
    spec: &RagdollPhysicsSpec,
    child: usize,
    struck: usize,
    planted: [Option<usize>; 2],
    total_mass: f32,
) -> f32 {
    let mut branch = Vec::with_capacity(spec.bodies.len());
    branch.push(child);
    let mut mass = 0.0;
    let mut supported = false;
    let mut index = 0;
    while let Some(&body) = branch.get(index) {
        if body == struck {
            return total_mass;
        }
        mass += spec.bodies[body].mass;
        supported |= planted.contains(&Some(body));
        for link in &spec.joints {
            if link.parent == body && !branch.contains(&link.child) {
                branch.push(link.child);
            }
        }
        index += 1;
    }
    if supported { total_mass - mass } else { mass }
}

fn insert_joint(
    world: &mut PhysicsWorld,
    handles: &[RigidBodyHandle],
    joint: &RagdollJointSpec,
    frame: &[RagdollBodyPose],
    use_live_anchor: bool,
    support: f32,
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
    // Animated joints can be outside their physical limits at death. Projecting
    // that error in a single solver substep drives planted feet into the floor
    // and launches the entire ragdoll. Relax it over the impact frames instead.
    let loaded = support > 0.0 && joint.friction > 0.0;
    data.softness.natural_frequency = RAGDOLL_HZ * if loaded { 0.75 } else { 0.5 };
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
    let parent = handles[joint.parent];
    let child = handles[joint.child];
    if loaded {
        // Approximate the loaded segment's length by twice the pivot-to-COM
        // distance. Rubikon's coefficient limits the torque resisting relative
        // motion, leaving the whole character free to translate and topple.
        let pivot = Vector::from_array(joint.child_frame.anchor.to_array());
        let span = 2.0
            * pivot
                .distance(world.bodies[child].local_center_of_mass())
                .max(1.0);
        let torque = joint.friction * support * span;
        let resist = |joint: &mut GenericJoint, axis| {
            // Dry friction targets zero slip. The finite torque cap, not
            // relative speed, determines how much the joint can resist.
            joint
                .set_motor_velocity(axis, 0.0, f32::MAX)
                .set_motor_max_force(axis, torque);
        };
        resist(&mut data, JointAxis::AngX);
        if !data.coupled_axes.is_empty() {
            // Rapier 0.36 skips angular motors on coupled axes. Keep the
            // conical limit and put just its two friction rows on a free joint.
            let mut swing = GenericJointBuilder::new(JointAxesMask::empty())
                .local_frame1(data.local_frame1)
                .local_frame2(data.local_frame2)
                .contacts_enabled(false)
                .build();
            resist(&mut swing, JointAxis::AngY);
            resist(&mut swing, JointAxis::AngZ);
            world.insert_impulse_joint(parent, child, swing);
        } else if !matches!(joint.limits, RagdollJointLimits::Hinge { .. }) {
            resist(&mut data, JointAxis::AngY);
            resist(&mut data, JointAxis::AngZ);
        }
    }
    world.insert_impulse_joint(parent, child, data);
}

/// Split the recorded momentum into a whole-body velocity change and a
/// local impulse. A supported hit applies both at the recorded impact point.
pub(super) fn impact_momentum(
    launch: &RagdollLaunch<'_>,
    mass: f32,
    grounded: bool,
) -> (Vec3, Vec3) {
    const MAX_SPEED_CHANGE: f64 = 145.0;
    if !launch.native_impact {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    // Planted feet transfer less of the hit into immediate whole-body motion.
    let local_share = if grounded { 1.0 / 3.0 } else { 0.25 };
    let impulse = Vec3::from_array(launch.impulse)
        .as_dvec3()
        .clamp_length_max(f64::from(mass) * MAX_SPEED_CHANGE)
        .as_vec3();
    (
        impulse * ((1.0 - local_share) / mass),
        impulse * local_share,
    )
}

fn apply_impact(body: &mut RigidBody, launch: &RagdollLaunch<'_>, local: Vec3) {
    let impulse = if launch.native_impact {
        Vector::from_array(local.to_array())
    } else {
        Vector::from_array(launch.impulse) * body.mass()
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
    body.apply_impulse_at_point(impulse, point, true);
}

/// Bodies count as settled once every body stays below these speeds for `SETTLE_FRAMES`
/// consecutive steps after the impact window.
const SETTLE_AFTER: f32 = 0.25;
const SETTLE_LINEAR: f32 = 3.0;
const SETTLE_ANGULAR: f32 = 0.35;
const SETTLE_FRAMES: usize = 10;

struct Bake {
    world: PhysicsWorld,
    handles: Vec<RigidBodyHandle>,
    mass: f32,
    filter: BodyContactFilter,
    corpses: Vec<SettledCorpse>,
    lower_map: Option<LowerMap>,
    lowest_z: f32,
    frames: Arc<Frames>,
}

// Dependencies always point to earlier launches. FIFO dispatch guarantees a
// producer can progress even if the second worker needs its final colliders.
// Keep this work separate from the render command recording pool.
static BAKERS: LazyLock<mpsc::SyncSender<Box<Bake>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::sync_channel::<Box<Bake>>(32);
    let jobs = Arc::new(Mutex::new(rx));
    for index in 0..2 {
        let jobs = Arc::clone(&jobs);
        std::thread::Builder::new()
            .name(format!("ragdoll-{index}"))
            .spawn(move || {
                loop {
                    let job = jobs.lock().unwrap().recv();
                    let Ok(mut job) = job else { break };
                    let failed =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run()))
                            .is_err();
                    job.frames.finish(failed);
                }
            })
            .expect("start ragdoll worker");
    }
    tx
});

fn lowest_body(frame: &[RagdollBodyPose]) -> f32 {
    frame
        .iter()
        .map(|p| p.position.z)
        .fold(f32::INFINITY, f32::min)
}

impl Bake {
    fn run(&mut self) {
        let Self {
            world,
            handles,
            mass,
            filter,
            corpses,
            lower_map,
            lowest_z,
            frames,
        } = self;
        // No earlier ragdoll can settle before SETTLE_AFTER. For simultaneous
        // deaths both solvers can advance through impact independently.
        let mut deferred: Vec<_> = corpses.drain(..).enumerate().collect();
        deferred.sort_unstable_by(|a, b| a.1.launch_delay_sec.total_cmp(&b.1.launch_delay_sec));
        let mut pending = Vec::new();
        let mut quiet = 0;
        for step in 1..=MAX_FRAME_STEPS {
            let previous_time = f64::from(step_time(step - 1));
            // A seek or rejected forecast can drop the last reader.
            if Arc::strong_count(frames) == 1 {
                return;
            }
            let count = pending.len();
            while deferred
                .last()
                .is_some_and(|(_, c)| previous_time >= f64::from(SETTLE_AFTER) - c.launch_delay_sec)
            {
                let (index, corpse) = deferred.pop().unwrap();
                pending.push((corpse.active_after(), index, corpse));
            }
            if pending.len() != count {
                // Pop from the end, retaining launch order for equal times.
                pending.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            }
            while pending
                .last()
                .is_some_and(|(at, _, _)| *at <= previous_time)
            {
                insert_corpse(world, &pending.pop().unwrap().2);
            }
            if let Some(collider) = lower_map
                .take_if(|map| map.reached(*lowest_z))
                .and_then(LowerMap::collider)
            {
                world.insert_collider(material(collider), None);
            }

            world.integration_parameters.dt = if step <= IMPACT_STEPS {
                0.5 / RAGDOLL_HZ
            } else {
                1.0 / RAGDOLL_HZ
            };
            world.step_with_events(filter, &());
            let frame: Vec<_> = handles
                .iter()
                .map(|&handle| RagdollBodyPose::from_rapier(*world.bodies[handle].position()))
                .collect();
            if lower_map.is_some() {
                *lowest_z = lowest_body(&frame);
            }
            frames.publish(frame);
            let still = handles.iter().all(|&handle| {
                let body = &world.bodies[handle];
                body.linvel().length() < SETTLE_LINEAR && body.angvel().length() < SETTLE_ANGULAR
            });
            quiet = if still && step_time(step) >= SETTLE_AFTER {
                quiet + 1
            } else {
                0
            };
            if deferred.is_empty() && pending.is_empty() && quiet >= SETTLE_FRAMES {
                break;
            }
            if step == FRAME_STEPS {
                // A body tipping off a ledge can still be descending after the normal bake.
                // Check the centre of mass so a swinging hand alone does not extend it.
                let momentum_z = handles
                    .iter()
                    .map(|&handle| {
                        let body = &world.bodies[handle];
                        body.mass() * body.linvel().z
                    })
                    .sum::<f32>();
                if momentum_z >= -SETTLE_LINEAR * *mass {
                    break;
                }
            }
        }
    }
}
