//! Rising black soot column and heat-haze column bookkeeping above active infernos.

use glam::Vec3;
use vibe_cs_source_assets::NativeSpriteFrame;

use super::{
    GroundFireSystem,
    math::{hash01, mix_seed, smoothstep},
    types::{FireOrientation, FireParticle, FireShaderKind, FireSheetId},
};

/// Height (u) the soot column climbs above the flames before it has fully dissipated.
pub(super) const SOOT_COLUMN_HEIGHT: f32 = 300.0;
/// Seconds for one soot puff to rise from the flames to the top of the column.
const SOOT_PUFF_PERIOD: f32 = 3.4;
/// Puffs alive per anchor cell at any time.
const SOOT_PUFFS_PER_ANCHOR: u32 = 5;
/// Fire cells used as soot anchors per inferno.
const SOOT_MAX_ANCHORS: usize = 6;
/// Lateral drift (u per u of rise) of the column. The fire system has no
/// access to the map `env_wind` today, so the column leans along a fixed gentle drift.
const SOOT_WIND_DRIFT: Vec3 = Vec3::new(0.22, 0.0, 0.12);
/// Dark sooty grey (linear) of burning fuel smoke.
const SOOT_COLOR: [f32; 3] = [0.018, 0.016, 0.015];

/// Hot-air column above an inferno that drives the scene-color heat-haze refraction pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeatHazeColumn {
    pub center_world: Vec3,
    pub radius: f32,
    pub height: f32,
    pub strength: f32,
}

fn full_frame() -> NativeSpriteFrame {
    NativeSpriteFrame {
        duration: 1.0,
        cropped: [0.0, 0.0, 1.0, 1.0],
        uncropped: [0.0, 0.0, 1.0, 1.0],
    }
}

impl GroundFireSystem {
    /// Emits alpha-blended dark soot billboards rising from the burning cells, growing and
    /// fading smoothly with height, plus the matching heat-haze column.
    pub(super) fn emit_soot_column(
        &mut self,
        sites: &[(Vec3, f32)],
        age: f32,
        fade: f32,
        fire_id: u64,
    ) {
        if sites.is_empty() || fade <= 0.01 {
            return;
        }
        let build_up = smoothstep(0.2, 1.6, age);
        let step = sites.len().div_ceil(SOOT_MAX_ANCHORS).max(1);
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        let mut centroid = Vec3::ZERO;
        let mut weight = 0.0_f32;
        for &(p, w) in sites {
            lo = lo.min(p);
            hi = hi.max(p);
            centroid += p * w;
            weight += w;
        }
        for (anchor_idx, &(anchor, strength)) in sites.iter().step_by(step).enumerate() {
            for puff in 0..SOOT_PUFFS_PER_ANCHOR {
                let seed = mix_seed(fire_id, (anchor_idx as u32) << 8 | puff);
                let offset = hash01(seed) + puff as f32 / SOOT_PUFFS_PER_ANCHOR as f32;
                let phase = (age / SOOT_PUFF_PERIOD + offset).fract();
                let rise = phase * SOOT_COLUMN_HEIGHT;
                let swirl = (age * 0.7 + hash01(seed ^ 0x51) * std::f32::consts::TAU).sin();
                let lateral = SOOT_WIND_DRIFT * rise + Vec3::new(swirl, 0.0, -swirl) * 10.0 * phase;
                let radius = 34.0 + 120.0 * phase.sqrt();
                let alpha = fade
                    * build_up
                    * strength.clamp(0.0, 1.0)
                    * smoothstep(0.0, 0.12, phase)
                    * (1.0 - phase).powf(1.4)
                    * 0.62;
                if alpha < 1.0 / 255.0 {
                    continue;
                }
                self.particles.push(FireParticle {
                    pos_world: anchor + Vec3::Y * (48.0 + rise) + lateral,
                    width: radius,
                    height: radius,
                    roll_rad: hash01(seed ^ 0xA7) * std::f32::consts::TAU + age * 0.15,
                    color: [SOOT_COLOR[0], SOOT_COLOR[1], SOOT_COLOR[2], alpha],
                    sheet: FireSheetId::MainFire,
                    shader_kind: FireShaderKind::Soot,
                    frame: full_frame(),
                    orientation: FireOrientation::Billboard,
                    extra: hash01(seed ^ 0x3C),
                    angular_radius: radius * 0.5,
                });
            }
        }
        if weight > 1e-4 {
            let extent = (hi - lo) * 0.5;
            self.heat_haze_columns.push(HeatHazeColumn {
                center_world: centroid / weight,
                radius: extent.x.max(extent.z) + 60.0,
                height: SOOT_COLUMN_HEIGHT * 0.6,
                strength: (fade * build_up).clamp(0.0, 1.0),
            });
        }
    }
}
