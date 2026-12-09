use std::collections::HashMap;

use glam::{Quat, Vec3};
use rapier3d::{
    parry::bounding_volume::{Aabb, BoundingVolume},
    prelude::{Pose, SharedShape},
};
use vibe_cs_source_assets::{NativeBoneTransform, NativeKitSkeleton};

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
fn ragdoll_bakes_bit_identical_position_and_rotation_frames() {
    let (rig, positions) = synthetic_humanoid_rig();
    let a_launch = RagdollLaunch {
        velocity: [220.0, 5.0, 0.0],
        impulse: [12_000.0, -8_000.0, 1_500.0],
        native_impact: true,
        force_bone: Some(7),
        impact_position: Some([4.0, -11.0, 58.0]),
        surface: Some(&Room),
        ..launch(positions)
    };
    let a = simulate_ragdoll(&rig, &a_launch);
    let b = simulate_ragdoll(&rig, &a_launch);
    assert_eq!(a.settled_at.to_bits(), b.settled_at.to_bits());
    assert_eq!(a.frames.len(), b.frames.len());
    assert_eq!(a.sample(0.0), positions);
    for (frame_a, frame_b) in a.frames.iter().zip(&b.frames) {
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
    let start = a.frames[0][node::HEAD];
    let next = a.frames[1][node::HEAD];
    assert_eq!(midpoint.position, start.position.lerp(next.position, 0.5));
    assert_eq!(midpoint.rotation, start.rotation.slerp(next.rotation, 0.5));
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
        surface: Some(&Room),
        ground_z: -50.0,
        ..launch(positions)
    };
    let room = simulate_ragdoll(&rig, &launch);
    launch.surface = None;
    let open = simulate_ragdoll(&rig, &launch);
    assert!(open.sample(0.3)[node::PELVIS][0] > 42.0);
    let mut closest = 0.0_f32;
    let mut lowest = f32::INFINITY;
    for frame in &room.frames {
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
    let frame = room.frames.last().unwrap();
    let lowest = frame
        .iter()
        .zip(&room.shapes)
        .map(|(&pose, shape)| shape_bounds(shape, pose.rapier_pose()).mins.z)
        .fold(f32::INFINITY, f32::min);
    assert!(lowest.abs() < 0.75, "no body in floor contact: {lowest}");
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
        surface: Some(&FlatFloorCollider { floor_z: 12.0 }),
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
        None,
        0.0,
        None,
    );
    assert_eq!(mgr.len(), 1);
    mgr.sync_timeline(1030.0, Some(2));
    assert!(mgr.is_empty());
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
                    shapes: vec![RagdollShape::Sphere {
                        center: Vec3::ZERO,
                        radius: 3.0,
                    }],
                },
                RagdollBodySpec {
                    bone: body,
                    mass: 2.0,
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
    assert_eq!(corpse.trajectory.frames[0].len(), 2);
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
