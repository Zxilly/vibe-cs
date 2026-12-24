use std::{collections::HashMap, sync::Arc};

use glam::{Quat, Vec3};
use rapier3d::{
    parry::bounding_volume::{Aabb, BoundingVolume},
    prelude::{Pose, SharedShape},
};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton, NativeRagdollDynamics};

use super::*;

fn synthetic_humanoid_rig() -> (RagdollRig, [[f32; 3]; RAGDOLL_NODE_COUNT]) {
    // Upright Source Z-up humanoid proportions in CS2 units (~72u tall).
    let bind_pos: [[f32; 3]; RAGDOLL_NODE_COUNT] = [
        [0.0, 0.0, 38.0],   // pelvis
        [0.0, 0.0, 50.0],   // spine_2 (chest)
        [0.0, 0.0, 60.0],   // neck_0
        [0.0, 0.0, 67.0],   // head_0
        [0.0, 9.0, 58.0],   // arm_upper_l
        [0.0, 20.0, 48.0],  // arm_lower_l
        [0.0, 28.0, 38.0],  // hand_l
        [0.0, -9.0, 58.0],  // arm_upper_r
        [0.0, -20.0, 48.0], // arm_lower_r
        [0.0, -28.0, 38.0], // hand_r
        [0.0, 5.5, 36.0],   // leg_upper_l
        [0.0, 6.0, 19.0],   // leg_lower_l
        [0.0, 6.0, 4.5],    // ankle_l
        [0.0, -5.5, 36.0],  // leg_upper_r
        [0.0, -6.0, 19.0],  // leg_lower_r
        [0.0, -6.0, 4.5],   // ankle_r
    ];
    let names: HashMap<String, usize> = RAGDOLL_BONE_NAMES
        .iter()
        .enumerate()
        .map(|(i, n)| ((*n).to_owned(), i))
        .collect();
    let rig = RagdollRig::from_bone_positions(&names, &bind_pos).expect("humanoid rig");
    (rig, bind_pos)
}

fn launch(positions: [[f32; 3]; RAGDOLL_NODE_COUNT]) -> RagdollLaunch<'static> {
    RagdollLaunch {
        positions,
        yaw_deg: 0.0,
        velocity: [0.0; 3],
        impulse: [0.0; 3],
        native_impact: false,
        hit_zone: RagdollHitZone::Chest,
        force_bone: None,
        impact_position: None,
        ground_z: 0.0,
        surface: None,
        clock: None,
        settled_corpses: &[],
    }
}

#[test]
fn native_impulse_preserves_momentum_and_limits_the_whole_body_velocity() {
    let (_, positions) = synthetic_humanoid_rig();
    let mut input = RagdollLaunch {
        native_impact: true,
        impulse: [24_000.0, -19_000.0, 500.0],
        ..launch(positions)
    };
    let mass = 272.0;
    for grounded in [false, true] {
        let (velocity, local) = solver::impact_momentum(&input, mass, grounded);
        assert!(velocity.x > 0.0 && local.x > 0.0);
        assert!((velocity * mass + local).distance(Vec3::from_array(input.impulse)) < 0.01);
    }
    input.impulse = [f32::MAX, 0.0, 0.0];
    let (velocity, local) = solver::impact_momentum(&input, mass, true);
    assert!((velocity + local / mass).distance(Vec3::X * 145.0) < 0.001);
    input.native_impact = false;
    assert_eq!(
        solver::impact_momentum(&input, mass, true),
        (Vec3::ZERO, Vec3::ZERO)
    );
}

#[test]
fn ragdoll_joint_load_follows_the_hit_and_the_planted_leg() {
    use node::*;
    let (rig, _) = synthetic_humanoid_rig();
    let mut spec = RagdollPhysicsSpec::from_rig(&rig);
    let total = spec.bodies.iter().map(|body| body.mass).sum::<f32>();
    let planted = [Some(ANKLE_L), None];
    // Exercise the same bone graph in both joint orders. A chest hit does
    // not load the neck, while a hit on the head crosses both torso joints.
    for _ in 0..2 {
        let check = |child, struck, expected: f32| {
            let actual = solver::carried_mass(&spec, child, struck, planted, total);
            assert!(
                (actual - expected).abs() < 1e-4,
                "{child}/{struck}: {actual} vs {expected}"
            );
        };
        check(CHEST, CHEST, total);
        check(NECK, CHEST, 1.0 + 5.0);
        check(CHEST, HEAD, total);
        check(NECK, HEAD, total);
        check(HEAD, HEAD, total);
        check(SHOULDER_R, HEAD, 2.6 + 1.6 + 0.6);
        check(ELBOW_R, HEAD, 1.6 + 0.6);
        check(HAND_R, HEAD, 0.6);
        check(SHOULDER_R, HAND_R, total);
        check(ELBOW_R, HAND_R, total);
        check(SHOULDER_L, HAND_R, 2.6 + 1.6 + 0.6);
        check(HIP_L, CHEST, total - (7.5 + 3.5 + 1.1));
        check(KNEE_L, CHEST, total - (3.5 + 1.1));
        check(HIP_R, CHEST, 7.5 + 3.5 + 1.1);
        check(KNEE_R, CHEST, 3.5 + 1.1);
        spec.joints.reverse();
    }
}

#[test]
fn ragdoll_supported_impact_preserves_linear_and_angular_momentum() {
    let (rig, positions) = synthetic_humanoid_rig();
    // Two isolated spheres give an analytic inertia. No joint or collision can
    // transmit angular momentum between them during the first substep.
    let dynamics = NativeRagdollDynamics {
        inertia_scale: 4.0,
        linear_damping: 0.0,
        angular_damping: 0.0,
        friction: 0.8,
        restitution: 0.25,
    };
    let radius = 2.0;
    let bodies = [(node::PELVIS, 6.0), (node::HEAD, 2.0)];
    let spec = RagdollPhysicsSpec {
        bodies: bodies
            .iter()
            .map(|&(bone, mass)| RagdollBodySpec {
                bone,
                mass,
                dynamics: Some(dynamics),
                shapes: vec![RagdollShape::Sphere {
                    center: Vec3::ZERO,
                    radius,
                }],
            })
            .collect(),
        joints: Vec::new(),
        disabled_collision_pairs: Vec::new(),
    };
    let rig = rig.with_physics_spec(spec).unwrap();
    let point = Vec3::from_array(positions[node::HEAD]) + Vec3::Z * radius;
    let hit = RagdollLaunch {
        native_impact: true,
        impulse: [48.0, 0.0, 0.0],
        impact_position: Some(point.to_array()),
        force_bone: Some(node::HEAD),
        hit_zone: RagdollHitZone::Head,
        ..launch(positions)
    };
    let dt = 0.5 / RAGDOLL_HZ;
    let trajectory = simulate_ragdoll(&rig, &hit);
    let mut linear = 0.0;
    let mut moment = 0.0;
    for (bone, mass) in bodies {
        let start = Vec3::from_array(positions[bone]);
        let pose = trajectory.sample_bone(dt, bone).unwrap();
        let momentum = mass * (pose.position.x - start.x) / dt;
        let inertia = 0.4 * mass * radius * radius * dynamics.inertia_scale;
        let spin = inertia * pose.rotation.to_scaled_axis().y / dt;
        assert!(spin > 0.0, "no torque applied to body {bone}");
        linear += momentum;
        moment += spin + (start.z - point.z) * momentum;
    }
    assert!((linear - hit.impulse[0]).abs() < 0.01, "{linear}");
    assert!(
        moment.abs() < 1.0,
        "angular momentum about impact: {moment}"
    );

    let airborne = RagdollLaunch {
        ground_z: -50.0,
        ..hit
    };
    let flying = simulate_ragdoll(&rig, &airborne);
    assert_eq!(
        flying.sample_bone(dt, node::PELVIS).unwrap().rotation,
        Quat::IDENTITY
    );
}

#[test]
fn ragdoll_bakes_bit_identical_position_and_rotation_frames() {
    let (rig, positions) = synthetic_humanoid_rig();
    let a_launch = RagdollLaunch {
        velocity: [220.0, 5.0, 0.0],
        impulse: [12_000.0, -8_000.0, 1_500.0],
        native_impact: true,
        force_bone: Some(7),
        impact_position: Some([4.0, -11.0, 58.0]),
        surface: Some(Arc::new(Room)),
        ..launch(positions)
    };
    let a = simulate_ragdoll(&rig, &a_launch);
    let b = simulate_ragdoll(&rig, &a_launch);
    assert_eq!(a.settled_at().to_bits(), b.settled_at().to_bits());
    assert_eq!(a.frames().len(), b.frames().len());
    assert_eq!(a.sample(0.0), positions);
    for (frame_a, frame_b) in a.frames().iter().zip(&b.frames()) {
        for (a, b) in frame_a.iter().zip(frame_b) {
            assert_eq!(
                a.position.to_array().map(f32::to_bits),
                b.position.to_array().map(f32::to_bits)
            );
            assert_eq!(
                a.rotation.to_array().map(f32::to_bits),
                b.rotation.to_array().map(f32::to_bits)
            );
        }
    }
    let midpoint = a.sample_bone(0.5 / 120.0, node::HEAD).unwrap();
    let start = a.frames()[0][node::HEAD];
    let next = a.frames()[1][node::HEAD];
    assert_eq!(midpoint.position, start.position.lerp(next.position, 0.5));
    assert_eq!(midpoint.rotation, start.rotation.slerp(next.rotation, 0.5));
}

#[test]
fn planted_feet_do_not_launch_a_leaning_player_during_pose_handoff() {
    let (rig, _) = synthetic_humanoid_rig();
    let spec = RagdollPhysicsSpec::from_rig(&rig);
    let rig = rig.with_physics_spec(spec).unwrap();
    // The animated torso leans with the weapon while foot IK keeps the legs planted.
    // The physics joint frames still describe the upright bind pose.
    let mut live = rig.bind.clone();
    let pelvis = live[node::PELVIS].position;
    let lean = Quat::from_rotation_x(35.0_f32.to_radians());
    for body in &mut live[..node::HIP_L] {
        body.position = pelvis + lean * (body.position - pelvis);
        body.rotation = lean * body.rotation;
    }
    let positions = rig.nodes.map(|node| live[node.bone].position.to_array());
    let trajectory = solver::simulate_with_pose(&rig, &launch(positions), &live, &[]);
    assert_eq!(trajectory.sample(0.0), positions);
    for frame in &trajectory.frames() {
        let height = frame[node::PELVIS].position.z;
        assert!(height <= pelvis.z + 0.5, "unexpected lift to {height}");
    }
    assert!(trajectory.sample_node(RAGDOLL_SECONDS, node::PELVIS)[2] < 20.0);
}

#[test]
fn ragdoll_joint_friction_resists_both_twist_and_cone_swing() {
    let (rig, positions) = synthetic_humanoid_rig();
    // Isolate the torso joint. Both bodies have room to move freely during impact.
    let mut spec = RagdollPhysicsSpec::from_rig(&rig);
    spec.bodies.truncate(2);
    spec.joints.truncate(1);
    spec.disabled_collision_pairs.clear();
    let joint = &mut spec.joints[0];
    joint.parent_frame.rotation = Quat::IDENTITY;
    joint.child_frame.rotation = Quat::IDENTITY;
    joint.limits = RagdollJointLimits::Cone {
        swing: Some([0.0, 1.2]),
        twist: Some([-1.2, 1.2]),
    };
    let free = rig.clone().with_physics_spec(spec.clone()).unwrap();
    spec.joints[0].friction = 0.4;
    let resisted = rig.with_physics_spec(spec).unwrap();
    for direction in [Vec3::Y, Vec3::X] {
        let hit = RagdollLaunch {
            native_impact: true,
            impulse: (direction * 400.0).to_array(),
            impact_position: Some([0., 0., 62.]),
            ..launch(positions)
        };
        let bend = |rig, hit| {
            let trajectory = simulate_ragdoll(rig, hit);
            let rotation = |node| trajectory.sample_bone(0.05, node).unwrap().rotation;
            rotation(node::PELVIS).angle_between(rotation(node::CHEST))
        };
        let moving = bend(&free, &hit);
        let damped = bend(&resisted, &hit);
        assert!(
            moving > 0.01 && damped < moving * 0.5,
            "{direction}: {moving} vs {damped}"
        );
        let airborne = RagdollLaunch {
            ground_z: -50.,
            surface: hit.surface.clone(),
            ..hit
        };
        assert_eq!(bend(&resisted, &airborne), bend(&free, &airborne));
    }
}

struct Room;

impl RagdollSurfaceQuery for Room {
    fn sample_ground(&self, _: f32, _: f32, _: f32, _: Option<f64>) -> Option<f32> {
        Some(-50.0)
    }

    fn local_triangles(&self, min: [f32; 3], max: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
        assert!(min[0] < -20.0 && max[0] > 42.0 && min[2] < 0.0 && max[2] > 72.0);
        vec![
            [
                [-500.0, -500.0, 0.0],
                [42.0, -500.0, 0.0],
                [42.0, 500.0, 0.0],
            ],
            [
                [-500.0, -500.0, 0.0],
                [42.0, 500.0, 0.0],
                [-500.0, 500.0, 0.0],
            ],
            [
                [42.0, -500.0, 0.0],
                [42.0, -500.0, 160.0],
                [42.0, 500.0, 160.0],
            ],
            [
                [42.0, -500.0, 0.0],
                [42.0, 500.0, 160.0],
                [42.0, 500.0, 0.0],
            ],
        ]
    }
}

#[test]
fn ragdoll_trimesh_blocks_wall_crossing_and_supports_the_settled_body() {
    let (rig, positions) = synthetic_humanoid_rig();
    let mut launch = RagdollLaunch {
        velocity: [220.0, 0.0, 0.0],
        surface: Some(Arc::new(Room)),
        ground_z: -50.0,
        ..launch(positions)
    };
    let room = simulate_ragdoll(&rig, &launch);
    launch.surface = None;
    let open = simulate_ragdoll(&rig, &launch);
    assert!(open.sample(0.3)[node::PELVIS][0] > 42.0);
    let mut closest = 0.0_f32;
    let mut lowest = f32::INFINITY;
    for frame in &room.frames() {
        for (&pose, shape) in frame.iter().zip(&room.shapes) {
            let bounds = shape_bounds(shape, pose.rapier_pose());
            closest = closest.max(bounds.maxs.x);
            lowest = lowest.min(bounds.mins.z);
        }
    }
    assert!(
        (40.0..42.75).contains(&closest),
        "rightmost surface at x={closest}"
    );
    assert!(lowest > -0.75, "lowest surface reached z={lowest}");
    let at = |time| Vec3::from_array(room.sample_node(time, node::PELVIS));
    assert!(at(2.0).z < 22.0, "pelvis still elevated: {}", at(2.0).z);
    assert!(at(1.85).distance(at(2.0)) < 2.0, "pelvis still moving");
    let frames = room.frames();
    let frame = frames.last().unwrap();
    let lowest = frame
        .iter()
        .zip(&room.shapes)
        .map(|(&pose, shape)| shape_bounds(shape, pose.rapier_pose()).mins.z)
        .fold(f32::INFINITY, f32::min);
    assert!(lowest.abs() < 0.75, "no body in floor contact: {lowest}");
}

#[test]
fn ragdoll_trimesh_catches_a_fall_from_a_ledge_without_initial_downward_velocity() {
    const FLOOR: f32 = -320.0;
    struct Ledge;
    impl RagdollSurfaceQuery for Ledge {
        fn sample_ground(&self, x: f32, _: f32, _: f32, _: Option<f64>) -> Option<f32> {
            Some(if x <= 8.0 { 0.0 } else { FLOOR })
        }

        fn local_triangles(&self, min: [f32; 3], max: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
            [(8.0, 0.0), (700.0, FLOOR)]
                .into_iter()
                .filter(|&(x, z)| min[0] <= x && (min[2]..=max[2]).contains(&z))
                .flat_map(|(x, z)| {
                    let a = [-500.0, -500.0, z];
                    let b = [x, -500.0, z];
                    let c = [x, 500.0, z];
                    let d = [-500.0, 500.0, z];
                    [[a, b, c], [a, c, d]]
                })
                .collect()
        }
    }

    let (rig, positions) = synthetic_humanoid_rig();
    let launch = RagdollLaunch {
        velocity: [170.0, 0.0, 0.0],
        surface: Some(Arc::new(Ledge)),
        ..launch(positions)
    };
    let trajectory = simulate_ragdoll(&rig, &launch);
    let [x, _, z] = trajectory.sample_node(RAGDOLL_SECONDS, node::PELVIS);
    assert!(x > 8.0, "pelvis did not clear the ledge: x={x}");
    assert!((FLOOR..FLOOR + 40.0).contains(&z), "pelvis at z={z}");
}

#[test]
fn ragdoll_continues_an_active_fall_past_the_normal_bake_duration() {
    let (rig, positions) = synthetic_humanoid_rig();
    let launch = RagdollLaunch {
        ground_z: -1500.0,
        ..launch(positions)
    };
    let trajectory = simulate_ragdoll(&rig, &launch);
    let at = |time| trajectory.sample_node(time, node::PELVIS)[2];
    assert!(at(RAGDOLL_SECONDS) > launch.ground_z + 100.0);
    assert!(trajectory.settled_at() > RAGDOLL_SECONDS);
    let end = at(trajectory.settled_at());
    assert!(
        (launch.ground_z..launch.ground_z + 40.0).contains(&end),
        "pelvis at z={end}"
    );
    assert_eq!(at(20.0), end);
}

fn shape_bounds(shape: &SharedShape, pose: Pose) -> Aabb {
    // A compound's broad-phase bounds rotate a precomputed box. Transform each
    // primitive instead so the test measures its collider surface.
    if let Some(compound) = shape.as_compound() {
        compound
            .shapes()
            .iter()
            .map(|(local, part)| part.compute_aabb(&(pose * *local)))
            .reduce(|a, b| a.merged(&b))
            .unwrap()
    } else {
        shape.compute_aabb(&pose)
    }
}

#[test]
fn ragdoll_ground_sample_supplies_a_floor_without_triangles() {
    let (rig, positions) = synthetic_humanoid_rig();
    let positions = positions.map(|[x, y, z]| [x, y, z + 12.0]);
    let launch = RagdollLaunch {
        surface: Some(Arc::new(FlatFloorCollider { floor_z: 12.0 })),
        impulse: [100.0, 10.0, 0.0],
        hit_zone: RagdollHitZone::Head,
        ..launch(positions)
    };
    let trajectory = simulate_ragdoll(&rig, &launch);
    let head = trajectory.sample_node(RAGDOLL_SECONDS, node::HEAD)[2];
    assert!((16.0..32.0).contains(&head), "head settled at z={head}");
}

#[test]
fn ragdoll_manager_resets_cleanly_on_backward_seek_and_round_change() {
    let (rig, bind_pos) = synthetic_humanoid_rig();
    let skel = synthetic_skeleton(&bind_pos);
    let mut mgr = RagdollManager::new();
    mgr.sync_timeline(1000.0, Some(1));
    mgr.ensure_corpse(
        "t1",
        "t",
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
        None,
        0.0,
        None,
        false,
    );
    assert_eq!(mgr.len(), 1);

    // Seeking backward before death tick evicts the corpse.
    mgr.sync_timeline(950.0, Some(1));
    assert!(mgr.is_empty());

    // Re-bake on round 1, then change to round 2 -> cleared.
    mgr.sync_timeline(1020.0, Some(1));
    mgr.ensure_corpse(
        "t1",
        "t",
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
        None,
        0.0,
        None,
        false,
    );
    assert_eq!(mgr.len(), 1);
    mgr.sync_timeline(1030.0, Some(2));
    assert!(mgr.is_empty());
}

#[test]
fn overlapping_deaths_retain_prior_colliders_and_match_serial_sampling() {
    let (rig, positions) = synthetic_humanoid_rig();
    let run = |serial: bool| {
        let mut prior = Vec::new();
        for i in 0..3 {
            let input = RagdollLaunch {
                impulse: [20.0 + i as f32, -5.0, 0.0],
                settled_corpses: &prior,
                ..launch(positions)
            };
            let trajectory = simulate_ragdoll(&rig, &input);
            assert_eq!(trajectory.sample(0.0), positions);
            if i == 2 {
                drop(prior);
                return trajectory.frames();
            }
            if serial {
                let _ = trajectory.settled_at();
            }
            // One already settled and one simultaneous obstacle on the final launch.
            prior.push(trajectory.as_settled_corpse(if i == 0 { 4.0 } else { 0.0 }));
        }
        unreachable!()
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn prediction_stays_hidden_and_requires_the_exact_launch() {
    let (rig, bind_pos) = synthetic_humanoid_rig();
    let skel = synthetic_skeleton(&bind_pos);
    let mut mgr = RagdollManager::new();
    let bake = |mgr: &mut RagdollManager, predict, force| {
        mgr.ensure_corpse(
            "t1",
            "t",
            &rig,
            &skel,
            &skel.bind,
            [0.0; 3],
            0.0,
            1000.0,
            64.0,
            [0.0; 3],
            [force, 0., 0.],
            false,
            RagdollHitZone::Chest,
            None,
            None,
            0.,
            None,
            predict,
        );
    };
    mgr.sync_timeline(999.5, Some(1));
    bake(&mut mgr, true, 30.);
    let predicted = mgr.predicted().unwrap().trajectory.clone();
    assert!(mgr.get("t1").is_none());
    mgr.sync_timeline(1000., Some(1));
    bake(&mut mgr, false, 30.);
    assert!(Arc::ptr_eq(
        &predicted.frames,
        &mgr.get("t1").unwrap().trajectory.frames
    ));
    mgr.sync_timeline(999.5, Some(1));
    bake(&mut mgr, true, 30.);
    let stale = mgr.predicted().unwrap().trajectory.clone();
    mgr.sync_timeline(1000., Some(1));
    bake(&mut mgr, false, 35.);
    assert!(!Arc::ptr_eq(
        &stale.frames,
        &mgr.get("t1").unwrap().trajectory.frames
    ));
    mgr.sync_timeline(999.5, Some(1));
    bake(&mut mgr, true, 30.);
    assert!(mgr.predicted().is_some());
    mgr.sync_timeline(998., Some(1));
    assert!(mgr.predicted().is_none());
    bake(&mut mgr, true, 30.);
    assert!(mgr.predicted().is_some());
    mgr.sync_timeline(999., Some(2));
    assert!(mgr.predicted().is_none());
}

fn synthetic_skeleton(bind_pos: &[[f32; 3]; RAGDOLL_NODE_COUNT]) -> NativeKitSkeleton {
    let parents = vec![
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
    ];
    let bind = bind_pos
        .iter()
        .zip(&parents)
        .map(|(&p, &parent)| {
            let translation =
                Vec3::from_array(p) - parent.map_or(Vec3::ZERO, |i| Vec3::from_array(bind_pos[i]));
            bone_transform(translation, Quat::IDENTITY)
        })
        .collect();
    NativeKitSkeleton {
        path: "test.vnmskel".to_owned(),
        names: RAGDOLL_BONE_NAMES.iter().map(|s| (*s).to_owned()).collect(),
        parents,
        bind,
        secondary_mounts: std::collections::BTreeMap::new(),
    }
}

fn bone_transform(translation: Vec3, rotation: Quat) -> NativeBoneTransform {
    NativeBoneTransform {
        translation: translation.to_array(),
        rotation: rotation.to_array(),
        scale: 1.0,
    }
}

#[test]
fn ragdoll_authored_hull_starts_at_the_live_transform_and_carries_child_bones() {
    let (_, positions) = synthetic_humanoid_rig();
    let mut skeleton = synthetic_skeleton(&positions);
    let body = skeleton.names.len();
    let tag = body + 1;
    let body_offset = Vec3::new(2.0, 3.0, 6.0);
    let tag_offset = Vec3::new(0.0, 0.0, 4.0);
    skeleton
        .names
        .extend(["extra_body".into(), "extra_tag".into()]);
    skeleton.parents.extend([Some(node::PELVIS), Some(body)]);
    skeleton.bind.extend([
        bone_transform(body_offset, Quat::IDENTITY),
        bone_transform(tag_offset, Quat::IDENTITY),
    ]);

    let anchor = RagdollJointFrame {
        anchor: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };
    let rig = RagdollRig::from_kit_skeleton(&skeleton)
        .unwrap()
        .with_physics_spec(RagdollPhysicsSpec {
            bodies: vec![
                RagdollBodySpec {
                    bone: node::PELVIS,
                    mass: 6.0,
                    dynamics: None,
                    shapes: vec![RagdollShape::Sphere {
                        center: Vec3::ZERO,
                        radius: 3.0,
                    }],
                },
                RagdollBodySpec {
                    bone: body,
                    mass: 2.0,
                    dynamics: None,
                    shapes: vec![RagdollShape::ConvexHull {
                        vertices: vec![
                            Vec3::NEG_Z,
                            Vec3::X,
                            Vec3::Y,
                            Vec3::Z,
                            Vec3::NEG_X,
                            Vec3::NEG_Y,
                        ],
                    }],
                },
            ],
            joints: vec![RagdollJointSpec {
                parent: 0,
                child: 1,
                parent_frame: RagdollJointFrame {
                    anchor: body_offset,
                    ..anchor
                },
                child_frame: anchor,
                friction: 0.0,
                limits: RagdollJointLimits::Cone {
                    swing: Some([0.0, 0.6]),
                    twist: None,
                },
            }],
            disabled_collision_pairs: Vec::new(),
        })
        .unwrap();

    let local_rotation = Quat::from_rotation_x(0.35);
    let mut live = skeleton.bind.clone();
    live[body].rotation = local_rotation.to_array();
    let origin = Vec3::new(500.0, -320.0, 8.0);
    let yaw = 37.0_f32;
    let corpse = CorpsePose::prepare(
        &rig,
        &skeleton,
        &live,
        origin.to_array(),
        yaw,
        10.0,
        [75.0, 0.0, 0.0],
        [0.0; 3],
        false,
        RagdollHitZone::Chest,
        None,
        None,
        8.0,
        None,
        None,
        &[],
    );
    let pose = corpse.trajectory.sample_bone(0.0, body).unwrap();
    let yaw_rotation = Quat::from_rotation_z(yaw.to_radians());
    assert!(pose.position.abs_diff_eq(
        origin + yaw_rotation * (Vec3::from_array(positions[0]) + body_offset),
        1e-4
    ));
    assert!(
        pose.rotation
            .abs_diff_eq(yaw_rotation * local_rotation, 1e-6)
    );
    assert_eq!(corpse.trajectory.frames()[0].len(), 2);
    let first_step = corpse.trajectory.sample_bone(1.0 / 120.0, body).unwrap();
    assert!(first_step.position.x > pose.position.x + 0.5);

    let age = 0.42;
    let matrices = corpse.evaluate_skeleton(&skeleton.parents, age);
    let tag_world = matrices[tag].transform_point3(Vec3::ZERO);
    assert!(tag_world.abs_diff_eq(matrices[body].transform_point3(tag_offset), 1e-5));
    let chest_world = origin + yaw_rotation * matrices[node::CHEST].transform_point3(Vec3::ZERO);
    assert!(chest_world.abs_diff_eq(
        Vec3::from_array(corpse.trajectory.sample_node(age, node::CHEST)),
        1e-4
    ));
}

#[test]
fn ragdoll_force_bone_seven_receives_linear_impulse_and_torque() {
    let (rig, positions) = synthetic_humanoid_rig();
    assert_eq!(rig.nodes[node::SHOULDER_R].bone, 7);
    // No joints in this fixture, so angular and linear responses identify the body
    // which received the impulse before constraints can transfer either response.
    let anatomical = RagdollPhysicsSpec::from_rig(&rig);
    let rig = rig
        .with_physics_spec(RagdollPhysicsSpec {
            bodies: vec![
                anatomical.bodies[node::HEAD].clone(),
                anatomical.bodies[7].clone(),
            ],
            joints: Vec::new(),
            disabled_collision_pairs: Vec::new(),
        })
        .unwrap();
    let mut shot = RagdollLaunch {
        impulse: [0.0, -120.0, 0.0],
        hit_zone: RagdollHitZone::Head,
        force_bone: Some(7),
        impact_position: Some([6.0, -14.5, 53.0]),
        ..launch(positions)
    };
    let age = 1.0 / 120.0;
    let shoulder_hit = simulate_ragdoll(&rig, &shot);
    let struck = shoulder_hit.sample_bone(age, 7).unwrap();
    let head = shoulder_hit.sample_bone(age, node::HEAD).unwrap();
    assert!(struck.position.y < positions[7][1] - 0.5, "{struck:?}");
    assert!(
        struck.rotation.angle_between(Quat::IDENTITY) > 0.03,
        "{struck:?}"
    );
    assert_eq!(head.position.y, positions[node::HEAD][1]);
    assert_eq!(head.rotation, Quat::IDENTITY);

    shot.force_bone = None;
    shot.impact_position = None;
    let head_hit = simulate_ragdoll(&rig, &shot);
    assert!(head_hit.sample_bone(age, node::HEAD).unwrap().position.y < head.position.y - 0.5);
    assert_eq!(
        head_hit.sample_bone(age, 7).unwrap().rotation,
        Quat::IDENTITY
    );
}
