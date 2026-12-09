//! HE grenade blast: tumbling rigid debris chunks and the expanding translucent dust shockwave.

use glam::{Quat, Vec3};

use super::{
    CombatFxSystem,
    geometry::hash01,
    types::{ActiveParticle, DebrisShard, SheetId},
};

/// Rigid debris chunks thrown by one HE detonation (bounce off the map BVH at 90 Hz).
pub const HE_DEBRIS_CHUNKS: u32 = 14;
/// Final radius (u) of the translucent dust shockwave dome.
pub const HE_SHOCKWAVE_DOME_RADIUS: f32 = 340.0;

impl CombatFxSystem {
    pub(super) fn spawn_he_debris_and_shockwave(&mut self, center: Vec3, seed: u32) {
        for i in 0..HE_DEBRIS_CHUNKS {
            let s = seed ^ (i.wrapping_mul(0x9E37_79B9) | 1);
            let azimuth = (i as f32 + hash01(s ^ 0x21)) / HE_DEBRIS_CHUNKS as f32 * std::f32::consts::TAU;
            let elevation = 0.35 + hash01(s ^ 0x23) * 0.9;
            let dir = Vec3::new(
                azimuth.cos() * elevation.cos(),
                elevation.sin(),
                azimuth.sin() * elevation.cos(),
            );
            let speed = 260.0 + hash01(s ^ 0x25) * 340.0;
            let size = 1.4 + hash01(s ^ 0x27) * 2.6;
            let grey = 0.16 + hash01(s ^ 0x29) * 0.18;
            self.debris_shards.push(DebrisShard {
                pos: center + Vec3::Y * 6.0 + dir * 4.0,
                vel: dir * speed,
                rot: Quat::from_euler(
                    glam::EulerRot::XYZ,
                    hash01(s ^ 0x2B) * std::f32::consts::TAU,
                    hash01(s ^ 0x2D) * std::f32::consts::TAU,
                    hash01(s ^ 0x2F) * std::f32::consts::TAU,
                ),
                ang_vel: Vec3::new(
                    (hash01(s ^ 0x31) - 0.5) * 34.0,
                    (hash01(s ^ 0x33) - 0.5) * 34.0,
                    (hash01(s ^ 0x35) - 0.5) * 34.0,
                ),
                scale: Vec3::new(size, size * (0.5 + hash01(s ^ 0x37) * 0.6), size * 0.8),
                age: 0.0,
                life: 2.6 + hash01(s ^ 0x39) * 1.2,
                bounces: 0,
                color: [grey * 1.05, grey, grey * 0.9, 1.0],
                metalness: 0.0,
                roughness: 0.9,
            });
        }
        // Ground-hugging HE dust shockwave using the VPK `he_fireball_smoke` sheet (no procedural ring).
        self.particles.push(ActiveParticle {
            pos: center + Vec3::Y * 8.0,
            life: 0.7,
            size_start: 28.0,
            size_end: HE_SHOCKWAVE_DOME_RADIUS * 0.85,
            roll: hash01(seed ^ 0x41) * std::f32::consts::TAU,
            color: [0.42, 0.38, 0.34, 0.45],
            sheet: SheetId::HeSmoke,
            lit_factor: 0.75,
            soft_depth: 24.0,
            ground_aligned: true,
            seq_seed: seed ^ 0x41,
            ..Default::default()
        });
    }
}
