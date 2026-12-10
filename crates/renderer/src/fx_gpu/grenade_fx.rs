//! Grenade flight trails/lights, wall/floor bounce sparks, POV Molotov wick flame, and
//! Molotov / Incendiary / Smoke detonation VFX.

use glam::{EulerRot, Quat, Vec3};

use super::{
    CombatFxSystem,
    geometry::{hash01, ortho_basis},
    types::{
        ActiveParticle, DebrisShard, DynamicPointLight, FlyingGrenadeState, GrenadeDetonateEvent,
        GrenadeKind, SheetId,
    },
};
use crate::decals_gpu::WorldCollisionBvh;

impl CombatFxSystem {
    /// Emits authentic CS2 fire-grenade flight effects:
    /// - T Molotov: tumbling bottle-neck lit rag flame, oily soot wisps, hot embers, & warm amber light.
    /// - CT Incendiary: blue-white/gold thermite fuse sparks, pale smoke wisp, & cool fuse light.
    pub(super) fn emit_grenade_trail_embers(&mut self, flying: &[FlyingGrenadeState], dt: f32) {
        const TRAIL_STEP: f32 = 1.0 / 48.0;
        // Per-frame dynamic flight lights (continuous, zero 48 Hz strobe).
        for g in flying {
            let phase = self.sim_time_sec * 23.0 + (g.id as f32) * 1.37;
            let flicker = 0.84 + 0.16 * (phase.sin() * 0.6 + (phase * 2.13).cos() * 0.4);
            match g.kind {
                GrenadeKind::Molotov => {
                    self.point_lights.push(DynamicPointLight {
                        center_world: g.position_world + Vec3::Y * 4.0,
                        color: [1.0, 0.52, 0.14],
                        radius: 132.0,
                        intensity: 3.4 * flicker,
                    });
                }
                GrenadeKind::Incendiary => {
                    self.point_lights.push(DynamicPointLight {
                        center_world: g.position_world + Vec3::Y * 3.0,
                        color: [0.84, 0.93, 1.0],
                        radius: 78.0,
                        intensity: 1.55 * flicker,
                    });
                }
                _ => {}
            }
        }

        if dt <= 0.0 {
            return;
        }
        self.trail_accum = (self.trail_accum + dt).min(0.12);
        while self.trail_accum >= TRAIL_STEP {
            self.trail_accum -= TRAIL_STEP;
            let step_seed = (self.sim_time_sec * 1000.0) as u32;
            for g in flying {
                let speed_sq = g.velocity_world.length_squared();
                let s = (g.id as u32).wrapping_mul(37) ^ step_seed;
                match g.kind {
                    GrenadeKind::Molotov => {
                        let spin_ang = g.age_sec * 6.8 + hash01(g.id as u32) * std::f32::consts::TAU;
                        let neck = Vec3::new(
                            spin_ang.cos() * 3.5,
                            spin_ang.sin().abs() * 4.5 + 1.5,
                            spin_ang.sin() * 3.5,
                        );
                        self.particles.push(ActiveParticle {
                            pos: g.position_world + neck,
                            vel: -g.velocity_world * 0.07 + Vec3::Y * (16.0 + hash01(s) * 12.0),
                            gravity: -14.0,
                            drag: 3.0,
                            life: 0.24,
                            size_start: 4.4,
                            size_end: 9.6,
                            roll: hash01(s ^ 3) * std::f32::consts::TAU,
                            spin: (hash01(s ^ 5) - 0.5) * 4.5,
                            color: [2.8, 1.05, 0.24, 0.86],
                            sheet: SheetId::HeFlame,
                            additive: true,
                            soft_depth: 6.0,
                            seq_seed: s,
                            ..Default::default()
                        });
                        if speed_sq >= 16.0 * 16.0 && (s & 1) == 0 {
                            self.particles.push(ActiveParticle {
                                pos: g.position_world + neck * 0.7,
                                vel: -g.velocity_world * 0.06 + Vec3::Y * 18.0,
                                gravity: -8.0,
                                drag: 2.2,
                                life: 0.36,
                                size_start: 3.4,
                                size_end: 10.5,
                                roll: hash01(s ^ 9) * std::f32::consts::TAU,
                                spin: (hash01(s ^ 0x0B) - 0.5) * 2.2,
                                color: [0.16, 0.15, 0.14, 0.34],
                                sheet: SheetId::HeSmoke,
                                lit_factor: 0.85,
                                soft_depth: 8.0,
                                seq_seed: s ^ 0x13,
                                ..Default::default()
                            });
                            self.particles.push(ActiveParticle {
                                pos: g.position_world + neck,
                                vel: -g.velocity_world * 0.22
                                    + Vec3::new(
                                        (hash01(s ^ 0x17) - 0.5) * 32.0,
                                        12.0 + hash01(s ^ 0x19) * 22.0,
                                        (hash01(s ^ 0x1B) - 0.5) * 32.0,
                                    ),
                                gravity: 180.0,
                                drag: 1.4,
                                life: 0.18,
                                size_start: 0.55,
                                size_end: 0.18,
                                color: [2.8, 1.15, 0.26, 0.82],
                                sheet: SheetId::Tracer,
                                additive: true,
                                velocity_streak: 0.022,
                                ..Default::default()
                            });
                        }
                    }
                    GrenadeKind::Incendiary => {
                        if speed_sq < 16.0 * 16.0 {
                            continue;
                        }
                        let spark_color = if (s & 1) == 0 {
                            [1.9, 2.35, 3.1, 0.88]
                        } else {
                            [2.7, 2.0, 0.88, 0.82]
                        };
                        self.particles.push(ActiveParticle {
                            pos: g.position_world + Vec3::Y * 2.5,
                            vel: -g.velocity_world * 0.18
                                + Vec3::new(
                                    (hash01(s ^ 3) - 0.5) * 52.0,
                                    18.0 + hash01(s ^ 5) * 36.0,
                                    (hash01(s ^ 7) - 0.5) * 52.0,
                                ),
                            gravity: 170.0,
                            drag: 1.5,
                            life: 0.15,
                            size_start: 0.62,
                            size_end: 0.20,
                            color: spark_color,
                            sheet: SheetId::Tracer,
                            additive: true,
                            velocity_streak: 0.024,
                            ..Default::default()
                        });
                        if (s & 1) == 0 {
                            self.particles.push(ActiveParticle {
                                pos: g.position_world,
                                vel: -g.velocity_world * 0.05 + Vec3::Y * 14.0,
                                gravity: -6.0,
                                drag: 2.6,
                                life: 0.28,
                                size_start: 2.8,
                                size_end: 8.4,
                                roll: hash01(s ^ 0x0D) * std::f32::consts::TAU,
                                spin: (hash01(s ^ 0x0F) - 0.5) * 2.6,
                                color: [0.82, 0.85, 0.90, 0.26],
                                sheet: SheetId::MuzzleSmoke,
                                lit_factor: 0.85,
                                soft_depth: 6.0,
                                seq_seed: s ^ 0x15,
                                ..Default::default()
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Detects wall/floor grenade bounces from velocity deflections across frames and emits
    /// subtle metallic bounce sparks and impact dust puffs (debounced per grenade).
    pub(super) fn detect_grenade_bounces(
        &mut self,
        flying: &[FlyingGrenadeState],
        bvh: Option<&WorldCollisionBvh>,
    ) {
        for g in flying {
            if let Some(&prev_vel) = self.prev_grenade_vel.get(&g.id) {
                let prev_speed = prev_vel.length();
                let cur_speed = g.velocity_world.length();
                if prev_speed > 110.0 && cur_speed > 35.0 {
                    let dv = g.velocity_world - prev_vel;
                    let cos_ang = (prev_vel / prev_speed).dot(g.velocity_world / cur_speed);
                    let cooled_down = self
                        .last_bounce_time
                        .get(&g.id)
                        .is_none_or(|&t| self.sim_time_sec - t >= 0.10);
                    if dv.length() > 155.0 && cos_ang < 0.72 && cooled_down {
                        self.last_bounce_time.insert(g.id, self.sim_time_sec);
                        let mut normal = dv.normalize_or_zero();
                        if normal.length_squared() < 0.5 {
                            normal = Vec3::Y;
                        }
                        if let Some(b) = bvh
                            && let Some(hit) = b.raycast(g.position_world, -normal, 12.0)
                        {
                            normal = hit.normal;
                        }
                        let (t, b_ax) = ortho_basis(normal);
                        let seed = (g.id as u32) ^ ((self.sim_time_sec * 1000.0) as u32);
                        self.spawn_sparks(
                            g.position_world,
                            normal,
                            t,
                            b_ax,
                            4,
                            [2.4, 1.65, 0.72],
                            seed,
                        );
                        self.particles.push(ActiveParticle {
                            pos: g.position_world + normal * 2.0,
                            vel: normal * 24.0 + Vec3::Y * 8.0,
                            gravity: 90.0,
                            drag: 2.8,
                            life: 0.34,
                            size_start: 4.0,
                            size_end: 12.0,
                            roll: hash01(seed ^ 7) * std::f32::consts::TAU,
                            spin: (hash01(seed ^ 9) - 0.5) * 2.5,
                            color: [0.74, 0.72, 0.68, 0.38],
                            sheet: SheetId::ImpactDust,
                            lit_factor: 0.9,
                            soft_depth: 8.0,
                            seq_seed: seed,
                            ..Default::default()
                        });
                    }
                }
            }
            self.prev_grenade_vel.insert(g.id, g.velocity_world);
        }
        self.prev_grenade_vel
            .retain(|id, _| flying.iter().any(|g| g.id == *id));
        self.last_bounce_time
            .retain(|id, _| flying.iter().any(|g| g.id == *id));
    }

    /// Emits a flickering first-person POV-overlay wick flame at the held Molotov bottle neck.
    pub(super) fn emit_pov_molotov_wick_flame(&mut self, wick_world: Option<Vec3>, dt: f32) {
        const STEP: f32 = 1.0 / 36.0;
        let Some(pos) = wick_world else {
            self.molotov_wick_accum = 0.0;
            return;
        };
        let emit_step = if dt <= 0.0 {
            !self
                .particles
                .iter()
                .any(|p| p.pov_overlay && p.sheet == SheetId::HeFlame)
        } else {
            self.molotov_wick_accum = (self.molotov_wick_accum + dt).min(0.09);
            if self.molotov_wick_accum >= STEP {
                self.molotov_wick_accum -= STEP;
                true
            } else {
                false
            }
        };
        if !emit_step {
            return;
        }
        let s = ((self.sim_time_sec * 1000.0) as u32).wrapping_mul(29) ^ 0x5A31;
        let flicker = 0.86 + 0.28 * hash01(s);
        self.particles.push(ActiveParticle {
            pos,
            vel: Vec3::new(
                (hash01(s ^ 3) - 0.5) * 4.0,
                14.0 + hash01(s ^ 5) * 6.0,
                (hash01(s ^ 7) - 0.5) * 4.0,
            ),
            gravity: -18.0,
            drag: 4.5,
            life: 0.085,
            size_start: 2.3 * flicker,
            size_end: 4.2 * flicker,
            roll: hash01(s ^ 9) * std::f32::consts::TAU,
            spin: (hash01(s ^ 0x0B) - 0.5) * 5.0,
            color: [2.7 * flicker, 1.15 * flicker, 0.28 * flicker, 0.90],
            sheet: SheetId::HeFlame,
            additive: true,
            soft_depth: 0.0,
            seq_seed: s,
            pov_overlay: true,
            ..Default::default()
        });
    }

    pub(super) fn spawn_molotov_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        // Bottle shatter glass shards + fuel splash fireball + ignition flash light.
        for i in 0..12u32 {
            let s = ev.seed.wrapping_add(300 + i * 31);
            let ang = hash01(s) * std::f32::consts::TAU;
            let spd = 65.0 + hash01(s ^ 3) * 115.0;
            if self.debris_shards.len() >= 192 {
                self.debris_shards.remove(0);
            }
            self.debris_shards.push(DebrisShard {
                pos: ev.position_world + Vec3::new(ang.cos() * 4.0, 5.0, ang.sin() * 4.0),
                vel: Vec3::new(ang.cos() * spd, 55.0 + hash01(s ^ 5) * 95.0, ang.sin() * spd),
                rot: Quat::from_euler(
                    EulerRot::XYZ,
                    hash01(s ^ 7) * std::f32::consts::TAU,
                    hash01(s ^ 9) * std::f32::consts::TAU,
                    hash01(s ^ 0x0B) * std::f32::consts::TAU,
                ),
                ang_vel: Vec3::new(
                    (hash01(s ^ 0x0D) - 0.5) * 20.0,
                    (hash01(s ^ 0x0F) - 0.5) * 20.0,
                    (hash01(s ^ 0x11) - 0.5) * 20.0,
                ),
                scale: Vec3::new(
                    1.5 + hash01(s ^ 0x13) * 1.8,
                    0.35 + hash01(s ^ 0x15) * 0.45,
                    1.2 + hash01(s ^ 0x17) * 1.5,
                ),
                age: 0.0,
                life: 2.6,
                bounces: 0,
                color: [0.42, 0.54, 0.34, 0.82],
                metalness: 0.12,
                roughness: 0.10,
            });
        }
        self.particles.push(ActiveParticle {
            pos: ev.position_world + Vec3::Y * 10.0,
            life: 0.16,
            size_start: 28.0,
            size_end: 64.0,
            color: [5.2, 2.2, 0.55, 0.95],
            sheet: SheetId::HeFlare,
            additive: true,
            soft_depth: 14.0,
            ..Default::default()
        });
        for i in 0..5u32 {
            let s = ev.seed.wrapping_add(340 + i * 29);
            let ang = hash01(s) * std::f32::consts::TAU;
            self.particles.push(ActiveParticle {
                pos: ev.position_world + Vec3::new(ang.cos() * 10.0, 8.0, ang.sin() * 10.0),
                vel: Vec3::new(ang.cos() * 55.0, 48.0 + hash01(s ^ 3) * 45.0, ang.sin() * 55.0),
                gravity: 10.0,
                drag: 2.4,
                life: 0.34 + hash01(s ^ 5) * 0.16,
                size_start: 16.0,
                size_end: 46.0,
                roll: hash01(s ^ 7) * std::f32::consts::TAU,
                spin: (hash01(s ^ 9) - 0.5) * 3.0,
                color: [3.2, 1.25, 0.28, 0.90],
                sheet: SheetId::HeFlame,
                additive: true,
                soft_depth: 16.0,
                seq_seed: s,
                ..Default::default()
            });
        }
        for i in 0..3u32 {
            let s = ev.seed.wrapping_add(370 + i * 23);
            let ang = hash01(s) * std::f32::consts::TAU;
            self.particles.push(ActiveParticle {
                pos: ev.position_world + Vec3::new(ang.cos() * 12.0, 12.0, ang.sin() * 12.0),
                vel: Vec3::new(ang.cos() * 34.0, 40.0 + hash01(s ^ 3) * 24.0, ang.sin() * 34.0),
                gravity: -12.0,
                drag: 1.8,
                life: 0.95,
                size_start: 18.0,
                size_end: 56.0,
                roll: hash01(s ^ 5) * std::f32::consts::TAU,
                spin: (hash01(s ^ 7) - 0.5) * 1.6,
                color: [0.20, 0.18, 0.17, 0.52],
                sheet: SheetId::HeSmoke,
                lit_factor: 0.85,
                soft_depth: 20.0,
                seq_seed: s,
                ..Default::default()
            });
        }
        self.point_lights.push(DynamicPointLight {
            center_world: ev.position_world + Vec3::Y * 14.0,
            color: [1.0, 0.48, 0.14],
            radius: 280.0,
            intensity: 11.0,
        });
    }

    pub(super) fn spawn_incendiary_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        // CT thermite ignition flash + blue-white sparks + hot ignition flames.
        self.particles.push(ActiveParticle {
            pos: ev.position_world + Vec3::Y * 10.0,
            life: 0.18,
            size_start: 26.0,
            size_end: 68.0,
            color: [4.2, 4.8, 6.0, 0.96],
            sheet: SheetId::FlashSprite,
            additive: true,
            soft_depth: 14.0,
            ..Default::default()
        });
        self.spawn_sparks(
            ev.position_world + Vec3::Y * 6.0,
            Vec3::Y,
            Vec3::X,
            Vec3::Z,
            12,
            [2.4, 2.8, 3.6],
            ev.seed ^ 0x41,
        );
        for i in 0..4u32 {
            let s = ev.seed.wrapping_add(410 + i * 27);
            let ang = hash01(s) * std::f32::consts::TAU;
            self.particles.push(ActiveParticle {
                pos: ev.position_world + Vec3::new(ang.cos() * 8.0, 8.0, ang.sin() * 8.0),
                vel: Vec3::new(ang.cos() * 48.0, 42.0 + hash01(s ^ 3) * 40.0, ang.sin() * 48.0),
                gravity: 12.0,
                drag: 2.5,
                life: 0.30 + hash01(s ^ 5) * 0.12,
                size_start: 14.0,
                size_end: 38.0,
                roll: hash01(s ^ 7) * std::f32::consts::TAU,
                spin: (hash01(s ^ 9) - 0.5) * 3.0,
                color: [3.0, 2.15, 1.15, 0.88],
                sheet: SheetId::HeFlame,
                additive: true,
                soft_depth: 14.0,
                seq_seed: s,
                ..Default::default()
            });
        }
        self.point_lights.push(DynamicPointLight {
            center_world: ev.position_world + Vec3::Y * 14.0,
            color: [0.85, 0.93, 1.0],
            radius: 260.0,
            intensity: 12.0,
        });
    }

    pub(super) fn spawn_smoke_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        // Initial pressurized smoke canister gas/dust pop + vent sparks.
        for i in 0..4u32 {
            let s = ev.seed.wrapping_add(450 + i * 23);
            let ang = (i as f32 / 4.0) * std::f32::consts::TAU + hash01(s) * 0.7;
            self.particles.push(ActiveParticle {
                pos: ev.position_world + Vec3::new(ang.cos() * 8.0, 6.0, ang.sin() * 8.0),
                vel: Vec3::new(ang.cos() * 44.0, 24.0 + hash01(s ^ 3) * 20.0, ang.sin() * 44.0),
                gravity: 10.0,
                drag: 2.4,
                life: 0.58 + hash01(s ^ 5) * 0.22,
                size_start: 14.0,
                size_end: 48.0,
                roll: hash01(s ^ 7) * std::f32::consts::TAU,
                spin: (hash01(s ^ 9) - 0.5) * 2.0,
                color: [0.80, 0.82, 0.84, 0.52],
                sheet: SheetId::MuzzleSmoke,
                lit_factor: 0.9,
                soft_depth: 18.0,
                seq_seed: s,
                ..Default::default()
            });
        }
        self.spawn_sparks(
            ev.position_world + Vec3::Y * 4.0,
            Vec3::Y,
            Vec3::X,
            Vec3::Z,
            3,
            [2.4, 1.9, 1.1],
            ev.seed ^ 0x63,
        );
    }
}
