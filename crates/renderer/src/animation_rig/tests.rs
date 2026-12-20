#[path = "tests_death.rs"]
mod death;

use std::collections::BTreeMap;

use vibe_cs_source_assets::{
    NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeDirection, NativeKitSkeleton,
    NativeMotion, NativePoseClass, NativeWeaponEntry,
};

use super::*;
use vibe_cs_source_assets::NativeWeaponReload;

#[test]
fn glove_and_sleeve_follow_the_signed_wrist_roll_without_swing() {
    use glam::{Quat, Vec3};
    use vibe_cs_source_assets::NativeTwistConstraint;

    let parent = Mat4::from_rotation_z(1.3) * Mat4::from_translation(Vec3::Y);
    let offset = Quat::from_rotation_y(0.8);
    let swing = Quat::from_rotation_z(-0.4);
    let mut bind = [NativeBoneTransform::IDENTITY; 5];
    bind[2].translation = [3., 0., 0.];
    let constraints = [(2, 0.5), (3, 1.), (4, -1.)].map(|(bone, weight)| NativeTwistConstraint {
        bone,
        target: 1,
        offset: (-offset).to_array(),
        weight,
    });
    for angle in [-1.4, 0., 1.7] {
        let wrist = parent * Mat4::from_quat(offset * swing * Quat::from_rotation_x(angle));
        let world = map_agent_bones(
            &[None, Some(0), Some(0), Some(0), Some(0)],
            &bind,
            &constraints,
            |i| [parent, wrist].get(i).copied(),
        );
        assert_eq!(world[1], wrist);
        for c in constraints {
            let shift = Mat4::from_translation(Vec3::from_array(bind[c.bone].translation));
            let expected = parent * shift * Mat4::from_rotation_x(c.weight * angle);
            assert!(world[c.bone].abs_diff_eq(expected, 1e-5));
        }
    }
}

#[test]
fn detached_weapon_rotates_around_recorded_entity_origin() {
    use glam::Vec3;
    let mat = dropped_weapon_world_matrix([31.0, 52.0, 10.0], [0.0, 90.0, 0.0]);
    let world = Vec3::new(31.0, 10.0, -52.0);
    assert!(mat.transform_point3(Vec3::ZERO).abs_diff_eq(world, 1e-5));
    assert!(
        mat.transform_vector3(Vec3::X)
            .abs_diff_eq(Vec3::NEG_Z, 1e-5)
    );
}

fn synthetic_kit() -> NativeAnimationKit {
    let names = vec![
        "pelvis".to_owned(),
        "spine_0".to_owned(),
        "spine_1".to_owned(),
        "spine_2".to_owned(),
        "neck_0".to_owned(),
        "head_0".to_owned(),
        "weapon_hand_r".to_owned(),
        "weapon_hand_l".to_owned(),
    ];
    let parents = vec![
        None,
        Some(0),
        Some(1),
        Some(2),
        Some(3),
        Some(4),
        Some(0),
        Some(0),
    ];
    let bind = vec![
        NativeBoneTransform {
            translation: [0.0, 0.0, 38.0],
            ..NativeBoneTransform::IDENTITY
        },
        NativeBoneTransform {
            translation: [0.0, 0.0, 6.0],
            ..NativeBoneTransform::IDENTITY
        },
        NativeBoneTransform {
            translation: [0.0, 0.0, 6.0],
            ..NativeBoneTransform::IDENTITY
        },
        NativeBoneTransform {
            translation: [0.0, 0.0, 6.0],
            ..NativeBoneTransform::IDENTITY
        },
        NativeBoneTransform {
            translation: [0.0, 0.0, 6.0],
            ..NativeBoneTransform::IDENTITY
        },
        NativeBoneTransform {
            translation: [0.0, 0.0, 6.0],
            ..NativeBoneTransform::IDENTITY
        },
        NativeBoneTransform {
            translation: [14.0, -6.0, 14.0],
            ..NativeBoneTransform::IDENTITY
        },
        NativeBoneTransform {
            translation: [14.0, 6.0, 14.0],
            ..NativeBoneTransform::IDENTITY
        },
    ];
    let skel = NativeKitSkeleton {
        path: "worldmodel.vnmskel".to_owned(),
        names,
        parents,
        bind: bind.clone(),
        secondary_mounts: BTreeMap::new(),
    };

    let make_frame = |z_pelvis: f32, hand_x: f32| -> Vec<NativeBoneTransform> {
        let mut f = bind.clone();
        f[0].translation[2] = z_pelvis;
        f[6].translation[0] = hand_x;
        f
    };

    let mut class_clips = vec![
        NativeClassClip {
            name: "idle_rifle".to_owned(),
            class: NativePoseClass::Rifle,
            motion: NativeMotion::Idle,
            direction: None,
            duration: 1.0,
            fps: 30.0,
            speed: None,
            frames: vec![make_frame(38.0, 14.0)],
            secondary: Vec::new(),
            events: Vec::new(),
        },
        NativeClassClip {
            name: "idle_crouch_rifle".to_owned(),
            class: NativePoseClass::Rifle,
            motion: NativeMotion::IdleCrouch,
            direction: None,
            duration: 1.0,
            fps: 30.0,
            speed: None,
            frames: vec![make_frame(24.0, 14.0)],
            secondary: Vec::new(),
            events: Vec::new(),
        },
    ];

    for (i, dir) in NativeDirection::ALL.into_iter().enumerate() {
        let shift = 14.0 + i as f32;
        class_clips.push(NativeClassClip {
            name: format!("walk_{}_rifle", dir.name()),
            class: NativePoseClass::Rifle,
            motion: NativeMotion::Walk,
            direction: Some(dir),
            duration: 0.8,
            fps: 30.0,
            speed: Some(115.0),
            frames: vec![make_frame(37.0, shift), make_frame(39.0, shift)],
            secondary: Vec::new(),
            events: Vec::new(),
        });
        class_clips.push(NativeClassClip {
            name: format!("run_{}_rifle", dir.name()),
            class: NativePoseClass::Rifle,
            motion: NativeMotion::Run,
            direction: Some(dir),
            duration: 0.6,
            fps: 30.0,
            speed: Some(220.0),
            frames: vec![
                make_frame(36.0, shift + 10.0),
                make_frame(40.0, shift + 10.0),
            ],
            secondary: Vec::new(),
            events: Vec::new(),
        });
        class_clips.push(NativeClassClip {
            name: format!("crouch_{}_rifle", dir.name()),
            class: NativePoseClass::Rifle,
            motion: NativeMotion::Crouch,
            direction: Some(dir),
            duration: 0.9,
            fps: 30.0,
            speed: Some(75.0),
            frames: vec![make_frame(23.0, shift), make_frame(25.0, shift)],
            secondary: Vec::new(),
            events: Vec::new(),
        });
    }

    let mut action_clips = BTreeMap::new();
    action_clips.insert(
        "reload_ak47".to_owned(),
        NativePoseTrack {
            skeleton_id: 0,
            duration: 2.0,
            fps: 30.0,
            additive: false,
            frames: vec![make_frame(38.0, 8.0), make_frame(38.0, 20.0)],
            secondary: Vec::new(),
            events: vec![NativeClipEvent {
                class: "CEvent".to_owned(),
                name: "WPN_DROP_MAG".to_owned(),
                start: 0.25,
                duration: 0.0,
                strings: BTreeMap::new(),
            }],
        },
    );
    action_clips.insert(
        "reload_crouch_ak47".to_owned(),
        NativePoseTrack {
            skeleton_id: 0,
            duration: 2.0,
            fps: 30.0,
            additive: false,
            frames: vec![make_frame(24.0, 8.0), make_frame(24.0, 20.0)],
            secondary: Vec::new(),
            events: Vec::new(),
        },
    );

    let weapons = vec![NativeWeaponEntry {
        item: 7,
        name: "weapon_ak47".to_owned(),
        pose_class: NativePoseClass::Rifle,
        delta: None,
        fire: None,
        reload: Some(NativeWeaponReload {
            stand: "reload_ak47".to_owned(),
            crouch: "reload_crouch_ak47".to_owned(),
        }),
        world_actions: BTreeMap::new(),
        viewmodel_actions: BTreeMap::new(),
        model: "weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned(),
    }];

    NativeAnimationKit {
        skeletons: vec![skel],
        class_clips,
        deltas: Vec::new(),
        action_clips,
        weapons,
        transition_durations: <_>::default(),
    }
}

#[test]
fn recorded_pose_samples_frames_before_blending_and_requires_complete_clips() {
    use crate::{RenderPose, RenderPoseFrame, RenderPoseSample};

    let mut kit = synthetic_kit();
    let name = kit.class_clips[2].name.clone();
    // A non-linear cycle whose endpoints are close but whose middle is not.
    let mut peak = kit.class_clips[2].frames[0].clone();
    peak[0].translation[2] = 100.0;
    kit.class_clips[2].frames.insert(1, peak);
    let rig = AnimRig::from_kit(kit).expect("build rig");
    let sample = |phase| RenderPoseSample {
        clip: name.clone(),
        phase,
        weight: u16::MAX,
    };
    let mut pose = RenderPose {
        from: RenderPoseFrame {
            samples: vec![sample(u16::MAX)],
            ..Default::default()
        },
        to: Some(RenderPoseFrame {
            samples: vec![sample(0)],
            ..Default::default()
        }),
        alpha: 0.25,
        elapsed: 0.01,
    };
    let evaluate = |pose: &RenderPose| {
        let mut acc = super::math::PoseAccum::new(rig.world_skeleton().names.len());
        super::pose_eval::accumulate_recorded_pose(&rig, pose, &mut acc)
            .then(|| acc.finalize()[0].translation[2])
    };
    assert_eq!(evaluate(&pose), Some(38.5));
    pose.to.as_mut().unwrap().samples[0].clip = "missing_clip".into();
    assert_eq!(evaluate(&pose), Some(39.0));
    pose.from
        .samples
        .push(pose.to.as_ref().unwrap().samples[0].clone());
    assert_eq!(evaluate(&pose), None);
}

#[test]
fn jump_and_flinch_blend_independently_across_restarted_and_fading_clips() {
    use crate::{RenderPose, RenderPoseFrame, RenderPoseSample};
    let mut kit = synthetic_kit();
    let delta = NativeBoneTransform {
        scale: 0.0,
        ..NativeBoneTransform::IDENTITY
    };
    let mut track = kit.action_clips["reload_ak47"].clone();
    track.additive = true;
    let frame = |x| {
        let mut bones = vec![delta; kit.skeletons[0].bind.len()];
        bones[0].translation[0] = x;
        bones
    };
    track.frames = vec![frame(0.0), frame(20.0), frame(4.0)];
    kit.action_clips
        .insert("jump_additive_start".into(), track.clone());
    track.frames = vec![frame(-2.0)];
    kit.action_clips.insert("flinch_arm_right".into(), track);
    let rig = AnimRig::from_kit(kit).unwrap();
    let sample = |name: &str, phase| RenderPoseSample {
        clip: name.into(),
        phase,
        weight: u16::MAX,
    };
    let pose = RenderPose {
        from: RenderPoseFrame {
            samples: vec![sample("idle_rifle", 0)],
            jump: vec![sample("jump_additive_start", u16::MAX)],
            flinch: vec![sample("flinch_arm_right", 0)],
            ..Default::default()
        },
        to: Some(RenderPoseFrame {
            samples: vec![sample("idle_rifle", 0)],
            jump: vec![sample("jump_additive_start", 0)],
            ..Default::default()
        }),
        alpha: 0.5,
        elapsed: 0.01,
    };
    let class = NativePoseClass::Rifle;
    let (local, _) = super::pose_eval::evaluate_animgraph_pose(
        &rig,
        &rig.classes[&class],
        class,
        None,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        Some(&pose),
        None,
        None,
        None,
        &mut ActiveWeaponTracks::default(),
    );
    // The restarted takeoff averages the endpoints (2), then the fading
    // flinch adds -1. Sampling phase 0.5 would hit the peak at 20.
    assert_eq!(local[0].translation, [1.0, 0.0, 38.0]);
    assert_eq!(local[0].scale, 1.0);
}

#[test]
fn additive_weapon_tracks_move_the_bolt_without_resetting_the_magazine() {
    let mut kit = synthetic_kit();
    let at = |x| NativeBoneTransform {
        translation: [x, 0.0, 0.0],
        ..NativeBoneTransform::IDENTITY
    };
    let delta = |x| NativeBoneTransform {
        scale: 0.0,
        ..at(x)
    };
    let names = vec!["bolt".to_owned(), "clip".to_owned()];
    kit.skeletons.push(NativeKitSkeleton {
        path: "rifle.vnmskel".into(),
        names: names.clone(),
        parents: vec![None; 2],
        bind: vec![at(5.0), at(4.0)],
        secondary_mounts: BTreeMap::new(),
    });
    let mut shot = kit.action_clips["reload_ak47"].clone();
    shot.secondary.push(NativePoseTrack {
        skeleton_id: 1,
        duration: 1.0,
        fps: 30.0,
        additive: true,
        frames: vec![vec![delta(0.0), delta(0.0)], vec![delta(-2.0), delta(0.0)]],
        secondary: Vec::new(),
        events: Vec::new(),
    });
    kit.action_clips.insert("shoot_ak".into(), shot);
    let rig = AnimRig::from_kit(kit).unwrap();
    let mut tracks = ActiveWeaponTracks::default();
    tracks.push("shoot_ak", 0.5, 0.5);
    let bones = rig.weapon_bones(
        Some("rifle.vnmskel"),
        &tracks,
        &names,
        &[None; 2],
        &[at(8.0), at(9.0)],
    );
    assert_eq!(bones[0].w_axis.x, 7.5);
    assert_eq!(bones[1].w_axis.x, 9.0);
    assert_eq!(bones[1].x_axis.x, 1.0);
}

#[test]
fn recorded_shot_is_seek_independent_and_does_not_rewind_at_a_new_shot() {
    use crate::{RenderAim, RenderPose, RenderPoseFrame, RenderPoseSample};

    let mut kit = synthetic_kit();
    // The wrist is solved against an independent weapon mount after aiming.
    let skel = &mut kit.skeletons[0];
    for (name, parent, translation) in [
        ("arm_upper_r", 3, [0., -6., 1.]),
        ("arm_lower_r", 8, [8., 0., -7.]),
        ("hand_r", 9, [6., 0., 2.]),
    ] {
        skel.names.push(name.into());
        skel.parents.push(Some(parent));
        skel.bind.push(NativeBoneTransform {
            translation,
            ..NativeBoneTransform::IDENTITY
        });
    }
    for frame in kit.class_clips.iter_mut().flat_map(|clip| &mut clip.frames) {
        frame.extend_from_slice(&skel.bind[8..]);
    }
    let mut peak = vec![NativeBoneTransform::IDENTITY; skel.bind.len()];
    peak[3].translation[0] = 4.0;
    kit.weapons[0].fire = Some("shoot_ak47".into());
    kit.action_clips.insert(
        "shoot_ak47".into(),
        NativePoseTrack {
            skeleton_id: 0,
            duration: 0.5,
            fps: 30.0,
            additive: true,
            frames: vec![vec![NativeBoneTransform::IDENTITY; peak.len()], peak],
            secondary: Vec::new(),
            events: Vec::new(),
        },
    );
    let rig = AnimRig::from_kit(kit).unwrap();
    let frame = |phase| RenderPoseFrame {
        samples: vec![RenderPoseSample {
            clip: "idle_rifle".into(),
            phase: 0,
            weight: u16::MAX,
        }],
        aim: Some(RenderAim {
            yaw: 43690,
            pitch: 32399,
            weapon_drop: 197,
            crouch: 0,
        }),
        fire: Some(RenderPoseSample {
            clip: "shoot_ak47".into(),
            phase,
            weight: u16::MAX,
        }),
        ..Default::default()
    };
    let packet = RenderPose {
        from: frame(32768),
        to: Some(frame(1)),
        alpha: 0.5,
        elapsed: 0.125,
    };
    let evaluate = |manager: &mut PlayerAnimManager, tick, yaw| {
        manager.update_player(
            &rig,
            &PlayerAnimInput {
                recorded_pose: Some(&packet),
                player_id: "p1",
                tick,
                tick_rate: 64.0,
                round_id: Some(1),
                alive: true,
                position: [0.0, 0.0, 12.0],
                velocity: Some([0.0, 0.0, 0.0]),
                yaw,
                pitch: -10.0,
                duck: 0.0,
                on_ground: true,
                on_ladder: false,
                planting: false,
                defusing: false,
                flashed: false,
                weapon_item: Some(7),
                weapon_name: Some("weapon_ak47"),
                weapon_action: None,
                flinch: None,
                corpse: None,
                death_age_sec: 0.0,
                death_hit_zone: crate::ragdoll::RagdollHitZone::Chest,
            },
        )
    };
    let direct = evaluate(&mut PlayerAnimManager::new(), 100.0, 30.0);
    let mut playback = PlayerAnimManager::new();
    let _ = evaluate(&mut playback, 99.0, -55.0);
    let stepped = evaluate(&mut playback, 100.0, 30.0);
    let (clip, phase) = direct.weapon_tracks.event_phase().unwrap();
    assert_eq!(clip, "shoot_ak47");
    assert!((phase - 0.75).abs() < 0.0001);
    assert!(direct.local_bones[3].translation[0] > 0.0);
    assert!(
        direct.body_yaw_deg.abs() < 1e-3,
        "30-degree eye lead must not turn the feet"
    );
    assert_eq!(direct.body_yaw_deg, stepped.body_yaw_deg);
    assert_eq!(direct.world_bones, stepped.world_bones);
    let (launch, _) = playback.last_live_pose("p1").unwrap();
    let handoff = compose_skeleton(&rig.world_skeleton().parents, launch);
    assert!(rig.arms[1].is_some());
    for (baked, live) in handoff.iter().zip(&stepped.world_bones) {
        assert!(
            baked.abs_diff_eq(*live, 1e-4),
            "ragdoll launch lost grip IK"
        );
    }
    for (a, b) in direct.local_bones.iter().zip(&stepped.local_bones) {
        assert_eq!(a.translation, b.translation);
        assert_eq!(a.rotation, b.rotation);
    }
}

#[test]
fn recorded_weapon_switch_blends_each_packet_in_model_space_over_the_moving_pelvis() {
    use crate::{RenderPose, RenderPoseFrame, RenderPoseSample};
    use glam::{Quat, Vec3};

    let mut kit = synthetic_kit();
    kit.class_clips[0].frames[0][0].rotation = Quat::from_rotation_z(0.7).to_array();
    // A different weapon owns each side of the same upper-body transition.
    // Both action clips face forward, independently of the locomotion pelvis.
    for (name, x) in [("throw_underhand_grenade", 8.0), ("draw_karambit", 20.0)] {
        let mut clip = kit.action_clips["reload_ak47"].clone();
        for (frame, offset) in clip.frames.iter_mut().zip([0.0, 4.0]) {
            frame[0].translation[2] = 23.0;
            frame[6].translation[0] = x + offset;
        }
        kit.action_clips.insert(name.into(), clip);
    }
    let rig = AnimRig::from_kit(kit).unwrap();
    let sample = |clip: &str, phase, weight| RenderPoseSample {
        clip: clip.into(),
        phase,
        weight,
    };
    let packet = |phase, draw_weight| RenderPoseFrame {
        samples: vec![sample("idle_rifle", 0, u16::MAX)],
        upper_body: vec![
            sample("throw_underhand_grenade", phase, u16::MAX - draw_weight),
            sample("draw_karambit", phase, draw_weight),
        ],
        ..Default::default()
    };
    let mut pose = RenderPose {
        from: packet(0, u16::MAX / 3),
        to: Some(packet(u16::MAX, u16::MAX / 3 * 2)),
        alpha: 0.5,
        elapsed: 0.025,
    };
    let class = NativePoseClass::Rifle;
    let mut tracks = ActiveWeaponTracks::default();
    let (local, world) = super::pose_eval::evaluate_animgraph_pose(
        &rig,
        &rig.classes[&class],
        class,
        rig.resolve_weapon_entry(Some(7), None),
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        35.0,
        0.0,
        Some(&pose),
        None,
        Some(&WeaponActionSample {
            kind: WeaponActionKind::Reload,
            age: 0.3,
            remaining: f32::INFINITY,
            hold: false,
        }),
        None,
        &mut tracks,
    );
    assert_eq!(local[0].translation[2], 38.0);
    assert!((local[6].translation[0] - 16.0).abs() < 1e-4);
    assert!(
        world[5]
            .transform_vector3(Vec3::X)
            .abs_diff_eq(Vec3::X, 1e-5)
    );
    assert_eq!(tracks.samples.len(), 4);
    let (clip, phase) = tracks.event_phase().unwrap();
    assert_eq!(clip, "throw_underhand_grenade");
    assert!((phase - 1.0 / 3.0).abs() < 1e-5);

    // Unknown assets cannot apply a partial layer or leave orphan weapon tracks.
    pose.from.upper_body[0].clip = "unavailable".into();
    let mut base = rig.world_skeleton().bind.clone();
    let mut tracks = ActiveWeaponTracks::default();
    assert!(!super::pose_eval::apply_recorded_upper_body(
        &rig,
        &mut base,
        &pose,
        &mut tracks
    ));
    assert_eq!(tracks.samples.len(), 0);
    assert_eq!(base, rig.world_skeleton().bind);

    // A valid packet may have no action, unlike an unavailable action clip.
    // Its tiny contribution near the fade endpoint cannot drive the weapon alone.
    pose.from.upper_body.clear();
    pose.alpha = 0.000_005;
    assert!(!super::pose_eval::apply_recorded_upper_body(
        &rig,
        &mut base,
        &pose,
        &mut tracks
    ));
    assert_eq!(tracks.samples.len(), 0);
    assert_eq!(base, rig.world_skeleton().bind);
    pose.alpha = 0.5;
    assert!(super::pose_eval::apply_recorded_upper_body(
        &rig,
        &mut base,
        &pose,
        &mut tracks
    ));
    assert_eq!(tracks.samples.len(), 2);
    let total = tracks.samples.iter().map(|s| s.weight).sum::<f32>();
    assert!((total - pose.alpha).abs() < 1e-5);
}

#[test]
fn recorded_drop_survives_spine_recomposition_and_diminishes_at_steep_pitch() {
    use crate::{RenderAim, RenderPose, RenderPoseFrame, RenderPoseSample};
    let rig = AnimRig::from_kit(synthetic_kit()).unwrap();
    let class = NativePoseClass::Rifle;
    let mount = rig.weapon_hand_r.unwrap();
    let position = |pitch, low, high| {
        let frame = |weapon_drop| RenderPoseFrame {
            samples: vec![RenderPoseSample {
                clip: "idle_rifle".into(),
                phase: 0,
                weight: u16::MAX,
            }],
            aim: Some(RenderAim {
                yaw: 32768,
                pitch,
                weapon_drop,
                crouch: 0,
            }),
            ..Default::default()
        };
        let pose = RenderPose {
            from: frame(low),
            to: Some(frame(high)),
            alpha: 0.5,
            elapsed: 0.05,
        };
        let (_, world) = super::pose_eval::evaluate_animgraph_pose(
            &rig,
            &rig.classes[&class],
            class,
            rig.resolve_weapon_entry(Some(7), None),
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            35.0,
            0.0,
            Some(&pose),
            None,
            None,
            None,
            &mut ActiveWeaponTracks::default(),
        );
        world[mount].w_axis.truncate()
    };
    // 127.5 is exactly zero drop, 204 represents six units.
    let delta = position(32768, 190, 218) - position(32768, 127, 128);
    assert!(
        delta.abs_diff_eq(glam::Vec3::new(-4.5, 0.0, -6.0), 0.001),
        "{delta:?}"
    );
    for pitch in [0, u16::MAX] {
        assert!(position(pitch, 190, 218).abs_diff_eq(position(pitch, 127, 128), 0.001));
    }
}

#[test]
fn animgraph2_8way_direction_stride_body_yaw_and_clip_events() {
    // 1. 8-way direction decomposition: facing +X (yaw=0), moving +X is N, moving -Y (right) is E.
    let (d_fwd, _, f_fwd) = decompose_8way_direction(200.0, 0.0, 0.0);
    assert_eq!(d_fwd, NativeDirection::N);
    assert!(f_fwd.abs() < 1e-4);
    let (d_right, _, f_right) = decompose_8way_direction(0.0, -200.0, 0.0);
    assert_eq!(d_right, NativeDirection::E);
    assert!(f_right.abs() < 1e-4);
    let (d_diag, _, _) = decompose_8way_direction(100.0, -100.0, 0.0);
    assert_eq!(d_diag, NativeDirection::Ne);

    // 2. Stateful Animgraph2 updates stride phase, blends crouch/run, and emits WPN_DROP_MAG.
    let rig = AnimRig::from_kit(synthetic_kit()).expect("build rig");
    let mut mgr = PlayerAnimManager::new();

    let p0 = mgr.update_player(
        &rig,
        &PlayerAnimInput {
            recorded_pose: None,
            player_id: "t1",
            tick: 64.0,
            tick_rate: 64.0,
            round_id: Some(1),
            alive: true,
            position: [0.0, 0.0, 0.0],
            velocity: Some([220.0, 0.0, 0.0]),
            yaw: 0.0,
            pitch: -15.0,
            duck: 0.0,
            on_ground: true,
            on_ladder: false,
            planting: false,
            defusing: false,
            flashed: false,
            weapon_item: Some(7),
            weapon_name: Some("weapon_ak47"),
            weapon_action: Some(WeaponActionSample {
                kind: WeaponActionKind::Reload,
                age: 0.3, // phase = 0.15 < 0.25
                remaining: 1.7,
                hold: false,
            }),
            flinch: None,
            corpse: None,
            death_age_sec: 0.0,
            death_hit_zone: crate::ragdoll::RagdollHitZone::Chest,
        },
    );
    assert_eq!(p0.emitted_events.len(), 0);

    let p1 = mgr.update_player(
        &rig,
        &PlayerAnimInput {
            recorded_pose: None,
            player_id: "t1",
            tick: 80.0,
            tick_rate: 64.0,
            round_id: Some(1),
            alive: true,
            position: [55.0, 0.0, 0.0],
            velocity: Some([220.0, 0.0, 0.0]),
            yaw: 0.0,
            pitch: -15.0,
            duck: 0.0,
            on_ground: true,
            on_ladder: false,
            planting: false,
            defusing: false,
            flashed: false,
            weapon_item: Some(7),
            weapon_name: Some("weapon_ak47"),
            weapon_action: Some(WeaponActionSample {
                kind: WeaponActionKind::Reload,
                age: 0.6, // phase = 0.30 crosses 0.25 -> WPN_DROP_MAG!
                remaining: 1.4,
                hold: false,
            }),
            flinch: None,
            corpse: None,
            death_age_sec: 0.0,
            death_hit_zone: crate::ragdoll::RagdollHitZone::Chest,
        },
    );
    assert_eq!(p1.emitted_events.len(), 1);
    assert_eq!(p1.emitted_events[0].event.name, "WPN_DROP_MAG");
    assert!(mgr.state("t1").unwrap().gait_cycles > 0.0);

    // 3. Backward seek resets animation state cleanly.
    mgr.sync_timeline(32.0, Some(1));
    assert!(mgr.state("t1").is_none());
}

#[test]
fn animgraph2_reload_and_bolt_fallback_phases_match_cs2_baseline() {
    let mut kit = synthetic_kit();
    let template_frames = kit.action_clips.get("reload_ak47").unwrap().frames.clone();

    // Reload clips with NO authored WPN_DROP_MAG events.
    kit.action_clips.insert(
        "reload_glock_no_ev".to_owned(),
        NativePoseTrack {
            skeleton_id: 0,
            duration: 2.0,
            fps: 30.0,
            additive: false,
            frames: template_frames.clone(),
            secondary: Vec::new(),
            events: Vec::new(),
        },
    );
    kit.action_clips.insert(
        "reload_m4_no_ev".to_owned(),
        NativePoseTrack {
            skeleton_id: 0,
            duration: 2.0,
            fps: 30.0,
            additive: false,
            frames: template_frames.clone(),
            secondary: Vec::new(),
            events: Vec::new(),
        },
    );
    kit.action_clips.insert(
        "fire_awp_no_ev".to_owned(),
        NativePoseTrack {
            skeleton_id: 0,
            duration: 1.6,
            fps: 30.0,
            additive: false,
            frames: template_frames,
            secondary: Vec::new(),
            events: Vec::new(),
        },
    );
    kit.weapons.push(NativeWeaponEntry {
        item: 4,
        name: "weapon_glock".to_owned(),
        pose_class: NativePoseClass::Pistol,
        delta: None,
        fire: None,
        reload: Some(NativeWeaponReload {
            stand: "reload_glock_no_ev".to_owned(),
            crouch: "reload_glock_no_ev".to_owned(),
        }),
        world_actions: BTreeMap::new(),
        viewmodel_actions: BTreeMap::new(),
        model: "weapons/models/glock18/weapon_pist_glock18.vmdl".to_owned(),
    });
    kit.weapons.push(NativeWeaponEntry {
        item: 16,
        name: "weapon_m4a1".to_owned(),
        pose_class: NativePoseClass::Rifle,
        delta: None,
        fire: None,
        reload: Some(NativeWeaponReload {
            stand: "reload_m4_no_ev".to_owned(),
            crouch: "reload_m4_no_ev".to_owned(),
        }),
        world_actions: BTreeMap::new(),
        viewmodel_actions: BTreeMap::new(),
        model: "weapons/models/m4a4/weapon_rif_m4a4.vmdl".to_owned(),
    });
    kit.weapons.push(NativeWeaponEntry {
        item: 9,
        name: "weapon_awp".to_owned(),
        pose_class: NativePoseClass::Rifle,
        delta: None,
        fire: Some("fire_awp_no_ev".to_owned()),
        reload: None,
        world_actions: BTreeMap::new(),
        viewmodel_actions: BTreeMap::new(),
        model: "weapons/models/awp/weapon_snip_awp.vmdl".to_owned(),
    });

    let rig = AnimRig::from_kit(kit).expect("build rig");
    assert!(
        (bolt_offset_seconds(rig.kit.action_clips.get("fire_awp_no_ev").unwrap()) - 1.6 * 0.375)
            .abs()
            < 1e-5
    );

    let mut mgr = PlayerAnimManager::new();
    let base_input =
        |player_id: &'static str, tick: f64, item: u16, kind: WeaponActionKind, age: f32| {
            PlayerAnimInput {
                recorded_pose: None,
                player_id,
                tick,
                tick_rate: 64.0,
                round_id: Some(1),
                alive: true,
                position: [0.0, 0.0, 0.0],
                velocity: Some([0.0, 0.0, 0.0]),
                yaw: 0.0,
                pitch: 0.0,
                duck: 0.0,
                on_ground: true,
                on_ladder: false,
                planting: false,
                defusing: false,
                flashed: false,
                weapon_item: Some(item),
                weapon_name: None,
                weapon_action: Some(WeaponActionSample {
                    kind,
                    age,
                    remaining: 2.0,
                    hold: false,
                }),
                flinch: None,
                corpse: None,
                death_age_sec: 0.0,
                death_hit_zone: crate::ragdoll::RagdollHitZone::Chest,
            }
        };

    // Pistol fallback drop phase = 0.16 (0.32s on 2.0s clip), magazine lifetime = 10.0s.
    let g0 = mgr.update_player(
        &rig,
        &base_input("p_glock", 10.0, 4, WeaponActionKind::Reload, 0.2),
    );
    assert_eq!(g0.emitted_events.len(), 0);
    let g1 = mgr.update_player(
        &rig,
        &base_input("p_glock", 18.0, 4, WeaponActionKind::Reload, 0.36),
    );
    assert_eq!(g1.emitted_events.len(), 1);
    assert_eq!(g1.emitted_events[0].event.name, "WPN_DROP_MAG");
    assert!((g1.emitted_events[0].event.start - FALLBACK_PISTOL_DROP_PHASE).abs() < 1e-5);
    assert!((g1.emitted_events[0].event.duration - MAGAZINE_LIFETIME_SEC).abs() < 1e-5);

    // Rifle fallback drop phase = 0.24 (0.48s on 2.0s clip).
    let m0 = mgr.update_player(
        &rig,
        &base_input("p_m4", 18.0, 16, WeaponActionKind::Reload, 0.40),
    );
    assert_eq!(m0.emitted_events.len(), 0);
    let m1 = mgr.update_player(
        &rig,
        &base_input("p_m4", 24.0, 16, WeaponActionKind::Reload, 0.52),
    );
    assert_eq!(m1.emitted_events.len(), 1);
    assert_eq!(m1.emitted_events[0].event.name, "WPN_DROP_MAG");
    assert!((m1.emitted_events[0].event.start - FALLBACK_RIFLE_DROP_PHASE).abs() < 1e-5);

    // Bolt-action sniper fallback bolt cycle phase = 0.375 (0.60s on 1.6s clip).
    let a0 = mgr.update_player(
        &rig,
        &base_input("p_awp", 24.0, 9, WeaponActionKind::Fire, 0.48),
    );
    assert_eq!(a0.emitted_events.len(), 0);
    let a1 = mgr.update_player(
        &rig,
        &base_input("p_awp", 32.0, 9, WeaponActionKind::Fire, 0.64),
    );
    assert_eq!(a1.emitted_events.len(), 1);
    assert_eq!(a1.emitted_events[0].event.name, "WPN_BOLT_CYCLE");
    assert!((a1.emitted_events[0].event.start - DEFAULT_BOLT_OFFSET_PHASE).abs() < 1e-5);
}

#[test]
fn held_weapon_mount_prefers_secondary_mount_or_wpn_over_weapon_hand_r() {
    let mut kit = synthetic_kit();
    // `synthetic_kit` already has `weapon_hand_r` (6) and `weapon_hand_l` (7); add `wpn` (8)
    // and map secondary skeleton 42 to `weapon_hand_l` (7).
    let world = kit.skeletons.first_mut().expect("world skel");
    let wpn_idx = world.names.len();
    world.names.push("wpn".to_owned());
    world.parents.push(Some(0));
    world.bind.push(NativeBoneTransform::IDENTITY);
    let hand_r_idx = 6;
    let alt_mount_idx = 7;
    let c4_rig_id = kit.skeletons.len();
    kit.skeletons[0]
        .secondary_mounts
        .insert(c4_rig_id, alt_mount_idx);

    kit.skeletons.push(NativeKitSkeleton {
        path: "weapons/rigs/c4.vmdl".to_owned(),
        names: vec!["root".to_owned()],
        parents: vec![None],
        bind: vec![NativeBoneTransform::IDENTITY],
        secondary_mounts: BTreeMap::new(),
    });

    let rig = AnimRig::from_kit(kit).expect("build rig");
    assert_eq!(rig.wpn_bone, Some(wpn_idx));
    assert_eq!(rig.weapon_hand_r, Some(hand_r_idx));
    // Standard rifle without a custom secondary_mount resolves to `wpn`, never `weapon_hand_r`.
    assert_eq!(rig.held_weapon_mount_bone(None), Some(wpn_idx));
    assert_eq!(
        rig.held_weapon_mount_bone(Some("weapons/rigs/unmapped_rifle.vmdl")),
        Some(wpn_idx)
    );
    // Rig with an authored secondary_mount resolves to its authored bone.
    assert_eq!(
        rig.held_weapon_mount_bone(Some("weapons/rigs/c4.vmdl")),
        Some(alt_mount_idx)
    );
}

#[test]
fn stair_climb_stays_grounded_live_pose_persists_and_flinch_direction_resolves() {
    let rig = AnimRig::from_kit(synthetic_kit()).expect("build rig");
    let mut mgr = PlayerAnimManager::new();
    // Running up stairs/ramps can have upward vz > 140 while still grounded; must NOT trigger Jump.
    let pose = mgr.update_player(
        &rig,
        &PlayerAnimInput {
            recorded_pose: None,
            player_id: "p1",
            tick: 100.0,
            tick_rate: 64.0,
            round_id: Some(1),
            alive: true,
            position: [0.0, 0.0, 12.0],
            velocity: Some([180.0, 0.0, 165.0]),
            yaw: 45.0,
            pitch: -10.0,
            duck: 0.0,
            on_ground: true,
            on_ladder: false,
            planting: false,
            defusing: false,
            flashed: false,
            weapon_item: Some(7),
            weapon_name: Some("weapon_ak47"),
            weapon_action: None,
            flinch: None,
            corpse: None,
            death_age_sec: 0.0,
            death_hit_zone: crate::ragdoll::RagdollHitZone::Chest,
        },
    );
    assert_ne!(pose.active_action, Some(PlayerActionKind::Jump));
    let (live_local, live_yaw) = mgr.last_live_pose("p1").expect("live pose cached");
    assert_eq!(live_local.len(), pose.local_bones.len());
    assert!((live_yaw - pose.body_yaw_deg).abs() < 1e-4);

    assert_eq!(
        FlinchDirection::from_relative_angle_deg(0.0),
        FlinchDirection::Front
    );
    assert_eq!(
        FlinchDirection::from_relative_angle_deg(170.0),
        FlinchDirection::Rear
    );
    assert_eq!(
        FlinchDirection::from_relative_angle_deg(90.0),
        FlinchDirection::Left
    );
    assert_eq!(
        FlinchDirection::from_relative_angle_deg(-90.0),
        FlinchDirection::Right
    );
}
