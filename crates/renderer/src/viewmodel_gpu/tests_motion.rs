//! Weapon movement, angular velocity, recoil scale, and eye height tests.

use glam::Vec3;

use super::*;

fn input(tick: f64, yaw: f32) -> ViewmodelMotionInput<'static> {
    ViewmodelMotionInput {
        player_id: "pov",
        tick,
        tick_rate: 64.0,
        frame_sec: 0.0,
        yaw_deg: yaw,
        pitch_deg: 0.0,
        packet_turn_deg: None,
        horizontal_velocity: [0.0, 0.0],
        left_handed: false,
        stride_phase: None,
        vertical_speed: 0.0,
        on_ground: true,
    }
}

#[test]
fn stride_is_sampled_from_the_replay_even_if_the_viewport_starts_mid_step() {
    let mut walk = input(170., 0.);
    walk.horizontal_velocity = [250., 0.];
    walk.stride_phase = Some(0.25);
    let mut motion = ViewmodelMotionState::default();
    let first = motion.step(&walk);
    assert!(first.offset.abs_diff_eq(Vec3::new(-0.15, -0.5, 1.9), 1e-5));
    assert_eq!(motion.step(&walk), first);
    walk.tick = 120.;
    walk.stride_phase = Some(0.75);
    let seek = motion.step(&walk);
    assert!(seek.offset.abs_diff_eq(Vec3::new(0.15, -0.5, 2.1), 1e-5));
}

#[test]
fn movement_uses_the_camera_basis_and_mirrors_only_the_lateral_axes() {
    let pose = |velocity, yaw, left_handed| {
        let mut player = input(10.0, yaw);
        player.horizontal_velocity = velocity;
        player.left_handed = left_handed;
        ViewmodelMotionState::default().step(&player)
    };
    let forward = pose([160., 0.], 0., false);
    let back = pose([-160., 0.], 0., false);
    let side = pose([160., 0.], 90., false);
    let mirrored = pose([160., 0.], 90., true);
    assert_eq!(forward, back);
    assert!(forward.offset.abs_diff_eq(Vec3::new(0., -0.32, 1.28), 1e-6));
    assert!(side.offset.abs_diff_eq(Vec3::new(0.256, -0.32, 0.), 1e-6));
    assert_eq!(mirrored.offset.x, -side.offset.x);
    assert_eq!(mirrored.rotation.y, -side.rotation.y);
    assert_eq!(mirrored.rotation.z, -side.rotation.z);
    assert_eq!(mirrored.offset.y, side.offset.y);
    assert_eq!(mirrored.rotation.x, side.rotation.x);
}

#[test]
fn movement_settles_on_a_cut_and_freezes_while_paused() {
    let mut motion = ViewmodelMotionState::default();
    let mut walk = input(10.0, 0.0);
    walk.horizontal_velocity = [215.0, 0.0];
    let moving = motion.step(&walk);
    let stop = input(11.0, 0.0);
    let paused = motion.step(&stop);
    assert!(paused.offset.z < moving.offset.z && paused.offset.z > 0.);
    assert_eq!(motion.step(&stop), paused);
    assert_eq!(
        motion.step(&input(300.0, 0.0)),
        ViewmodelBobAndSway::default()
    );
    assert_eq!(motion.step(&walk), moving);
}

#[test]
fn horizontal_speed_comes_from_the_weapon_relative_stride_and_filters_twice() {
    let mut motion = ViewmodelMotionState::default();
    let mut player = input(100., 0.);
    player.stride_phase = Some(0.9375);
    motion.step(&player);
    // Forty milliseconds at the equipped rifle's 225 u/s limit wraps the
    // cycle. A long frame filters the normalized speed twice with weight 0.8.
    player.tick += 0.04 * 64.;
    player.horizontal_velocity = [225., 0.];
    player.stride_phase = Some(0.);
    let first = motion.step(&player);
    assert!(first.offset.abs_diff_eq(Vec3::new(0., -0.32, 1.28), 1e-5));
    assert_eq!(motion.step(&player), first);
}

#[test]
fn air_drop_tracks_ground_contact_and_decays_on_landing() {
    let mut motion = ViewmodelMotionState::default();
    let mut player = input(100., 0.);
    player.frame_sec = 1. / 30.;
    motion.step(&player);
    player.on_ground = false;
    for i in 1..=22 {
        player.tick = 100. + f64::from(i) * 64. / 30.;
        player.vertical_speed = 270. - i as f32 * 26.;
        let pose = motion.step(&player);
        assert!((pose.offset.y + 0.04 * (i.min(20) as f32)).abs() < 1e-5);
        assert_eq!(motion.step(&player), pose);
    }
    player.on_ground = true;
    player.tick += 0.5 * 64. / 30.;
    let half_frame = motion.step(&player);
    assert!((half_frame.offset.y + 0.78).abs() < 1e-5);
    assert!(half_frame.rotation.x > 0.);
    player.tick += 64. / 30.;
    assert!((motion.step(&player).offset.y + 0.74).abs() < 1e-5);
}

#[test]
fn packet_turn_drives_look_lag_at_presentation_rate_even_while_the_camera_is_still() {
    let mut motion = ViewmodelMotionState::default();
    let mut step = input(100., 0.);
    motion.step(&step);
    step.packet_turn_deg = Some([12., 0.]);
    let mut lag = 0.0_f32;
    for tick in [100.5, 101., 101.5] {
        step.tick = tick;
        lag += (12. / 0.0625 * 0.075 - lag) * (15. / 128.);
        let angle = lag.to_radians();
        let actual = motion.step(&step);
        assert!(
            actual
                .offset
                .abs_diff_eq(Vec3::new(angle.sin(), 0., 1. - angle.cos()), 1e-5)
        );
        assert_eq!(motion.step(&step), actual);
    }
    step.tick = 80.;
    assert_eq!(motion.step(&step).offset, Vec3::ZERO);
}

#[test]
fn look_lag_uses_the_angular_rate_and_resets_on_seek_and_camera_cut() {
    let mut motion = ViewmodelMotionState::default();
    let _ = motion.step(&input(100.0, 0.0));
    let first = motion.step(&input(104.0, 12.0));
    // 12 degrees in 1/16 s, times the 15/s filter and 75 ms lag.
    let lag = 13.5_f32.to_radians();
    assert!(
        first
            .offset
            .abs_diff_eq(Vec3::new(lag.sin(), 0., 1. - lag.cos()), 1e-5)
    );
    let mut prev = first.offset.x;
    for i in 1..=6 {
        let held = motion.step(&input(104.0 + 4.0 * f64::from(i), 12.0));
        assert!(held.offset.x < prev && held.offset.x > 0., "{held:?}");
        prev = held.offset.x;
    }
    let _ = motion.step(&input(400.0, 12.0));
    let seek = motion.step(&input(50.0, 40.0));
    assert_eq!(seek.offset, Vec3::ZERO);
    assert_eq!(motion.look_sway(), [0., 0.]);
    let cut = motion.step(&input(54.0, 150.0));
    assert_eq!(cut.offset, Vec3::ZERO);
    let mut other = input(58.0, 175.0);
    other.player_id = "other";
    assert_eq!(motion.step(&other).offset, Vec3::ZERO);
}

#[test]
fn aim_rate_interpolates_across_the_yaw_wrap() {
    let mut motion = ViewmodelMotionState::default();
    motion.step(&input(90., 175.));
    motion.step(&input(93., 178.));
    let turned = motion.step(&input(96., -179.));
    let mut other = ViewmodelMotionState::default();
    other.step(&input(90., 0.));
    other.step(&input(93., 3.));
    assert!(
        turned
            .offset
            .abs_diff_eq(other.step(&input(96., 6.)).offset, 1e-6)
    );
    assert!(turned.offset.x > 0.);
}

#[test]
fn weapon_recoil_scale_kicks_pov_camera_with_view_punch() {
    assert_eq!(WEAPON_RECOIL_SCALE, 2.0);
    let (yaw, pitch, roll) = solve_pov_camera_angles(10.0, 5.0, [-1.0, 0.5], [-0.5, 0.2, 1.0]);
    assert!((pitch - 3.6).abs() < 1e-5, "pitch={pitch}");
    assert!((yaw - 10.65).abs() < 1e-5, "yaw={yaw}");
    assert!((roll - 1.0).abs() < 1e-6);
    let (wrapped, clamped, _) = solve_pov_camera_angles(179.0, 89.0, [10.0, 2.0], [0.0; 3]);
    assert!(
        (wrapped + 179.2).abs() < 1e-4 && (clamped - 89.9).abs() < 1e-4,
        "{wrapped} {clamped}"
    );
}

#[test]
fn duck_eye_height_is_eased_between_cs2_view_offsets() {
    assert!((cs2_duck_eye_height(0.0) - 64.093_81).abs() < 1e-5);
    assert!((cs2_duck_eye_height(1.0) - 46.044_968).abs() < 1e-5);
    let mid = f32::midpoint(CS2_EYE_HEIGHT_STANDING, CS2_EYE_HEIGHT_DUCKED);
    assert!((cs2_duck_eye_height(0.5) - mid).abs() < 1e-4);
    let linear_quarter =
        CS2_EYE_HEIGHT_STANDING + 0.25 * (CS2_EYE_HEIGHT_DUCKED - CS2_EYE_HEIGHT_STANDING);
    assert!(
        cs2_duck_eye_height(0.25) > linear_quarter,
        "ease-in from standing"
    );
}

#[test]
fn pov_preserves_networked_eye_height_below_the_flat_ground_crouch() {
    // Mirage R2 crouch during the MP7 spray and R16 crouch on a rising slope.
    for height in [44.593_75, 29.078_125, 50.0, 64.093_81] {
        assert_eq!(solve_pov_eye_height(1.0, Some(height)), height);
    }
    for invalid in [0.0, 129.0, f32::NAN] {
        assert!((solve_pov_eye_height(1.0, Some(invalid)) - CS2_EYE_HEIGHT_DUCKED).abs() < 1e-5);
    }
    assert!((solve_pov_eye_height(f32::NAN, None) - CS2_EYE_HEIGHT_STANDING).abs() < 1e-5);
}

#[test]
fn inspection_blends_from_the_advancing_draw_for_both_skeletons() {
    use super::helpers::{blend_local, inspection_timing};
    use vibe_cs_source_assets::{NativeBoneTransform, NativeClipEvent, NativePoseTrack};

    let bone = |x| NativeBoneTransform {
        translation: [x, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
    };
    let source = NativePoseTrack {
        skeleton_id: 1,
        duration: 1.0,
        fps: 30.0,
        additive: false,
        frames: Vec::new(),
        secondary: Vec::new(),
        events: vec![NativeClipEvent {
            class: "CNmIDEvent".to_owned(),
            name: "WPN_INSPECT_USE_DRAW_VERSION".to_owned(),
            start: 0.0,
            duration: 8.0 / 30.0,
            strings: std::collections::BTreeMap::new(),
        }],
    };
    let later = Some((&source, 0.3));
    let mid = inspection_timing(Some(507), later, 0.325).1.unwrap();
    assert_eq!(mid, 0.5);
    let mut current = [bone(2.0), bone(4.0)];
    blend_local(&mut current, &[bone(0.0), bone(1.0)], mid);
    assert_eq!(current[0].translation[0], 1.0);
    assert_eq!(current[1].translation[0], 2.5);
    assert_eq!(inspection_timing(Some(507), None, 0.325).1, None);
    assert_eq!(inspection_timing(Some(507), later, 0.65).1, None);
    assert_eq!(inspection_timing(Some(515), later, 0.2).1, None);

    // An inspection starting on the last draw-event frame carries the
    // source time into the target, including on a seek past the fade.
    for frame in 1..=104 {
        let elapsed = frame as f32 / 30.0;
        let draw = (frame + 8) as f32 / 30.0;
        let (age, weight) = inspection_timing(Some(507), Some((&source, 8.0 / 30.0)), elapsed);
        assert!((age - draw - 0.18).abs() < 1e-6);
        assert_eq!(weight, (frame < 6).then_some(elapsed / 0.2));
    }
}

#[test]
fn pov_molotov_wick_light_and_viewmodel_branch_crossfade() {
    use super::helpers::ViewmodelPoseBlend;
    use super::pov_molotov_wick_light;
    use vibe_cs_source_assets::NativeBoneTransform;

    let eye = Vec3::new(0.0, 64.0, 0.0);
    let wick = Vec3::new(14.0, 58.0, -18.0);
    let light = pov_molotov_wick_light(wick, eye, 0.5);
    assert!(light.color.x > light.color.z && light.intensity > 1.0);
    assert!((light.position - wick).dot(eye - wick) > 0.0);

    let mut blend = ViewmodelPoseBlend::default();
    let mut cur = vec![NativeBoneTransform {
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
    }];
    blend.apply(Some(46), "pullpin", 1.0, &mut cur, 0.1);
    let mut target = vec![NativeBoneTransform {
        translation: [10.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
    }];
    blend.apply(Some(46), "throw_overhand", 1.03, &mut target, 0.1);
    assert!(target[0].translation[0] > 0.5 && target[0].translation[0] < 9.5);
    let mut switched = vec![NativeBoneTransform {
        translation: [20.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
    }];
    blend.apply(Some(7), "draw", 1.04, &mut switched, 0.1);
    assert!((switched[0].translation[0] - 20.0).abs() < 1e-4);
}
