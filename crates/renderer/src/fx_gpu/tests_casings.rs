use glam::{Mat4, Vec3};

use super::*;

const DEAGLE: vibe_cs_source_assets::NativeCasingEvent = vibe_cs_source_assets::NativeCasingEvent {
    profile: "casingDeagle",
    start_sec: 0.,
    attachment: "shell_eject",
};

fn shot(seed: u32, eject: Option<Mat4>) -> FireEvent {
    FireEvent {
        age_sec: 0.0,
        newly_emitted: true,
        pov: None,
        weapon_item_def: Some(7),
        muzzle_pos_world: Vec3::new(0.0, 48.0, 0.0),
        muzzle_forward: Vec3::NEG_Z,
        muzzle_right: Vec3::X,
        muzzle_up: Vec3::Y,
        suppressed: false,
        seed,
        eject: eject.map(|transform| EjectionPort {
            event: DEAGLE,
            transform,
        }),
    }
}

#[test]
fn brass_ejects_from_weapon_eject_attachment_with_breech_fallback() {
    let attach = Mat4::from_translation(Vec3::new(3.0, 50.0, -6.0));
    let (pos, kick) = brass_eject_origin(&shot(1, Some(attach)));
    assert!((pos - Vec3::new(3.0, 50.0, -6.0)).length() < 1e-4);
    assert!(kick.dot(Vec3::X) > 0.9);
    let (fallback, _) = brass_eject_origin(&shot(1, None));
    assert!((fallback - Vec3::new(2.2, 49.0, 14.0)).length() < 1e-3);
    let mut left = shot(1, Some(attach));
    left.eject.as_mut().unwrap().event.attachment = "shell_eject2";
    let (pos, kick) = brass_eject_origin(&left);
    assert_eq!(pos, attach.w_axis.truncate());
    assert_eq!(kick, Vec3::NEG_X);
}

#[test]
fn delayed_brass_uses_the_live_port_once_and_integrates_only_since_birth() {
    let gpu = crate::gpu::GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    fx.profiles.0.insert(
        "casingDeagle".into(),
        serde_json::from_value(serde_json::json!({
            "birth_times": [0.04], "fade_out_absolute": false,
            "velocity": [[250., 10., 60.], [250., 10., 60.]],
            "casing_yaw_degrees": [30., 30.], "rotation_rate": [3600., 3600.],
            "gravity": [0., 0., -600.], "drag": 0.05,
            "radius": [1.5, 1.5], "casing_model": 0
        }))
        .unwrap(),
    );
    let mut event = shot(42, Some(Mat4::IDENTITY));
    event.weapon_item_def = Some(1);
    event.pov = Some(ProjectedMuzzle {
        position: Vec3::ZERO,
        axis: Vec3::NEG_Z,
        radius_scale: 1.5,
    });
    let origin = Vec3::new(6., 20., -10.);
    let mut frame = CombatFrameInput {
        round_index: 1,
        tick: 100.,
        tick_rate: 64.,
        fire_events: vec![event],
        ..Default::default()
    };
    for (fps, phase) in [
        (30., 0.09),
        (30., 0.97),
        (60., 0.41),
        (120., 0.54),
        (144., 0.97),
        (240., 0.97),
    ] {
        fx.reset();
        let interval = 1. / fps;
        frame.capture_frame_sec = interval;
        let mut index = 0;
        loop {
            let age = (index as f32 + phase) * interval;
            let presented = (index + 1) as f32 * interval;
            frame.tick = 100. + f64::from(age) * frame.tick_rate;
            let ev = &mut frame.fire_events[0];
            ev.newly_emitted = index == 0;
            ev.age_sec = age;
            ev.eject.as_mut().unwrap().transform = if presented < 0.04 {
                Mat4::IDENTITY
            } else {
                Mat4::from_cols(
                    Vec3::X.extend(0.),
                    Vec3::NEG_Z.extend(0.),
                    Vec3::Y.extend(0.),
                    origin.extend(1.),
                )
            };
            let timing = fx.eject_timing(
                DEAGLE,
                100.,
                frame.tick,
                frame.tick_rate,
                ev.newly_emitted,
                interval,
            );
            assert_eq!(
                timing.map(|(delay, _)| delay),
                (presented >= 0.04).then_some(0.04)
            );
            fx.step(&frame, None);
            if presented < 0.04 {
                assert!(fx.casings_and_mags.is_empty());
                index += 1;
                continue;
            }
            let [body] = fx.casings_and_mags.as_slice() else {
                panic!("expected exactly one ejection at {fps} fps");
            };
            let elapsed = presented - 0.04;
            assert!((timing.unwrap().1 - elapsed).abs() < 1e-6);
            assert!((body.age - elapsed).abs() < 1e-6);
            assert!(body.pos.x > origin.x && body.pos.x <= origin.x + 250. * elapsed);
            assert!(body.pos.z < origin.z && body.pos.y > origin.y);
            assert_eq!(body.gravity, 600.);
            assert_eq!(body.drag, 1.5);
            assert_eq!(body.metalness, 1.);
            assert_eq!(body.casing.unwrap().model, 0);
            // Port -Y points along +Z. The normal spins at the authored
            // rate while the model retains 30 degrees of local yaw.
            assert!((body.ang_vel.y.abs().to_degrees() - 3600.).abs() < 1e-3);
            let normal = glam::Quat::from_rotation_y(body.ang_vel.y * elapsed) * Vec3::Z;
            assert!((body.rot * Vec3::Y).abs_diff_eq(normal, 1e-5));
            let axis = body.model_rotation() * Vec3::X;
            assert!((axis.dot(normal) - 30_f32.to_radians().cos()).abs() < 1e-5);
            let mut resting = body.clone();
            resting.settled = true;
            assert!((resting.model_rotation() * Vec3::X).y.abs() < 1e-5);
            assert_eq!(body.scale, Vec3::splat(1.5));
            assert_eq!(body.radius, fx.casing_meshes[0].radius * 1.5);
            let pos = body.pos;
            let rot = body.rot;
            assert_eq!(
                fx.eject_timing(DEAGLE, 100., frame.tick, frame.tick_rate, false, interval),
                None
            );
            fx.step(&frame, None);
            assert_eq!(fx.casings_and_mags.len(), 1);
            assert_eq!(fx.casings_and_mags[0].pos, pos);
            fx.reset();
            frame.fire_events[0].newly_emitted = true;
            assert_eq!(
                fx.eject_timing(DEAGLE, 100., frame.tick, frame.tick_rate, true, interval),
                timing
            );
            fx.step(&frame, None);
            assert_eq!(fx.casings_and_mags[0].pos, pos);
            assert_eq!(fx.casings_and_mags[0].rot, rot);
            frame.fire_events[0].newly_emitted = false;
            let mut last = pos;
            for n in 1..=6 {
                frame.tick += f64::from(interval) * frame.tick_rate;
                frame.fire_events[0].age_sec += interval;
                fx.step(&frame, None);
                let [body] = fx.casings_and_mags.as_slice() else {
                    panic!("duplicate ejection at {fps} fps");
                };
                // Each exposure advances the case, including those between
                // physics steps. Rotation follows the same release clock.
                assert!(body.pos.x - last.x > 125. * interval, "{fps} fps frame {n}");
                last = body.pos;
                let time = elapsed + n as f32 * interval;
                let normal = glam::Quat::from_rotation_y(body.ang_vel.y * time) * Vec3::Z;
                assert!((body.rot * Vec3::Y).abs_diff_eq(normal, 1e-5));
            }
            let continuous = fx.casings_and_mags[0].clone();
            fx.reset();
            frame.fire_events[0].newly_emitted = true;
            fx.step(&frame, None);
            assert_eq!(fx.casings_and_mags.len(), 1);
            let direct = &fx.casings_and_mags[0];
            assert!(direct.pos.abs_diff_eq(continuous.pos, 5e-5));
            assert!(direct.rot.abs_diff_eq(continuous.rot, 1e-5));
            assert_eq!(direct.vel, continuous.vel);
            break;
        }
    }
    // The same packet without a first-person shoot track uses its fractional
    // event time, even when the renderer is exporting at a fixed frame rate.
    fx.reset();
    frame.capture_frame_sec = 1. / 30.;
    frame.fire_events[0].pov = None;
    for (index, age) in [0.003_f32, 0.036, 0.069].into_iter().enumerate() {
        frame.tick = 100. + f64::from(age) * frame.tick_rate;
        frame.fire_events[0].newly_emitted = index == 0;
        frame.fire_events[0].age_sec = age;
        fx.step(&frame, None);
        assert_eq!(fx.casings_and_mags.len(), usize::from(index == 2));
    }
    assert!((fx.casings_and_mags[0].age - 0.029).abs() < 1e-6);
}

#[test]
fn settled_brass_persists_for_the_round_in_a_bounded_ring() {
    let gpu = crate::gpu::GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let mut frame = CombatFrameInput {
        tick: 100.0,
        tick_rate: 64.0,
        ..Default::default()
    };
    for i in 0..(MAX_ROUND_CASINGS as u32 + 40) {
        frame.tick = 100.0 + f64::from(i);
        frame.fire_events = vec![shot(i + 1, None)];
        fx.step(&frame, None);
    }
    assert_eq!(
        fx.casings_and_mags().len(),
        MAX_ROUND_CASINGS,
        "ring is bounded"
    );

    // Long after the shots (well past the old 1.8 s brass life) casings are still there.
    frame.fire_events.clear();
    for i in 0..64 * 6 {
        frame.tick += 1.0;
        let _ = i;
        fx.step(&frame, None);
    }
    assert_eq!(
        fx.casings_and_mags().len(),
        MAX_ROUND_CASINGS,
        "brass persists for the round"
    );

    // Backward seek / round change clears the round's brass.
    frame.tick = 10.0;
    fx.step(&frame, None);
    assert!(fx.casings_and_mags().is_empty());
}

#[test]
fn unprofiled_brass_and_mags_fall_with_source_sv_gravity() {
    let gpu = crate::gpu::GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    for is_mag in [false, true] {
        fx.casings_and_mags.clear();
        fx.push_round_casing(RigidBodyProp {
            pos: Vec3::new(0.0, 64.0, 0.0),
            vel: Vec3::ZERO,
            gravity: 800.,
            drag: 0.,
            rot: glam::Quat::IDENTITY,
            fixed_pose: None,
            ang_vel: Vec3::ZERO,
            radius: 0.72,
            scale: Vec3::ONE,
            age: 0.0,
            life: f32::INFINITY,
            bounces: 0,
            settled: false,
            color: [0.82, 0.64, 0.24, 1.0],
            metalness: 0.92,
            roughness: 0.28,
            casing: (!is_mag).then_some(CasingPose { model: 0, yaw: 0. }),
        });
        // One fixed 60 Hz step: `v_y = -sv_gravity * dt` for brass and magazines alike.
        fx.step_casings_60hz(0.02, None);
        let vy = fx.casings_and_mags()[0].vel.y;
        assert!((vy + 800.0 / 60.0).abs() < 1e-3, "is_mag={is_mag} vy={vy}");
    }
}
