use glam::Quat;
use vibe_cs_source_assets::{NativeBoneTransform, NativePoseTrack};

use crate::ragdoll::RagdollHitZone;

use super::super::{AnimRig, PlayerActionKind, math::PoseAccum};
use super::{PlayerAnimInput, PlayerAnimManager, synthetic_kit};

#[test]
fn third_person_quaternions_take_the_short_arc_at_constant_angular_speed() {
    let end = Quat::from_rotation_z(160.0_f32.to_radians());
    let frames = [
        vec![NativeBoneTransform::IDENTITY],
        vec![NativeBoneTransform {
            rotation: (-end).to_array(),
            translation: [4.0, 8.0, 16.0],
            scale: 2.0,
        }],
    ];
    for phase in [0.25, 0.5, 0.75] {
        let mut acc = PoseAccum::new(1);
        acc.accumulate_frames(&frames, phase, 1.0);
        let [bone] = acc.finalize().try_into().unwrap();
        let expected = Quat::from_rotation_z((160.0 * phase).to_radians());
        assert!(Quat::from_array(bone.rotation).abs_diff_eq(expected, 1e-5));
        assert_eq!(bone.translation, [4.0, 8.0, 16.0].map(|v| v * phase));
        assert_eq!(bone.scale, 1.0 + phase);
    }
}

#[test]
fn authored_death_fallback_selects_matching_clip_and_holds_final_frame() {
    let mut kit = synthetic_kit();
    let bind = kit.skeletons[0].bind.clone();
    for (name, end_z) in [
        ("death_poses_head", 4.0),
        ("death_gut_a", 7.0),
        ("death_chest_b", 10.0),
        ("death_poses_crouch_body", 13.0),
    ] {
        let mut end = bind.clone();
        end[0].translation[2] = end_z;
        kit.action_clips.insert(
            name.to_owned(),
            NativePoseTrack {
                skeleton_id: 0,
                duration: 1.0,
                fps: 30.0,
                additive: false,
                frames: vec![bind.clone(), end],
                secondary: Vec::new(),
                events: Vec::new(),
            },
        );
    }
    let rig = AnimRig::from_kit(kit).unwrap();
    assert!(rig.ragdoll_rig.is_none());
    for (zone, duck, end_z) in [
        (RagdollHitZone::Head, 0.0, 4.0),
        (RagdollHitZone::Stomach, 0.0, 7.0),
        (RagdollHitZone::Chest, 0.0, 10.0),
        (RagdollHitZone::Chest, 1.0, 13.0),
    ] {
        let mut manager = PlayerAnimManager::new();
        for (age, expected_z) in [(0.5, f32::midpoint(38.0, end_z)), (3.0, end_z)] {
            let pose = manager.update_player(
                &rig,
                &PlayerAnimInput {
                    recorded_pose: None,
                    player_id: "victim",
                    tick: 64.0 * f64::from(age),
                    tick_rate: 64.0,
                    round_id: Some(1),
                    alive: false,
                    position: [0.0; 3],
                    velocity: None,
                    yaw: 0.0,
                    pitch: 0.0,
                    duck,
                    on_ground: true,
                    on_ladder: false,
                    planting: false,
                    defusing: false,
                    flashed: false,
                    weapon_item: Some(7),
                    weapon_name: None,
                    weapon_action: None,
                    flinch: None,
                    corpse: None,
                    death_age_sec: age,
                    death_hit_zone: zone,
                },
            );
            assert_eq!(pose.active_action, Some(PlayerActionKind::Death));
            assert_eq!(pose.local_bones[0].translation[2], expected_z);
        }
    }
}

#[test]
fn pause_clock_resync_keeps_gait_phase_while_real_backward_seek_resets() {
    let rig = AnimRig::from_kit(synthetic_kit()).unwrap();
    let mut manager = PlayerAnimManager::new();
    let input = |tick: f64, x: f32| PlayerAnimInput {
        recorded_pose: None,
        player_id: "runner",
        tick,
        tick_rate: 64.0,
        round_id: Some(1),
        alive: true,
        position: [x, 0.0, 0.0],
        velocity: Some([250.0, 0.0, 0.0]),
        yaw: 0.0,
        pitch: 0.0,
        duck: 0.0,
        on_ground: true,
        on_ladder: false,
        planting: false,
        defusing: false,
        flashed: false,
        weapon_item: Some(7),
        weapon_name: None,
        weapon_action: None,
        flinch: None,
        corpse: None,
        death_age_sec: 0.0,
        death_hit_zone: RagdollHitZone::Chest,
    };
    let _ = manager.update_player(&rig, &input(64.0, 0.0));
    let _ = manager.update_player(&rig, &input(65.0, 3.906_25));
    let phase = manager.state("runner").unwrap().gait_cycles;
    assert!(phase > 0.0, "one running tick advances the stride phase");

    // Pausing snaps the native clock half a tick back onto the UI timeline: not a seek.
    let _ = manager.update_player(&rig, &input(64.5, 1.953_125));
    let state = manager.state("runner").expect("state survives the resync");
    assert!(
        (state.gait_cycles - phase).abs() < 1e-6,
        "no leg pop on pause"
    );

    // The ragdoll handoff only trusts a pelvis offset rendered right before the death tick.
    manager.record_live_pelvis_offset("runner", 64.5, -8.0);
    assert!((manager.last_live_pelvis_offset("runner", 65.0, 64.0) + 8.0).abs() < 1e-6);
    let stale = manager.last_live_pelvis_offset("runner", 64.5 + 640.0, 64.0);
    assert!(
        stale.abs() < 1e-6,
        "forward scrub past the death ignores a stale offset"
    );

    // A genuine backward scrub still resets deterministically.
    manager.sync_timeline(40.0, Some(1));
    assert!(manager.state("runner").is_none());
}
