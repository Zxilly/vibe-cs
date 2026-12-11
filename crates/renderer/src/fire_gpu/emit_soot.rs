//! Dark soot smoke rising off burning inferno sites (`KIND_SOOT` in `fire.wgsl`).
//!
//! Every value is taken from the real CS2 `.vpcf_c` profiles parsed by
//! `vibe_cs_source_assets::native_sprites::particles` (dumped from the installed game):
//! - `molotovEndSmoke` (`molotov_groundfire_endcap_groundsmoke`): `max_particles` 65, radius 10..20,
//!   alpha 0.078431..0.352941, color (117, 118, 112), `render_tint` (39, 39, 39), `color_fade`
//!   (252, 183, 172) over life 0.5..1.0, initial velocity z -2..5.
//! - `molotovEndSmoke` has no lifetime initializer, so lifetime / buoyancy / drag are borrowed from
//!   the sibling `molotovEmbers` (`molotov_groundfire_child_embers`): life 1.5..2.0, gravity z +35,
//!   drag 0.05. Absolute fade-out 0.5..0.75 s is borrowed from `molotovBase`.
//! - Spawn height = `molotovBase` radius (25): soot leaves the top of the burning base glow.
//! - Incendiary soot uses the lighter grey `incendiaryNapalm` color (169, 163, 147).

use glam::Vec3;
use vibe_cs_source_assets::NativeSpriteFrame;

use super::{
    GroundFireSystem,
    math::{
        FireRng, fire_movement, fire_step_damping, hash01, lerp, smoothstep, srgb_u8_to_linear,
    },
    types::{FireOrientation, FireParticle, FireShaderKind, FireSheetId, GOLDEN_STEP},
};
use crate::fx_gpu::sample_sequence_frame;

pub(super) const SOOT_MAX_PARTICLES: usize = 65;
const SOOT_RADIUS: [f32; 2] = [10.0, 20.0];
const SOOT_ALPHA: [f32; 2] = [0.078_431, 0.352_941];
const SOOT_COLOR_MOLOTOV: [f32; 3] = [117.0, 118.0, 112.0];
const SOOT_COLOR_INCENDIARY: [f32; 3] = [169.0, 163.0, 147.0];
const SOOT_COLOR_FADE: [f32; 3] = [252.0, 183.0, 172.0];
const SOOT_COLOR_FADE_WINDOW: [f32; 2] = [0.5, 1.0];
const SOOT_RENDER_TINT: f32 = 39.0 / 255.0;
const SOOT_VELOCITY_Z: [f32; 2] = [-2.0, 5.0];
const SOOT_LIFE: [f32; 2] = [1.5, 2.0];
const SOOT_GRAVITY_Z: f32 = 35.0;
const SOOT_DRAG: f32 = 0.05;
const SOOT_FADE_OUT: [f32; 2] = [0.5, 0.75];
const SOOT_SPAWN_HEIGHT: f32 = 25.0;
/// Onset ramp shared with the ported molotov gas wisps (`emit_molotov.rs`).
const SOOT_FADE_IN_T: f32 = 0.15;

fn linear_rgb(srgb: [f32; 3]) -> [f32; 3] {
    srgb.map(|c| srgb_u8_to_linear(c) * SOOT_RENDER_TINT)
}

impl GroundFireSystem {
    /// Emits up to [`SOOT_MAX_PARTICLES`] premultiplied dark soot billows per fire, spread across the
    /// burning `sites` (`(position, strength)`), with a steady emission rate of `max / life_max`.
    pub(super) fn emit_soot_plumes(
        &mut self,
        sites: &[(Vec3, f32)],
        is_ct: bool,
        age: f32,
        fire_id: u64,
    ) {
        if sites.is_empty() {
            return;
        }
        let damping = fire_step_damping(1.0 - SOOT_DRAG);
        let rate = SOOT_MAX_PARTICLES as f32 / SOOT_LIFE[1];
        let latest = (age * rate).floor() as i32;
        let base_seed = hash01(fire_id as u32 ^ 0x500F);
        let albedo = linear_rgb(if is_ct {
            SOOT_COLOR_INCENDIARY
        } else {
            SOOT_COLOR_MOLOTOV
        });
        let fade_rgb = linear_rgb(SOOT_COLOR_FADE);
        let mut emitted = 0;
        for cycle in (0..=latest).rev() {
            if emitted >= SOOT_MAX_PARTICLES {
                break;
            }
            let born = cycle as f32 / rate;
            let elapsed = age - born;
            if elapsed >= SOOT_LIFE[1] {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((base_seed + cycle as f32 * GOLDEN_STEP).fract());
            let lifetime = lerp(SOOT_LIFE[0], SOOT_LIFE[1], rng.next());
            let t = elapsed / lifetime;
            if t >= 1.0 {
                continue;
            }
            let (site, strength) =
                sites[((rng.next() * sites.len() as f32) as usize).min(sites.len() - 1)];
            let radius = lerp(SOOT_RADIUS[0], SOOT_RADIUS[1], rng.next());
            let angle = rng.next() * std::f32::consts::TAU;
            let reach = radius * rng.next().sqrt();
            let v0 = lerp(SOOT_VELOCITY_Z[0], SOOT_VELOCITY_Z[1], rng.next());
            let rise = fire_movement(elapsed, v0, SOOT_GRAVITY_Z, damping);
            let fade_out = lerp(SOOT_FADE_OUT[0], SOOT_FADE_OUT[1], rng.next());
            let alpha = lerp(SOOT_ALPHA[0], SOOT_ALPHA[1], rng.next())
                * strength
                * smoothstep(0.0, SOOT_FADE_IN_T, t)
                * (1.0 - smoothstep(lifetime - fade_out, lifetime, elapsed));
            if alpha <= 1.0 / 255.0 {
                continue;
            }
            let fade = smoothstep(SOOT_COLOR_FADE_WINDOW[0], SOOT_COLOR_FADE_WINDOW[1], t);
            let frame = if self.seq_pool.incendiary_gas.is_empty() {
                NativeSpriteFrame {
                    duration: 1.0,
                    cropped: [0.0, 0.0, 1.0, 1.0],
                    uncropped: [0.0, 0.0, 1.0, 1.0],
                }
            } else {
                let idx = ((rng.next() * self.seq_pool.incendiary_gas.len() as f32) as usize)
                    .min(self.seq_pool.incendiary_gas.len() - 1);
                sample_sequence_frame(&self.seq_pool.incendiary_gas[idx], t)
            };
            self.particles.push(FireParticle {
                pos_world: Vec3::new(
                    site.x + reach * angle.cos(),
                    site.y + SOOT_SPAWN_HEIGHT + rise,
                    site.z - reach * angle.sin(),
                ),
                width: radius,
                height: radius * 2.0,
                roll_rad: angle,
                color: [
                    lerp(albedo[0], fade_rgb[0], fade),
                    lerp(albedo[1], fade_rgb[1], fade),
                    lerp(albedo[2], fade_rgb[2], fade),
                    alpha,
                ],
                sheet: FireSheetId::IncendiaryGas,
                shader_kind: FireShaderKind::Soot,
                frame,
                orientation: FireOrientation::Billboard,
                // Warm under-glow weight: strongest while the puff still sits in the flame.
                extra: 1.0 - t,
                angular_radius: radius,
            });
            emitted += 1;
        }
    }
}
