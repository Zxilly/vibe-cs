//! HE grenade blast sub-emitters driven by real CS2 `explosion_hegrenade_brief_*` `.vpcf_c` graphs:
//! - `explosion_hegrenade_brief_debris.vpcf_c` → tumbling rigid debris chunks.
//! - `explosion_hegrenade_brief_smoke_ground.vpcf_c` → ground-hugging dust ring wave.
//! - `explosion_hegrenade_brief_embers.vpcf_c` → streaking hot embers.
//! - `explosion_hegrenade_brief_smoke_blasts.vpcf_c` → rising dark smoke blast.
//!
//! Fallback constants mirror the authored values exactly (asserted against `pak01_dir.vpk` in
//! `loads_installed_native_utility_sprites`) so headless tests without CS2 stay VPK-faithful.

use glam::{Quat, Vec3};
use vibe_cs_source_assets::ParticleProfile;

use super::{
    CombatFxSystem,
    geometry::{
        hash01, profile_gravity_y, profile_rgb, range_sample, vpcf_drag, vpcf_rgb_to_linear,
    },
    types::{ActiveParticle, DebrisShard, SheetId},
};

/// `explosion_hegrenade_brief_debris.vpcf_c` `m_nMaxParticles` particle cap (spawned as one burst).
pub const HE_DEBRIS_CHUNKS: u32 = 9;
/// `explosion_hegrenade_brief_smoke_ground.vpcf_c` `C_INIT_InitFloat` radius (field 3) maximum.
pub const HE_SHOCKWAVE_DOME_RADIUS: f32 = 112.5;

/// `particles/explosions_fx/explosion_hegrenade_brief_debris.vpcf_c`.
pub(super) mod debris_vpcf {
    /// `C_INIT_InitFloat` `m_nOutputField` 1 (lifetime, s).
    pub(in crate::fx_gpu) const LIFE: [f32; 2] = [0.25, 0.5];
    /// `C_INIT_InitFloat` `m_nOutputField` 3 (radius, u).
    pub(in crate::fx_gpu) const RADIUS: [f32; 2] = [2.0, 3.0];
    /// `C_INIT_RandomColor` `m_ColorMin` / `m_ColorMax` (0..255).
    pub(in crate::fx_gpu) const COLOR: [[f32; 3]; 2] = [[160.0; 3], [96.0; 3]];
    /// `C_INIT_VelocityRandom` `m_LocalCoordinateSystemSpeedMin/Max` (Source Z-up, u/s).
    pub(in crate::fx_gpu) const VELOCITY: [[f32; 3]; 2] =
        [[-300.0, -300.0, 100.0], [300.0, 300.0, 600.0]];
    /// `C_OP_BasicMovement` `m_Gravity` Z (Source Z-up, u/s^2).
    pub(in crate::fx_gpu) const GRAVITY_Z: f32 = -500.0;
}

/// `particles/blood_impact/blood_impact_drops1.vpcf_c` (hurt blood drops).
pub(super) mod blood_vpcf {
    /// `m_nMaxParticles` particle cap (spawned as one burst).
    pub(in crate::fx_gpu) const COUNT: u32 = 20;
    /// `C_INIT_InitFloat` field 1 (lifetime, s).
    pub(in crate::fx_gpu) const LIFE: [f32; 2] = [0.25, 1.0];
    /// `C_INIT_InitFloat` field 3 (radius, u) and renderer `m_flRadiusScale`.
    pub(in crate::fx_gpu) const RADIUS: [f32; 2] = [0.5, 3.0];
    pub(in crate::fx_gpu) const RADIUS_SCALE: f32 = 0.5;
    /// `C_INIT_InitFloat` field 7 (alpha).
    pub(in crate::fx_gpu) const ALPHA: [f32; 2] = [0.250_980_4, 1.0];
    /// `C_INIT_RandomColor` `m_ColorMin` (0..255).
    pub(in crate::fx_gpu) const COLOR: [f32; 3] = [147.0, 2.0, 2.0];
    /// `C_OP_BasicMovement` `m_Gravity` Z (u/s^2) and `m_fDrag`.
    pub(in crate::fx_gpu) const GRAVITY_Z: f32 = -400.0;
    pub(in crate::fx_gpu) const DRAG: f32 = 0.025;
}

/// `particles/explosions_fx/explosion_hegrenade_brief_embers.vpcf_c`.
pub(super) mod embers_vpcf {
    /// `m_nMaxParticles` particle cap (spawned as one burst).
    pub(in crate::fx_gpu) const COUNT: u32 = 16;
    /// `C_INIT_InitFloat` field 1 (lifetime, s).
    pub(in crate::fx_gpu) const LIFE: [f32; 2] = [0.5, 2.0];
    /// `C_INIT_InitFloat` field 3 (radius, u).
    pub(in crate::fx_gpu) const RADIUS: [f32; 2] = [1.0, 2.0];
    /// `C_INIT_InitFloat` field 7 (alpha).
    pub(in crate::fx_gpu) const ALPHA: [f32; 2] = [0.874_51, 1.0];
    /// `C_INIT_RandomColor` `m_ColorMin` (0..255).
    pub(in crate::fx_gpu) const COLOR: [f32; 3] = [250.0, 105.0, 72.0];
    /// `C_OP_InterpolateRadius` `[m_flStartScale, m_flEndScale, m_flBias]`.
    pub(in crate::fx_gpu) const GROWTH: [f32; 3] = [1.0, 0.0, 0.3];
    /// `C_OP_BasicMovement` `m_Gravity` Z (Source Z-up, u/s^2).
    pub(in crate::fx_gpu) const GRAVITY_Z: f32 = -250.0;
    /// `C_OP_BasicMovement` `m_fDrag`.
    pub(in crate::fx_gpu) const DRAG: f32 = 0.25;
    /// Initial speed `[min, max]` (authored negative; magnitude 500..2500 u/s).
    pub(in crate::fx_gpu) const SPEED: [f32; 2] = [-500.0, -2500.0];
    /// `C_INIT_InitFloat` field 10 trail length (s) for `C_OP_RenderTrails`.
    pub(in crate::fx_gpu) const TRAIL_TIME: [f32; 2] = [0.1, 0.15];
    /// `C_OP_RenderTrails` `m_flOverbrightFactor`.
    pub(in crate::fx_gpu) const OVERBRIGHT: f32 = 40.0;
}

/// `particles/explosions_fx/explosion_hegrenade_brief_smoke_blasts.vpcf_c`.
pub(super) mod blasts_vpcf {
    /// `m_nMaxParticles` particle cap (spawned as one burst).
    pub(in crate::fx_gpu) const COUNT: u32 = 1;
    /// `C_INIT_InitFloat` field 1 (lifetime, s).
    pub(in crate::fx_gpu) const LIFE: [f32; 2] = [0.375, 0.75];
    /// `C_INIT_InitFloat` field 3 (radius, u).
    pub(in crate::fx_gpu) const RADIUS: [f32; 2] = [30.0, 60.0];
    /// `C_INIT_InitFloat` field 7 (alpha).
    pub(in crate::fx_gpu) const ALPHA: [f32; 2] = [1.0, 1.0];
    /// `C_INIT_RandomColor` (min = max, 0..255).
    pub(in crate::fx_gpu) const COLOR: [f32; 3] = [223.0; 3];
    /// Renderer `m_vecColorScale` tint (0..255).
    pub(in crate::fx_gpu) const TINT: [f32; 3] = [64.0; 3];
    /// `C_OP_InterpolateRadius` `[m_flStartScale, m_flEndScale, m_flBias]`.
    pub(in crate::fx_gpu) const GROWTH: [f32; 3] = [0.75, 1.0, 0.8125];
    /// `C_OP_BasicMovement` `m_fDrag`.
    pub(in crate::fx_gpu) const DRAG: f32 = 0.025;
    /// `C_INIT_VelocityRandom` speed range (Source Z-up, u/s).
    pub(in crate::fx_gpu) const VELOCITY: [[f32; 3]; 2] = [[0.0, 0.0, 50.0], [0.0, 0.0, 200.0]];
}

/// `particles/explosions_fx/explosion_hegrenade_brief_smoke_ground.vpcf_c`.
pub(super) mod ground_vpcf {
    /// `m_nMaxParticles` particle cap (spawned as one burst).
    pub(in crate::fx_gpu) const COUNT: u32 = 4;
    /// `C_INIT_InitFloat` `m_nOutputField` 1 (lifetime, s).
    pub(in crate::fx_gpu) const LIFE: [f32; 2] = [0.75, 3.0];
    /// `C_INIT_InitFloat` `m_nOutputField` 3 (radius, u).
    pub(in crate::fx_gpu) const RADIUS: [f32; 2] = [56.25, super::HE_SHOCKWAVE_DOME_RADIUS];
    /// `C_INIT_InitFloat` `m_nOutputField` 7 (alpha).
    pub(in crate::fx_gpu) const ALPHA: [f32; 2] = [0.811_765, 0.874_51];
    /// `C_INIT_RandomColor` `m_ColorMin` (= `m_ColorMax`, 0..255).
    pub(in crate::fx_gpu) const COLOR: [f32; 3] = [223.0; 3];
    /// `C_OP_InterpolateRadius` `[m_flStartScale, m_flEndScale, m_flBias]`.
    pub(in crate::fx_gpu) const GROWTH: [f32; 3] = [0.333, 1.0, 0.8125];
    /// `C_INIT_RingWave` `m_flInitialSpeedMin/Max` (u/s).
    pub(in crate::fx_gpu) const SPEED: [f32; 2] = [25.0, 200.0];
    /// `C_OP_BasicMovement` `m_fDrag`.
    pub(in crate::fx_gpu) const DRAG: f32 = 0.1;
}

pub(super) fn burst(profile: Option<&ParticleProfile>, fallback: u32) -> u32 {
    profile.and_then(|p| p.max_particles).unwrap_or(fallback)
}

impl CombatFxSystem {
    pub(super) fn spawn_he_debris_and_shockwave(&mut self, center: Vec3, seed: u32) {
        let tau = std::f32::consts::TAU;
        let debris = self.profiles.get("heBriefDebris");
        let [vmin, vmax] = debris
            .and_then(|p| p.velocity)
            .unwrap_or(debris_vpcf::VELOCITY);
        let debris_fallback_rgb = vpcf_rgb_to_linear(debris_vpcf::COLOR[0]);
        for i in 0..burst(debris, HE_DEBRIS_CHUNKS) {
            let s = seed ^ (i.wrapping_mul(0x9E37_79B9) | 1);
            // Source Z-up `C_INIT_VelocityRandom` axes → renderer Y-up (X, Z, Y).
            let axis = |k: usize, salt: u32| vmin[k] + (vmax[k] - vmin[k]) * hash01(s ^ salt);
            let vel = Vec3::new(axis(0, 0x21), axis(2, 0x25), axis(1, 0x23));
            let size = range_sample(debris.and_then(|p| p.radius), debris_vpcf::RADIUS, s ^ 0x27);
            let rgb = profile_rgb(debris, debris_fallback_rgb, s ^ 0x29);
            // Authored `m_Gravity` (-500 u/s^2) replaces world `sv_gravity` for brief debris.
            let gravity = profile_gravity_y(debris, -debris_vpcf::GRAVITY_Z);
            let authored_life =
                range_sample(debris.and_then(|p| p.life), debris_vpcf::LIFE, s ^ 0x39);
            self.debris_shards.push(DebrisShard {
                pos: center,
                vel,
                rot: Quat::from_euler(
                    glam::EulerRot::XYZ,
                    hash01(s ^ 0x2B) * tau,
                    hash01(s ^ 0x2D) * tau,
                    hash01(s ^ 0x2F) * tau,
                ),
                // Renderer-only rigid tumble rate (not authored in the `.vpcf_c`; hand-tuned).
                ang_vel: Vec3::new(
                    (hash01(s ^ 0x31) - 0.5) * 34.0,
                    (hash01(s ^ 0x33) - 0.5) * 34.0,
                    (hash01(s ^ 0x35) - 0.5) * 34.0,
                ),
                scale: Vec3::splat(size),
                age: 0.0,
                // Rigid shards outlive the authored sprite life by their ballistic flight time
                // (`2 * vy / g`, derived from authored velocity & gravity) so they land & bounce.
                life: authored_life + 2.0 * vel.y.max(0.0) / gravity.max(1.0),
                bounces: 0,
                color: [rgb[0], rgb[1], rgb[2], 1.0],
                metalness: 0.0,
                roughness: 0.9,
                gravity,
            });
        }
        // `explosion_hegrenade_brief_smoke_ground`: `C_INIT_RingWave` burst of dust puffs.
        let ground = self.profiles.get("heBriefSmokeGround");
        let growth = ground.and_then(|p| p.growth).unwrap_or(ground_vpcf::GROWTH);
        let drag = vpcf_drag(ground.and_then(|p| p.drag).unwrap_or(ground_vpcf::DRAG));
        let ground_fallback_rgb = vpcf_rgb_to_linear(ground_vpcf::COLOR);
        let count = burst(ground, ground_vpcf::COUNT);
        for i in 0..count {
            let s = seed ^ 0x41 ^ i.wrapping_mul(0x85EB_CA6B);
            let azimuth = (i as f32 + hash01(s ^ 0x43)) / count as f32 * tau;
            let dir = Vec3::new(azimuth.cos(), 0.0, azimuth.sin());
            let radius = range_sample(ground.and_then(|p| p.radius), ground_vpcf::RADIUS, s ^ 0x45);
            let rgb = profile_rgb(ground, ground_fallback_rgb, s ^ 0x47);
            let alpha = range_sample(ground.and_then(|p| p.alpha), ground_vpcf::ALPHA, s ^ 0x49);
            self.particles.push(ActiveParticle {
                pos: center,
                vel: dir * range_sample(ground.and_then(|p| p.speed), ground_vpcf::SPEED, s ^ 0x4B),
                drag,
                life: range_sample(ground.and_then(|p| p.life), ground_vpcf::LIFE, s ^ 0x4D),
                size_start: radius * growth[0],
                size_end: radius * growth[1],
                roll: hash01(s ^ 0x4F) * tau,
                color: [rgb[0], rgb[1], rgb[2], alpha],
                sheet: SheetId::HeSmoke,
                lit_factor: 0.75,
                soft_depth: 24.0,
                ground_aligned: true,
                seq_seed: s,
                ..Default::default()
            });
        }
        self.spawn_he_embers(center, seed);
        self.spawn_he_smoke_blasts(center, seed);
    }
}
