//! HE `explosion_hegrenade_brief_embers` / `_smoke_blasts` `.vpcf_c` child emitters.

use glam::Vec3;

use super::{
    CombatFxSystem,
    geometry::{
        hash01, profile_drag, profile_gravity_y, profile_rgb, range_sample, vpcf_drag,
        vpcf_rgb_to_linear,
    },
    he_blast::{blasts_vpcf, burst, embers_vpcf},
    types::{ActiveParticle, SheetId},
};

impl CombatFxSystem {
    /// Streaking hot embers from `explosion_hegrenade_brief_embers.vpcf_c`.
    pub(super) fn spawn_he_embers(&mut self, center: Vec3, seed: u32) {
        let tau = std::f32::consts::TAU;
        let p = self.profiles.get("heBriefEmbers");
        let growth = p.and_then(|p| p.growth).unwrap_or(embers_vpcf::GROWTH);
        let [s0, s1] = p.and_then(|p| p.speed).unwrap_or(embers_vpcf::SPEED);
        // Authored speeds are negative: use the magnitude; outward direction is renderer-chosen.
        let speed = [s0.abs().min(s1.abs()), s0.abs().max(s1.abs())];
        // Headless fallback bakes the same overbright clamp `profile_rgb` applies.
        let fallback_rgb = vpcf_rgb_to_linear(embers_vpcf::COLOR)
            .map(|c| c * embers_vpcf::OVERBRIGHT.clamp(0.5, 10.0));
        for i in 0..burst(p, embers_vpcf::COUNT) {
            let s = seed ^ 0x61 ^ i.wrapping_mul(0xC2B2_AE35);
            let azimuth = hash01(s ^ 0x63) * tau;
            let up = hash01(s ^ 0x65);
            let flat = (1.0 - up * up).sqrt();
            let dir = Vec3::new(azimuth.cos() * flat, up, azimuth.sin() * flat);
            let radius = range_sample(p.and_then(|p| p.radius), embers_vpcf::RADIUS, s ^ 0x67);
            let rgb = profile_rgb(p, fallback_rgb, s ^ 0x69);
            let alpha = range_sample(p.and_then(|p| p.alpha), embers_vpcf::ALPHA, s ^ 0x6F);
            self.particles.push(ActiveParticle {
                pos: center,
                vel: dir * range_sample(None, speed, s ^ 0x6B),
                gravity: profile_gravity_y(p, -embers_vpcf::GRAVITY_Z),
                drag: profile_drag(p, vpcf_drag(embers_vpcf::DRAG)),
                life: range_sample(p.and_then(|p| p.life), embers_vpcf::LIFE, s ^ 0x6D),
                size_start: radius * growth[0],
                size_end: radius * growth[1],
                growth_bias: growth[2],
                color: [rgb[0], rgb[1], rgb[2], alpha],
                sheet: SheetId::Tracer,
                additive: true,
                velocity_streak: range_sample(
                    p.and_then(|p| p.trail_time),
                    embers_vpcf::TRAIL_TIME,
                    s ^ 0x71,
                ),
                ..Default::default()
            });
        }
    }

    /// Rising dark smoke blast from `explosion_hegrenade_brief_smoke_blasts.vpcf_c`.
    pub(super) fn spawn_he_smoke_blasts(&mut self, center: Vec3, seed: u32) {
        let p = self.profiles.get("heBriefSmokeBlasts");
        let growth = p.and_then(|p| p.growth).unwrap_or(blasts_vpcf::GROWTH);
        let [vmin, vmax] = p.and_then(|p| p.velocity).unwrap_or(blasts_vpcf::VELOCITY);
        // Headless fallback bakes the authored `m_vecColorScale` tint like `profile_rgb`.
        let tint = vpcf_rgb_to_linear(blasts_vpcf::TINT);
        let base = vpcf_rgb_to_linear(blasts_vpcf::COLOR);
        let fallback_rgb: [f32; 3] = std::array::from_fn(|k| base[k] * tint[k]);
        for i in 0..burst(p, blasts_vpcf::COUNT) {
            let s = seed ^ 0x81 ^ i.wrapping_mul(0x27D4_EB2F);
            let radius = range_sample(p.and_then(|p| p.radius), blasts_vpcf::RADIUS, s ^ 0x83);
            let rgb = profile_rgb(p, fallback_rgb, s ^ 0x85);
            let alpha = range_sample(p.and_then(|p| p.alpha), blasts_vpcf::ALPHA, s ^ 0x91);
            // Source Z-up `C_INIT_VelocityRandom` axes → renderer Y-up (X, Z, Y).
            let axis = |k: usize, salt: u32| vmin[k] + (vmax[k] - vmin[k]) * hash01(s ^ salt);
            self.particles.push(ActiveParticle {
                pos: center,
                vel: Vec3::new(axis(0, 0x87), axis(2, 0x89), axis(1, 0x8B)),
                drag: profile_drag(p, vpcf_drag(blasts_vpcf::DRAG)),
                life: range_sample(p.and_then(|p| p.life), blasts_vpcf::LIFE, s ^ 0x8D),
                size_start: radius * growth[0],
                size_end: radius * growth[1],
                growth_bias: growth[2],
                roll: hash01(s ^ 0x8F) * std::f32::consts::TAU,
                color: [rgb[0], rgb[1], rgb[2], alpha],
                sheet: SheetId::HeSmoke,
                // Same lighting / soft-depth response as the sibling ground smoke puffs.
                lit_factor: 0.75,
                soft_depth: 24.0,
                seq_seed: s,
                ..Default::default()
            });
        }
    }
}
