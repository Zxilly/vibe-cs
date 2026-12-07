use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        FireRng, emission_count, emission_time, fire_curve, fire_movement, fire_step_damping,
        gas_alpha_reference, hash01, lerp, project_to_ground, smoothstep, srgb_u8_to_linear,
    },
    types::{
        FireOrientation, FireParticle, FireShaderKind, FireSheetId, GOLDEN_STEP, GroundFireInput,
        IGNITION_BURST_FRAMES, IGNITION_SPRAY_FRAMES, MOLOTOV_GAS_FRAMES, MOLOTOV_ORIGIN_FRAMES,
    },
};
use crate::{decals_gpu::WorldCollisionBvh, fx_gpu::sample_sequence_frame};

impl GroundFireSystem {
    /// CT Incendiary origin ignition burst, pressurized spray, and warm origin flames
    /// matching `968dc392:incendiaryFlames.ts`.
    pub(super) fn emit_incendiary_origin(
        &mut self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        age: f32,
        life: f32,
        atten: f32,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let origin_damping = fire_step_damping(0.8);
        let base_seed = hash01(fire.id as u32 ^ 0xC710);

        // 1) CT Ignition Burst (0..1.65s).
        if age < 1.65 && !self.seq_pool.ct_ignition_burst.is_empty() {
            let burst_fade = (1.0 - smoothstep(0.72, 1.65, age)) * atten;
            for i in 0..6u32 {
                let mut rng = FireRng::new((base_seed + i as f32 * GOLDEN_STEP).fract());
                let life_i = lerp(1.2, 2.2, rng.next());
                let t = (age / life_i).clamp(0.0, 1.0);
                if t >= 1.0 {
                    continue;
                }
                let seq_idx =
                    ((rng.next() * self.seq_pool.ct_ignition_burst.len() as f32) as usize)
                        .min(self.seq_pool.ct_ignition_burst.len() - 1);
                let ang = (i as f32 / 6.0) * std::f32::consts::TAU + (rng.next() - 0.5) * 0.65;
                let reach = (8.0 + 36.0 * t) * (0.65 + 0.5 * rng.next());
                let lift = 10.0 + fire_movement(age, 18.0 * rng.next(), 15.0, origin_damping);
                let radius = (12.0 + 28.0 * smoothstep(0.0, 0.8, t)) * lerp(0.8, 1.25, rng.next());
                let frame = sample_sequence_frame(
                    &self.seq_pool.ct_ignition_burst[seq_idx],
                    fire_curve(IGNITION_BURST_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: origin_world + Vec3::new(ang.cos() * reach, lift, -ang.sin() * reach),
                    width: radius,
                    height: radius * 1.4,
                    roll_rad: (rng.next() - 0.5) * 0.8,
                    color: [1.0, 1.1, 1.35, burst_fade * (1.0 - smoothstep(0.3, 1.0, t))],
                    sheet: FireSheetId::CtIgnitionBurst,
                    shader_kind: FireShaderKind::CtIgnitionBurst,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            }
        }

        // 2) CT Ignition Spray (0..1.0s).
        if age < 1.0 && !self.seq_pool.main.is_empty() {
            let spray_fade = (1.0 - smoothstep(0.2, 1.0, age)) * atten;
            for i in 0..5u32 {
                let mut rng = FireRng::new((base_seed + 0.31 + i as f32 * GOLDEN_STEP).fract());
                let ang = (i as f32 / 5.0) * std::f32::consts::TAU + (rng.next() - 0.5) * 0.5;
                let reach = 14.0 + 52.0 * age * (0.7 + 0.5 * rng.next());
                let lift = 8.0 + 26.0 * age * (1.0 - 0.45 * age);
                let seq_idx = ((rng.next() * self.seq_pool.main.len() as f32) as usize)
                    .min(self.seq_pool.main.len() - 1);
                let frame = sample_sequence_frame(
                    &self.seq_pool.main[seq_idx],
                    fire_curve(IGNITION_SPRAY_FRAMES, age),
                );
                self.particles.push(FireParticle {
                    pos_world: origin_world + Vec3::new(ang.cos() * reach, lift, -ang.sin() * reach),
                    width: 10.0 + 12.0 * age,
                    height: 18.0 + 22.0 * age,
                    roll_rad: (rng.next() - 0.5) * 1.0,
                    color: [
                        srgb_u8_to_linear(251.0),
                        srgb_u8_to_linear(202.0),
                        srgb_u8_to_linear(159.0),
                        spray_fade * 0.45,
                    ],
                    sheet: FireSheetId::MainFire,
                    shader_kind: FireShaderKind::CtIgnitionSpray,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: 12.0,
                });
            }
        }

        // 3) Incendiary warm core flames + gas wisps near origin.
        let end = age.min(life).min(10.0);
        let latest = (end * (10.0 - 0.25 * end)).floor() as i32;
        for cycle in (1..=latest).rev() {
            let c = cycle as f32;
            let disc = (100.0 - c).max(0.0);
            let born = 2.0 * c / (10.0 + disc.sqrt());
            let elapsed = age - born;
            if elapsed >= 1.4 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((base_seed + c * GOLDEN_STEP).fract());
            let t = elapsed / lerp(0.7, 1.35, rng.next());
            if t >= 1.0 {
                continue;
            }
            let angle = rng.next() * std::f32::consts::TAU;
            let dist = 28.0 * rng.next().sqrt();
            let x = origin_world.x + dist * angle.cos();
            let z = origin_world.z - dist * angle.sin();
            let floor_y = project_to_ground(Vec3::new(x, origin_world.y, z), bvh).y;
            let radius = lerp(24.0, 44.0, rng.next()) * lerp(0.75, 1.15, t);
            let rise = fire_movement(elapsed, 0.0, 140.0, origin_damping);
            let alpha = atten
                * lerp(0.45, 0.72, rng.next())
                * smoothstep(0.0, 0.1, t)
                * (1.0 - smoothstep(0.55, 1.0, t));
            if cycle % 2 == 0 && !self.seq_pool.incendiary_fire.is_empty() {
                let seq_idx =
                    ((rng.next() * self.seq_pool.incendiary_fire.len() as f32) as usize)
                        .min(self.seq_pool.incendiary_fire.len() - 1);
                let frame = sample_sequence_frame(
                    &self.seq_pool.incendiary_fire[seq_idx],
                    fire_curve(MOLOTOV_ORIGIN_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + 10.0 + rise, z),
                    width: radius,
                    height: radius * 2.0,
                    roll_rad: (rng.next() - 0.5) * 0.8,
                    color: [1.0, 0.92, 0.78, alpha],
                    sheet: FireSheetId::IncendiaryOutline,
                    shader_kind: FireShaderKind::IncendiaryFlame,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            } else if !self.seq_pool.incendiary_gas.is_empty() {
                let seq_idx =
                    ((rng.next() * self.seq_pool.incendiary_gas.len() as f32) as usize)
                        .min(self.seq_pool.incendiary_gas.len() - 1);
                let frame = sample_sequence_frame(
                    &self.seq_pool.incendiary_gas[seq_idx],
                    fire_curve(MOLOTOV_GAS_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + 16.0 + rise, z),
                    width: radius * 0.9,
                    height: radius * 1.8,
                    roll_rad: (rng.next() - 0.5) * 1.0,
                    color: [0.95, 0.90, 0.72, alpha * 0.85],
                    sheet: FireSheetId::IncendiaryGas,
                    shader_kind: FireShaderKind::IncendiaryGas,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: gas_alpha_reference(age),
                    angular_radius: radius * 0.9,
                });
            }
        }
    }

    /// CT Incendiary per-site teal-cyan center flames (`id <= 5` on `IncendiaryOutline`).
    pub(super) fn emit_incendiary_center_site(
        &mut self,
        site_pos: Vec3,
        origin_world: Vec3,
        point_seed: f32,
        age: f32,
        life: f32,
        strength: f32,
    ) {
        if self.seq_pool.incendiary_center.is_empty() {
            return;
        }
        let damping = fire_step_damping(0.95);
        let seed = (point_seed + 0.382).fract();
        let phase = FireRng::new(seed).next();
        let latest = (emission_count(age, 0.85, (life - 1.0).max(1.0)) + phase).floor() as i32;
        let distance = site_pos.distance(origin_world);
        let spread = ((distance - 25.0) / 225.0).clamp(0.0, 1.0);
        for cycle in (0..=latest).rev() {
            let born = emission_time(cycle as f32, phase, 0.85, (life - 1.0).max(1.0));
            let elapsed = age - born;
            if born < 0.0 || elapsed >= 1.8 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
            let lifetime = (0.9 + 0.8 * rng.next()) * lerp(0.8, 1.0, spread);
            let t = elapsed / lifetime;
            if t >= 1.0 {
                continue;
            }
            let seq_idx = ((rng.next() * self.seq_pool.incendiary_center.len() as f32) as usize)
                .min(self.seq_pool.incendiary_center.len() - 1);
            let radius = (28.0 * lerp(1.1, 0.6, spread) * lerp(0.6, 1.15, t)).clamp(12.0, 48.0);
            let intensity = lerp(0.35, 0.62, rng.next())
                * smoothstep(0.0, 0.12, t)
                * (1.0 - smoothstep(0.55, 1.0, t))
                * strength;
            let rise = fire_movement(elapsed, 0.0, 40.0, damping);
            let frame = sample_sequence_frame(&self.seq_pool.incendiary_center[seq_idx], t);
            self.particles.push(FireParticle {
                pos_world: Vec3::new(site_pos.x, site_pos.y + 4.0 + rise, site_pos.z),
                width: radius,
                height: radius * 2.0,
                roll_rad: lerp(-45.0_f32, 45.0, rng.next()).to_radians(),
                color: [1.0, 0.96, 0.88, intensity],
                sheet: FireSheetId::IncendiaryOutline,
                shader_kind: FireShaderKind::IncendiaryCenter,
                frame,
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: radius,
            });
        }
    }
}
