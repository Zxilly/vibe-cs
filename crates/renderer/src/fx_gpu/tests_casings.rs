use glam::{Mat4, Vec3};

use super::*;

fn shot(seed: u32, eject: Option<Mat4>) -> FireEvent {
    FireEvent {
        age_sec: 0.0,
        newly_emitted: true,
        pov: None,
        weapon: "weapon_ak47".to_owned(),
        muzzle_pos_world: Vec3::new(0.0, 48.0, 0.0),
        muzzle_forward: Vec3::NEG_Z,
        muzzle_right: Vec3::X,
        muzzle_up: Vec3::Y,
        suppressed: false,
        is_sniper: false,
        is_pistol: false,
        is_bolt_action: false,
        seed,
        eject_attachment_world: eject,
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
fn brass_and_mags_fall_with_source_sv_gravity() {
    let gpu = crate::gpu::GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    for is_mag in [false, true] {
        fx.casings_and_mags.clear();
        fx.push_round_casing(RigidBodyProp {
            pos: Vec3::new(0.0, 64.0, 0.0),
            vel: Vec3::ZERO,
            rot: glam::Quat::IDENTITY,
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
            is_mag,
        });
        fx.casing_accum = 0.0;
        // One fixed 60 Hz step: `v_y = -sv_gravity * dt` for brass and magazines alike.
        fx.step_casings_60hz(0.02, None);
        let vy = fx.casings_and_mags()[0].vel.y;
        assert!((vy + 800.0 / 60.0).abs() < 1e-3, "is_mag={is_mag} vy={vy}");
    }
}
