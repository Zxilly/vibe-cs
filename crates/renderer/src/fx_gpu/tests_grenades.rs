use glam::Vec3;

use super::{
    CombatFxSystem,
    types::{CombatFrameInput, FlyingGrenadeState, GrenadeDetonateEvent, GrenadeKind, SheetId},
};
use crate::gpu::GpuContext;

#[test]
fn throwables_flight_lights_detonations_bounces_and_pov_wick() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let mut input = CombatFrameInput {
        round_index: 1,
        tick: 100.0,
        tick_rate: 64.0,
        flying_grenades: vec![
            FlyingGrenadeState {
                id: 1,
                kind: GrenadeKind::Molotov,
                position_world: Vec3::new(0.0, 40.0, 0.0),
                velocity_world: Vec3::new(260.0, 10.0, 0.0),
                team_ct: false,
                age_sec: 0.2,
            },
            FlyingGrenadeState {
                id: 2,
                kind: GrenadeKind::Incendiary,
                position_world: Vec3::new(80.0, 40.0, 0.0),
                velocity_world: Vec3::new(260.0, 10.0, 0.0),
                team_ct: true,
                age_sec: 0.2,
            },
        ],
        pov_molotov_wick_world: Some(Vec3::new(10.0, 60.0, -12.0)),
        ..Default::default()
    };
    let mut smoke = input.flying_grenades[1];
    smoke.id = 3;
    smoke.kind = GrenadeKind::Smoke;
    let mut ct = CombatFrameInput {
        flying_grenades: vec![input.flying_grenades[1], smoke],
        ..Default::default()
    };
    for tick in [86., 92., 98.] {
        ct.tick = tick;
        if tick == 92. {
            ct.flying_grenades[1].velocity_world.x *= -1.;
        }
        fx.step(&ct, None);
        assert!(fx.dynamic_point_lights().is_empty());
        assert_eq!(
            fx.particle_count(),
            0,
            "a bounce has no bullet sparks or dust"
        );
    }
    fx.step(&input, None);
    assert_eq!(
        fx.dynamic_point_lights().len(),
        1,
        "Only the Molotov casts a flight light"
    );
    assert!(fx.dynamic_point_lights()[0].color[0] > fx.dynamic_point_lights()[0].color[2]);
    assert!(
        fx.particles
            .iter()
            .any(|p| p.pov_overlay && p.sheet == SheetId::HeFlame)
    );

    // Detonation FX for Molotov (glass shards + fire), Incendiary (flash + sparks), and Smoke.
    input.tick = 108.0;
    input.flying_grenades.clear();
    input.pov_molotov_wick_world = None;
    input.grenade_detonates = vec![
        GrenadeDetonateEvent {
            age_sec: 0.,
            kind: GrenadeKind::Molotov,
            position_world: Vec3::new(0.0, 4.0, 0.0),
            team_ct: false,
            seed: 11,
        },
        GrenadeDetonateEvent {
            age_sec: 0.,
            kind: GrenadeKind::Incendiary,
            position_world: Vec3::new(50.0, 4.0, 0.0),
            team_ct: true,
            seed: 22,
        },
        GrenadeDetonateEvent {
            age_sec: 0.,
            kind: GrenadeKind::Smoke,
            position_world: Vec3::new(100.0, 4.0, 0.0),
            team_ct: true,
            seed: 33,
        },
    ];
    fx.step(&input, None);
    assert!(
        fx.debris_shards().len() >= 12,
        "Molotov detonation should shatter bottle glass"
    );
    assert!(
        fx.dynamic_point_lights().len() >= 2,
        "Molotov + Incendiary detonation lights"
    );
}
