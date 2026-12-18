//! HE blast sub-emitters must follow `explosion_hegrenade_brief_*` `.vpcf_c` authored ranges.

use glam::Vec3;

use super::{
    CombatFxSystem,
    he_blast::{
        HE_DEBRIS_CHUNKS, HE_SHOCKWAVE_DOME_RADIUS, blasts_vpcf, blood_vpcf, debris_vpcf,
        embers_vpcf, ground_vpcf,
    },
    types::{HurtEvent, SheetId},
};
use crate::gpu::GpuContext;

fn within(range: [f32; 2], v: f32) -> bool {
    (range[0] - 1e-3..=range[1] + 1e-3).contains(&v)
}

#[test]
fn he_blast_follows_vpcf_brief_debris_and_smoke_ground() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let shards_before = fx.debris_shards.len();
    let particles_before = fx.particles.len();
    fx.spawn_he_debris_and_shockwave(Vec3::ZERO, 0xBEEF);

    let shards = &fx.debris_shards[shards_before..];
    assert_eq!(shards.len(), HE_DEBRIS_CHUNKS as usize);
    let [vmin, vmax] = debris_vpcf::VELOCITY;
    for shard in shards {
        // Authored `m_Gravity` z=-500 drives the rigid shard, and life covers the ballistic arc.
        assert!((shard.gravity + debris_vpcf::GRAVITY_Z).abs() < 1e-3);
        let flight = 2.0 * shard.vel.y.max(0.0) / shard.gravity;
        assert!(within(
            [debris_vpcf::LIFE[0] + flight, debris_vpcf::LIFE[1] + flight],
            shard.life
        ));
        assert!(within(debris_vpcf::RADIUS, shard.scale.x));
        // Source Z-up `C_INIT_VelocityRandom` → renderer Y-up.
        assert!(within([vmin[0], vmax[0]], shard.vel.x));
        assert!(within([vmin[2], vmax[2]], shard.vel.y));
        assert!(within([vmin[1], vmax[1]], shard.vel.z));
    }

    let ground: Vec<_> = fx.particles[particles_before..]
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::HeSmoke) && p.ground_aligned)
        .collect();
    assert_eq!(ground.len(), ground_vpcf::COUNT as usize);
    for puff in ground {
        assert!(within(ground_vpcf::LIFE, puff.life));
        assert!(within(ground_vpcf::ALPHA, puff.color[3]));
        assert!(within(ground_vpcf::SPEED, puff.vel.length()));
        assert!(puff.size_end <= HE_SHOCKWAVE_DOME_RADIUS * ground_vpcf::GROWTH[1] + 1e-3);
        assert!(puff.size_start < puff.size_end);
    }
}

#[test]
fn he_blast_spawns_vpcf_brief_embers_and_smoke_blasts() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let before = fx.particles.len();
    fx.spawn_he_debris_and_shockwave(Vec3::ZERO, 0x5EED);
    let spawned = &fx.particles[before..];

    let embers: Vec<_> = spawned
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::Tracer))
        .collect();
    assert_eq!(embers.len(), embers_vpcf::COUNT as usize);
    for e in embers {
        assert!(within(embers_vpcf::LIFE, e.life));
        assert!(within(embers_vpcf::ALPHA, e.color[3]));
        assert!(within([500.0, 2500.0], e.vel.length()));
        assert!((e.gravity + embers_vpcf::GRAVITY_Z).abs() < 1e-3);
        assert!(within(embers_vpcf::TRAIL_TIME, e.velocity_streak));
        assert!(e.additive && e.size_end <= e.size_start);
    }

    let blasts: Vec<_> = spawned
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::HeSmoke) && !p.ground_aligned)
        .collect();
    assert_eq!(blasts.len(), blasts_vpcf::COUNT as usize);
    for b in blasts {
        assert!(within(blasts_vpcf::LIFE, b.life));
        assert!(within(
            [blasts_vpcf::VELOCITY[0][2], blasts_vpcf::VELOCITY[1][2]],
            b.vel.y
        ));
        assert!(within(
            [
                blasts_vpcf::RADIUS[0] * blasts_vpcf::GROWTH[0],
                blasts_vpcf::RADIUS[1] * blasts_vpcf::GROWTH[0]
            ],
            b.size_start
        ));
        // `m_vecColorScale` 64/255 darkens the 223 grey smoke.
        assert!(b.color[0] < 0.1);
    }
}

#[test]
fn hurt_blood_drops_follow_blood_impact_drops1_vpcf() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let before = fx.particles.len();
    fx.spawn_hurt_fx(&HurtEvent {
        victim_pos_world: Vec3::ZERO,
        shot_dir_world: Vec3::X,
        damage: 27.0,
        headshot: false,
        helmet_dink: false,
        seed: 0xB10D,
    });
    let drops: Vec<_> = fx.particles[before..]
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::BloodSpray))
        .collect();
    assert_eq!(drops.len(), blood_vpcf::COUNT as usize);
    let [rmin, rmax] = blood_vpcf::RADIUS;
    for d in drops {
        assert!(within(blood_vpcf::LIFE, d.life));
        assert!(within(blood_vpcf::ALPHA, d.color[3]));
        assert!(within(
            [
                rmin * blood_vpcf::RADIUS_SCALE,
                rmax * blood_vpcf::RADIUS_SCALE
            ],
            d.size_start
        ));
        assert!((d.gravity + blood_vpcf::GRAVITY_Z).abs() < 1e-3);
        assert!(d.color[0] > d.color[1] * 10.0);
    }
}

#[test]
fn concrete_impact_follows_impact_concrete_child_base_vpcf() {
    use super::{spawn_weapon::concrete_base_vpcf as base, types::ImpactEvent};
    use crate::decals_gpu::SurfaceMaterialKind;
    let gpu = GpuContext::new(None).expect("headless GPU");
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    let before = fx.particles.len();
    fx.spawn_impact_fx(&ImpactEvent {
        start_world: Vec3::new(0.0, 48.0, 0.0),
        end_world: Vec3::new(0.0, 0.0, -80.0),
        normal_world: Vec3::Y,
        material: SurfaceMaterialKind::Concrete,
        seed: 0x5EED,
    });
    let dust: Vec<_> = fx.particles[before..]
        .iter()
        .filter(|p| p.sheet == SheetId::ImpactDust)
        .collect();
    assert_eq!(dust.len(), base::MAX_PARTICLES as usize);
    let [vmin, vmax] = base::VELOCITY;
    for p in dust {
        assert!(within(base::LIFE, p.life));
        assert!(within(base::ALPHA, p.color[3]));
        // Source Z `C_INIT_VelocityRandom` runs along the impact normal (renderer +Y here).
        assert!(within([vmin[2], vmax[2]], p.vel.y));
        assert!((p.gravity + base::SMOKE_GRAVITY_Z).abs() < 1e-3);
        assert!((p.drag - base::DRAG * 30.0).abs() < 1e-3);
    }
}
