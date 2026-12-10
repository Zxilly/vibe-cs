//! HE blast sub-emitters must follow `explosion_hegrenade_brief_*` `.vpcf_c` authored ranges.

use glam::Vec3;

use super::{
    CombatFxSystem,
    he_blast::{HE_DEBRIS_CHUNKS, HE_SHOCKWAVE_DOME_RADIUS, debris_vpcf, ground_vpcf},
    types::SheetId,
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
        assert!(within(debris_vpcf::LIFE, shard.life));
        assert!(within(debris_vpcf::RADIUS, shard.scale.x));
        // Source Z-up `C_INIT_VelocityRandom` → renderer Y-up.
        assert!(within([vmin[0], vmax[0]], shard.vel.x));
        assert!(within([vmin[2], vmax[2]], shard.vel.y));
        assert!(within([vmin[1], vmax[1]], shard.vel.z));
    }

    let ground: Vec<_> = fx.particles[particles_before..]
        .iter()
        .filter(|p| matches!(p.sheet, SheetId::HeSmoke))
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
