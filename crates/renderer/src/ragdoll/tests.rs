use std::collections::HashMap;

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
            impulse: [-25_000.0, 3_000.0, 4_000.0],
            native_impact: true,
            hit_zone: RagdollHitZone::Head,
            force_bone: Some(node::HEAD),
            impact_position: None,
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

#[test]
fn explicit_force_bone_seven_receives_the_primary_impulse() {
    let (rig, positions) = synthetic_humanoid_rig();
    assert_eq!(rig.nodes[node::SHOULDER_R].bone, 7);
    let mut launch = RagdollLaunch {
        positions,
        yaw_deg: 0.0,
        velocity: [0.0; 3],
        impulse: [0.0, -30_000.0, 0.0],
        native_impact: true,
        hit_zone: RagdollHitZone::Head,
        force_bone: Some(7),
        impact_position: None,
        ground_z: 0.0,
        surface: None,
        clock: None,
        settled_corpses: &[],
    };
    let age = 1.0 / 120.0;
    let shoulder_hit = simulate_ragdoll(&rig, &launch).sample(age);
    launch.force_bone = None;
    let head_hit = simulate_ragdoll(&rig, &launch).sample(age);
    assert!(shoulder_hit[node::SHOULDER_R][1] < head_hit[node::SHOULDER_R][1]);
    assert!(head_hit[node::HEAD][1] < shoulder_hit[node::HEAD][1]);

    launch.force_bone = Some(7);
    launch.impact_position = Some([12.0, -9.0, 58.0]);
    let offset_hit = simulate_ragdoll(&rig, &launch).sample(age);
    assert_ne!(offset_hit, shoulder_hit);
}
