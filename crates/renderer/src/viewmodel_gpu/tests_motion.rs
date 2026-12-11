//! CS2 `cl_bob*` bob, exponential look lag, `weapon_recoil_scale`, eased duck eye height, and POV
//! muzzle light unit tests.

use std::f32::consts::PI;

use glam::Vec3;

use super::*;

fn input(tick: f64, yaw: f32) -> ViewmodelMotionInput<'static> {
    ViewmodelMotionInput {
        player_id: "pov",
        tick,
        tick_rate: 64.0,
        wall_dt_sec: 0.0,
        yaw_deg: yaw,
        pitch_deg: 0.0,
        horizontal_speed: 0.0,
        vertical_speed: 0.0,
        on_ground: true,
        duck: 0.0,
    }
}

#[test]
fn cl_bobcycle_phase_and_amplitudes_match_cs2_cvars() {
    assert_eq!((CL_BOBCYCLE, CL_BOBUP, CL_BOBAMT_LAT, CL_BOBAMT_VERT), (0.98, 0.5, 0.40, 0.25));
    assert!(cs2_bob_phase(0.0, CL_BOBCYCLE).abs() < 1e-6);
    assert!((cs2_bob_phase(CL_BOBCYCLE * CL_BOBUP, CL_BOBCYCLE) - PI).abs() < 1e-4);
    assert!((cs2_bob_phase(CL_BOBCYCLE * 0.75, CL_BOBCYCLE) - 1.5 * PI).abs() < 1e-4);

    // No bob when stationary; vertical repeats every cl_bobcycle, lateral every 2 * cl_bobcycle.
    assert_eq!(cs2_viewmodel_bob(0.37, 0.0), (0.0, 0.0));
    let (v0, l0) = cs2_viewmodel_bob(0.21, 250.0);
    let (v1, _) = cs2_viewmodel_bob(0.21 + CL_BOBCYCLE, 250.0);
    let (_, l2) = cs2_viewmodel_bob(0.21 + 2.0 * CL_BOBCYCLE, 250.0);
    assert!((v0 - v1).abs() < 1e-4 && (l0 - l2).abs() < 1e-4);
    let (peak_v, peak_l) = cs2_viewmodel_bob(CL_BOBCYCLE * 0.25, 320.0);
    assert!((peak_v - 1.6 * CL_BOBAMT_VERT).abs() < 1e-3, "peak_v={peak_v}");
    assert!(peak_l > 0.0 && peak_l <= 4.0 * CL_BOBAMT_LAT);
}

#[test]
fn grounded_speed_drives_bob_and_airborne_freezes_it() {
    let mut motion = ViewmodelMotionState::default();
    let mut walk = input(10.0, 0.0);
    walk.horizontal_speed = 250.0;
    let _ = motion.step(&walk);
    walk.tick = 26.0;
    let grounded = motion.step(&walk);
    assert!(grounded.x.abs() > 0.05 && grounded.z.abs() > 0.0, "{grounded:?}");

    let mut air = walk;
    air.on_ground = false;
    air.tick = 42.0;
    let airborne = motion.step(&air);
    assert!(airborne.x.abs() < 1e-6 && airborne.z.abs() < 1e-6, "{airborne:?}");
}

#[test]
fn look_lag_is_exponential_and_resets_on_seek_and_camera_cut() {
    let mut motion = ViewmodelMotionState::default();
    let _ = motion.step(&input(100.0, 0.0));
    let first = motion.step(&input(104.0, 12.0));
    assert!(first.x > 0.05, "turning left trails the viewmodel right: {first:?}");
    let mut prev = first.x;
    for i in 1..=6 {
        let held = motion.step(&input(104.0 + 4.0 * f64::from(i), 12.0));
        assert!(held.x < prev && held.x > 0.0, "lag must decay monotonically: {held:?}");
        prev = held.x;
    }
    let settled = (0..40).fold(prev, |_, i| motion.step(&input(130.0 + 4.0 * f64::from(i), 12.0)).x);
    assert!(settled.abs() < 1e-3, "settled={settled}");

    // Backward seek: lag snaps to the view instead of swinging.
    let _ = motion.step(&input(400.0, 12.0));
    let seek = motion.step(&input(50.0, 40.0));
    assert!(seek.x.abs() < 1e-6 && motion.look_sway() == [0.0, 0.0], "{seek:?}");
    // Camera cut (> 60 degrees in one frame) also snaps.
    let cut = motion.step(&input(54.0, 150.0));
    assert!(cut.x.abs() < 1e-6, "{cut:?}");
    // Player switch snaps.
    let mut other = input(58.0, 175.0);
    other.player_id = "other";
    assert!(motion.step(&other).x.abs() < 1e-6);
}

#[test]
fn weapon_recoil_scale_kicks_pov_camera_with_view_punch() {
    assert_eq!(WEAPON_RECOIL_SCALE, 2.0);
    let (yaw, pitch, roll) = solve_pov_camera_angles(10.0, 5.0, [-1.0, 0.5], [-0.5, 0.2, 1.0]);
    assert!((pitch - 2.5).abs() < 1e-5, "pitch={pitch}");
    assert!((yaw - 11.2).abs() < 1e-5, "yaw={yaw}");
    assert!((roll - 1.0).abs() < 1e-6);
    let (wrapped, clamped, _) = solve_pov_camera_angles(179.0, 89.0, [10.0, 1.0], [0.0; 3]);
    assert!((wrapped + 179.0).abs() < 1e-4 && (clamped - 89.9).abs() < 1e-4, "{wrapped} {clamped}");
}

#[test]
fn duck_eye_height_is_eased_between_cs2_view_offsets() {
    assert!((cs2_duck_eye_height(0.0) - 64.093_81).abs() < 1e-5);
    assert!((cs2_duck_eye_height(1.0) - 46.044_968).abs() < 1e-5);
    let mid = f32::midpoint(CS2_EYE_HEIGHT_STANDING, CS2_EYE_HEIGHT_DUCKED);
    assert!((cs2_duck_eye_height(0.5) - mid).abs() < 1e-4);
    let linear_quarter = CS2_EYE_HEIGHT_STANDING + 0.25 * (CS2_EYE_HEIGHT_DUCKED - CS2_EYE_HEIGHT_STANDING);
    assert!(cs2_duck_eye_height(0.25) > linear_quarter, "ease-in from standing");
    // Networked view offsets in 45.5..=65.0 win (including the official standing value).
    assert_eq!(solve_pov_eye_height(1.0, Some(64.093_81)), 64.093_81);
    assert_eq!(solve_pov_eye_height(0.0, Some(50.0)), 50.0);
    assert!((solve_pov_eye_height(1.0, Some(12.0)) - CS2_EYE_HEIGHT_DUCKED).abs() < 1e-5);
    assert!((solve_pov_eye_height(f32::NAN, None) - CS2_EYE_HEIGHT_STANDING).abs() < 1e-5);
}

#[test]
fn pov_muzzle_flash_light_is_short_lived_warm_and_pulled_toward_eye() {
    let muzzle = Vec3::new(30.0, 60.0, 0.0);
    let eye = Vec3::new(0.0, 64.0, 0.0);
    let light = pov_muzzle_flash_light(muzzle, eye, 0.005, false, false).expect("fresh shot lights");
    // uweapon_muzflsh_fakelight radius 160 x m_flRadiusMultiplier 0.5.
    assert!(light.intensity > 4.0 && (light.radius - 80.0).abs() < 1e-6);
    assert!(light.color.x > light.color.y && light.color.y > light.color.z, "warm");
    assert!(light.position.distance(eye) < muzzle.distance(eye));
    let sniper = pov_muzzle_flash_light(muzzle, eye, 0.005, false, true).expect("bolt action");
    assert!(sniper.intensity > light.intensity);
    let silenced = pov_muzzle_flash_light(muzzle, eye, 0.005, true, false).expect("silenced");
    assert!(silenced.intensity < 1.0);
    assert!(pov_muzzle_flash_light(muzzle, eye, 0.2, false, false).is_none());
    assert!(pov_muzzle_flash_light(muzzle, eye, -0.01, false, false).is_none());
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

#[test]
fn muzzle_fakelight_matches_vpk_values() {
    use crate::shadows_gpu::DynamicPointLight;
    let p = Vec3::ZERO;
    let l = DynamicPointLight::muzzle_flash(p, 0.0, false, false).expect("lit at t=0");
    assert!((l.radius - 80.0).abs() < 1e-6);
    let srgb = |c: f32| ((c / 255.0 + 0.055) / 1.055).powf(2.4);
    let want = Vec3::new(srgb(226.0), srgb(125.0), srgb(37.0));
    assert!((l.color - want).abs().max_element() < 1e-4);
    assert!(DynamicPointLight::muzzle_flash(p, 0.049, false, false).is_some());
    assert!(DynamicPointLight::muzzle_flash(p, 0.05, false, false).is_none());
}
