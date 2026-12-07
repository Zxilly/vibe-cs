use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        FireRng, emission_count, emission_time, fire_curve, fire_movement, fire_step_damping,
        hash01, lerp, project_to_ground, smoothstep, srgb_u8_to_linear, srgb_unit_to_linear,
    },
    types::{
        FIRE_ANIMATION_CURVE, FireOrientation, FireParticle, FireShaderKind, FireSheetId,
        GOLDEN_STEP, GroundFireInput, MOLOTOV_GAS_FRAMES, MOLOTOV_ORIGIN_FRAMES,
    },
};
use crate::{decals_gpu::WorldCollisionBvh, fx_gpu::sample_sequence_frame};

impl GroundFireSystem {
    /// Exact port of `968dc392:groundFireSprites.ts:molotovOriginGlows` + `molotovGasGlows`.
    pub(super) fn emit_molotov_origin(
        &mut self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        age: f32,
        life: f32,
        atten: f32,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let origin_damping = fire_step_damping(0.8);
        let base_seed = hash01(fire.id as u32 ^ 0x51A7);

        // 1) Warm `molotov_fire01` origin flames (`id <= 7` on MainFire).
        let warm_fade = (1.0 - smoothstep(4.8, 5.7, age)) * atten;
        if warm_fade > 0.005 && !self.seq_pool.molotov_warm.is_empty() {
            let end = age.min(life).min(10.0);
            let latest = (end * (10.0 - 0.25 * end)).floor() as i32;
            for cycle in (1..=latest).rev() {
                let c = cycle as f32;
                let disc = (100.0 - c).max(0.0);
                let born = 2.0 * c / (10.0 + disc.sqrt());
                let elapsed = age - born;
                if elapsed >= 1.2 {
                    break;
                }
                if elapsed < 0.0 {
                    continue;
                }
                let mut rng = FireRng::new((base_seed + c * GOLDEN_STEP).fract());
                let lifetime = lerp(0.65, 1.2, rng.next());
                let t = elapsed / lifetime;
                if t >= 1.0 {
                    continue;
                }
                let seq_idx =
                    ((rng.next() * self.seq_pool.molotov_warm.len() as f32) as usize)
                        .min(self.seq_pool.molotov_warm.len() - 1);
                let birth_radius = lerp(28.0, 45.0, rng.next());
                let progress = t / (1.0 + (1.0 / 0.8 - 2.0) * (1.0 - t));
                let radius = birth_radius * lerp(1.5, 0.75, progress);
                let angle = rng.next() * std::f32::consts::TAU;
                let distance = 8.0 * rng.next().sqrt();
                let x = origin_world.x + distance * angle.cos();
                let z = origin_world.z - distance * angle.sin();
                let floor_y =
                    project_to_ground(Vec3::new(x, origin_world.y, z), bvh).y;
                let roll = lerp(-24.0_f32, 24.0, rng.next()).to_radians();
                let tint = rng.next();
                let alpha = 1.6
                    * lerp(0.471, 0.588, rng.next())
                    * warm_fade
                    * smoothstep(0.0, 0.08, t)
                    * (1.0 - smoothstep(0.5, 1.0, t));
                let rise = fire_movement(elapsed, 0.0, 150.0, origin_damping);
                let frame = sample_sequence_frame(
                    &self.seq_pool.molotov_warm[seq_idx],
                    fire_curve(MOLOTOV_ORIGIN_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + birth_radius * 0.1 + rise, z),
                    width: radius,
                    height: radius * 2.0,
                    roll_rad: roll,
                    color: [
                        srgb_u8_to_linear(lerp(244.0, 235.0, tint)),
                        srgb_u8_to_linear(lerp(237.0, 172.0, tint)),
                        srgb_u8_to_linear(lerp(208.0, 95.0, tint)),
                        alpha,
                    ],
                    sheet: FireSheetId::MainFire,
                    shader_kind: FireShaderKind::MolotovWarm,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            }
        }

        // 2) Rising Molotov gas wisps (`IncendiaryGas` BC3 sheet).
        let gas_fade = (1.0 - smoothstep(4.4, 5.5, age)) * atten;
        if gas_fade > 0.005 && !self.seq_pool.incendiary_gas.is_empty() {
            let end = age.min(0.9 * life);
            let latest = (end * (10.0 - 0.4 * end)).floor() as i32;
            let ignition_spread = lerp(2.0, 1.0, smoothstep(0.4, 1.2, age));
            for cycle in (1..=latest).rev() {
                let c = cycle as f32;
                let disc = (100.0 - 1.6 * c).max(0.0);
                let born = 2.0 * c / (10.0 + disc.sqrt());
                let elapsed = age - born;
                if elapsed >= 1.5 {
                    break;
                }
                if elapsed < 0.0 {
                    continue;
                }
                let t = elapsed / lerp(0.75, 1.5, born.fract());
                if t >= 1.0 {
                    continue;
                }
                let mut rng = FireRng::new((base_seed + (c + 0.5) * GOLDEN_STEP).fract());
                let angle = std::f32::consts::TAU * rng.next();
                let reach =
                    rng.next().cbrt() * lerp(5.0, 50.0, ((born - 2.0) / 6.0).clamp(0.0, 1.0));
                let x = origin_world.x + reach * angle.cos();
                let z = origin_world.z - reach * angle.sin();
                let floor_y =
                    project_to_ground(Vec3::new(x, origin_world.y, z), bvh).y;
                let base = lerp(24.0, 55.0, (born % 0.65) / 0.65);
                let radius = base * lerp(0.8, 1.2, t) * ignition_spread;
                let rise = fire_movement(elapsed, 20.0 * rng.next(), 250.0, origin_damping);
                let seq_idx =
                    ((rng.next() * self.seq_pool.incendiary_gas.len() as f32) as usize)
                        .min(self.seq_pool.incendiary_gas.len() - 1);
                let tint = rng.next();
                let roll = lerp(-45.0_f32, 45.0, born.fract()).to_radians();
                let alpha = gas_fade
                    * lerp(0.784, 0.98, rng.next())
                    * smoothstep(0.0, 0.15, t)
                    * (1.0 - smoothstep(0.5, 1.0, t));
                let frame = sample_sequence_frame(
                    &self.seq_pool.incendiary_gas[seq_idx],
                    fire_curve(MOLOTOV_GAS_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + 16.0 + 0.1 * base + rise, z),
                    width: radius,
                    height: radius * 2.0,
                    roll_rad: roll,
                    color: [
                        srgb_u8_to_linear(lerp(244.0, 231.0, tint)),
                        srgb_u8_to_linear(lerp(237.0, 215.0, tint)),
                        srgb_u8_to_linear(lerp(162.0, 160.0, tint)),
                        alpha,
                    ],
                    sheet: FireSheetId::IncendiaryGas,
                    shader_kind: FireShaderKind::MolotovGas,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            }
        }
    }

    /// Exact port of `968dc392:groundFireSprites.ts:mainGlows`.
    pub(super) fn emit_molotov_main_site(
        &mut self,
        site_pos: Vec3,
        seed: f32,
        age: f32,
        radius_scale: f32,
        strength: f32,
    ) {
        if self.seq_pool.main.is_empty() {
            return;
        }
        let main_damping = fire_step_damping(0.95);
        let phase = FireRng::new(seed).next();
        let latest = (emission_count(age, 1.0, 5.0) + phase).floor() as i32;
        for cycle in (0..=latest).rev() {
            let born = emission_time(cycle as f32, phase, 1.0, 5.0);
            let elapsed = age - born;
            if born < 0.0 || elapsed >= 1.1 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
            let lifespan = 1.0 + rng.next() * 0.1;
            let t = elapsed / lifespan;
            if t >= 1.0 {
                continue;
            }
            let seq_idx = ((rng.next() * self.seq_pool.main.len() as f32) as usize)
                .min(self.seq_pool.main.len() - 1);
            let radius = 20.0 + 45.0 * rng.next();
            let growth = t / ((1.0 / 0.75 - 2.0) * (1.0 - t) + 1.0);
            let size = 2.0 * radius * radius_scale * lerp(0.5, 1.0, growth);
            let jitter_x = (rng.next() - 0.5) * 10.0;
            let jitter_z = -(rng.next() - 0.5) * 10.0;
            let fade = 1.0 - smoothstep(0.85, 1.0, t);
            let alpha = smoothstep(0.0, 0.1, t) * fade * strength;
            let tint = rng.next();
            let ch = |end: f32| {
                let v = lerp(1.0, end / 255.0, tint) * fade;
                srgb_unit_to_linear(v)
            };
            let roll = lerp(-60.0_f32, 90.0, rng.next()).to_radians();
            let birth_y = site_pos.y - 10.0 * rng.next() + radius * lerp(0.01, 0.1, rng.next());
            let rise = fire_movement(elapsed, 0.0, 75.0, main_damping);
            let frame = sample_sequence_frame(
                &self.seq_pool.main[seq_idx],
                fire_curve(FIRE_ANIMATION_CURVE, t),
            );
            self.particles.push(FireParticle {
                pos_world: Vec3::new(site_pos.x + jitter_x, birth_y + rise, site_pos.z + jitter_z),
                width: size * 0.5,
                height: size,
                roll_rad: roll,
                color: [ch(117.0), ch(118.0), ch(112.0), alpha],
                sheet: FireSheetId::MainFire,
                shader_kind: FireShaderKind::MolotovMain,
                frame,
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: size * 0.5,
            });
        }
    }

    /// Exact port of `968dc392:groundFireSprites.ts:centerGlows`.
    pub(super) fn emit_molotov_center_site(
        &mut self,
        site_pos: Vec3,
        origin_world: Vec3,
        point_seed: f32,
        age: f32,
        strength: f32,
    ) {
        if self.seq_pool.molotov_center.is_empty() {
            return;
        }
        let center_damping = fire_step_damping(0.925);
        let seed = (point_seed + 0.382).fract();
        let phase = FireRng::new(seed).next();
        let latest = (emission_count(age, 0.7, 6.0) + phase).floor() as i32;
        let distance = site_pos.distance(origin_world);
        let spread = ((distance - 25.0) / 225.0).clamp(0.0, 1.0);
        let parent_radius = 30.0;
        for cycle in (0..=latest).rev() {
            let born = emission_time(cycle as f32, phase, 0.7, 6.0);
            let elapsed = age - born;
            if born < 0.0 || elapsed >= 2.0 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
            let lifetime = (1.0 + rng.next()) * lerp(0.75, 1.0, spread);
            let t = elapsed / lifetime;
            if t >= 1.0 {
                continue;
            }
            let seq_idx = ((rng.next() * self.seq_pool.molotov_center.len() as f32) as usize)
                .min(self.seq_pool.molotov_center.len() - 1);
            let radius =
                (parent_radius * lerp(1.1, 0.5, spread) * lerp(0.6, 1.2, t)).clamp(10.0, 55.0);
            let y = site_pos.y - 5.0 + 7.0 * rng.next();
            let intensity = lerp(0.392, 0.588, rng.next())
                * smoothstep(0.0, 0.125, t)
                * (1.0 - smoothstep(0.5, 1.0, t))
                * strength;
            let roll = lerp(-60.0_f32, 90.0, rng.next()).to_radians();
            let rise = fire_movement(elapsed, 0.0, 35.0, center_damping);
            let frame = sample_sequence_frame(&self.seq_pool.molotov_center[seq_idx], t);
            self.particles.push(FireParticle {
                pos_world: Vec3::new(site_pos.x, y + rise, site_pos.z),
                width: radius,
                height: radius * 2.0,
                roll_rad: roll,
                color: [1.0, 0.86, 0.62, intensity],
                sheet: FireSheetId::MolotovCenter,
                shader_kind: FireShaderKind::MolotovCenter,
                frame,
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: radius,
            });
        }
    }
}
