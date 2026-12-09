use glam::{Quat, Vec3};

use super::{
    CombatFxSystem,
    geometry::{c4_led_blink_pulse, hash01},
    types::{
        ActiveParticle, BreakableEvent, CASING_SIM_HZ, DEBRIS_SIM_HZ, DebrisShard,
        DynamicPointLight, FlyingGrenadeState, GrenadeKind, MagDropEvent, PlantedC4State,
        RigidBodyProp, SheetId,
    },
};
use crate::decals_gpu::{SurfaceMaterialKind, WorldCollisionBvh};

impl CombatFxSystem {
    pub(super) fn spawn_dropped_mag(&mut self, ev: &MagDropEvent) {
        if self.casings_and_mags.len() >= 120 {
            self.casings_and_mags.remove(0);
        }
        let lower = ev.weapon.to_ascii_lowercase();
        let scale = if lower.contains("pistol")
            || lower.contains("glock")
            || lower.contains("usp")
            || lower.contains("deagle")
        {
            Vec3::new(0.75, 0.72, 0.75)
        } else {
            Vec3::ONE
        };
        self.casings_and_mags.push(RigidBodyProp {
            pos: ev.position_world,
            vel: ev.velocity_world,
            rot: Quat::from_euler(
                glam::EulerRot::XYZ,
                hash01(ev.seed) * std::f32::consts::TAU,
                hash01(ev.seed ^ 0x03) * std::f32::consts::TAU,
                0.0,
            ),
            ang_vel: Vec3::new(
                (hash01(ev.seed ^ 0x0B) - 0.5) * 12.0,
                (hash01(ev.seed ^ 0x0D) - 0.5) * 10.0,
                (hash01(ev.seed ^ 0x11) - 0.5) * 12.0,
            ),
            radius: 2.2,
            scale,
            age: 0.0,
            life: 6.5,
            bounces: 0,
            settled: false,
            color: [0.16, 0.17, 0.19, 1.0],
            metalness: 0.65,
            roughness: 0.48,
            is_mag: true,
        });
    }

    pub(super) fn spawn_breakable_debris(&mut self, ev: &BreakableEvent) {
        let (color, metalness, roughness, count) = match ev.material {
            SurfaceMaterialKind::Glass => ([0.78, 0.90, 0.96, 0.78], 0.15, 0.12, 18u32),
            SurfaceMaterialKind::Wood => ([0.55, 0.38, 0.22, 1.0], 0.05, 0.78, 14u32),
            SurfaceMaterialKind::Metal => ([0.48, 0.52, 0.56, 1.0], 0.85, 0.32, 12u32),
            _ => ([0.62, 0.60, 0.56, 1.0], 0.05, 0.85, 12u32),
        };
        let ext = ev.half_extents.max(Vec3::splat(6.0));

        for i in 0..count {
            let s = ev.seed.wrapping_add(ev.prop_id as u32 * 97 + i * 31);
            let offset = Vec3::new(
                (hash01(s) - 0.5) * 2.0 * ext.x,
                (hash01(s ^ 3) - 0.5) * 2.0 * ext.y,
                (hash01(s ^ 5) - 0.5) * 2.0 * ext.z,
            );
            let vel = Vec3::new(
                (hash01(s ^ 0x07) - 0.5) * 165.0,
                40.0 + hash01(s ^ 0x09) * 115.0,
                (hash01(s ^ 0x0B) - 0.5) * 165.0,
            );
            let shard_scale = Vec3::new(
                3.0 + hash01(s ^ 0x0D) * 5.5,
                0.7 + hash01(s ^ 0x0F) * 1.4,
                2.5 + hash01(s ^ 0x11) * 4.5,
            );
            if self.debris_shards.len() >= 192 {
                self.debris_shards.remove(0);
            }
            self.debris_shards.push(DebrisShard {
                pos: ev.position_world + offset,
                vel,
                rot: Quat::from_euler(
                    glam::EulerRot::XYZ,
                    hash01(s ^ 0x13) * std::f32::consts::TAU,
                    hash01(s ^ 0x15) * std::f32::consts::TAU,
                    hash01(s ^ 0x17) * std::f32::consts::TAU,
                ),
                ang_vel: Vec3::new(
                    (hash01(s ^ 0x19) - 0.5) * 18.0,
                    (hash01(s ^ 0x1B) - 0.5) * 18.0,
                    (hash01(s ^ 0x1D) - 0.5) * 18.0,
                ),
                scale: shard_scale,
                age: 0.0,
                life: 3.2,
                bounces: 0,
                color,
                metalness,
                roughness,
            });
        }

        // Dust burst on prop shatter.
        for i in 0..4u32 {
            let s = ev.seed.wrapping_add(400 + i * 29);
            self.particles.push(ActiveParticle {
                pos: ev.position_world
                    + Vec3::new(
                        (hash01(s) - 0.5) * ext.x,
                        (hash01(s ^ 3) - 0.5) * ext.y,
                        (hash01(s ^ 5) - 0.5) * ext.z,
                    ),
                vel: Vec3::new((hash01(s ^ 7) - 0.5) * 45.0, 22.0, (hash01(s ^ 9) - 0.5) * 45.0),
                gravity: 10.0,
                drag: 2.0,
                age: 0.0,
                life: 0.9,
                size_start: 14.0,
                size_end: 42.0,
                roll: hash01(s ^ 0x0B) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x0D) - 0.5) * 1.6,
                color: [color[0], color[1], color[2], 0.42],
                sheet: SheetId::ImpactDust,
                additive: false,
                mode: 0.0,
                lit_factor: 0.9,
                soft_depth: 14.0,
                seq_seed: s,
                ..Default::default()
            });
        }
    }

    /// Emits authentic CS2 fire-grenade ember/smoke trail particles (`GRENADE_TRAIL_CONFIG`:
    /// 48 Hz, life 0.25s, min speed 16 u/s) instead of an invented team-colored ribbon strip.
    pub(super) fn emit_grenade_trail_embers(&mut self, flying: &[FlyingGrenadeState], dt: f32) {
        const TRAIL_STEP: f32 = 1.0 / 48.0;
        if dt <= 0.0 {
            return;
        }
        self.trail_accum = (self.trail_accum + dt).min(0.12);
        while self.trail_accum >= TRAIL_STEP {
            self.trail_accum -= TRAIL_STEP;
            for g in flying {
                if !matches!(g.kind, GrenadeKind::Molotov | GrenadeKind::Incendiary) {
                    continue;
                }
                if g.velocity_world.length_squared() < 16.0 * 16.0 {
                    continue;
                }
                let s = (g.id as u32) ^ ((self.sim_time_sec * 1000.0) as u32);
                self.particles.push(ActiveParticle {
                    pos: g.position_world,
                    vel: -g.velocity_world * 0.08 + Vec3::Y * (12.0 + hash01(s) * 10.0),
                    gravity: -8.0,
                    drag: 3.0,
                    life: 0.25,
                    size_start: 3.5,
                    size_end: 8.0,
                    roll: hash01(s ^ 3) * std::f32::consts::TAU,
                    spin: (hash01(s ^ 5) - 0.5) * 4.0,
                    color: [2.4, 0.95, 0.25, 0.78],
                    sheet: SheetId::HeFlame,
                    additive: true,
                    soft_depth: 6.0,
                    seq_seed: s,
                    ..Default::default()
                });
            }
        }
    }

    pub(super) fn emit_c4_lights(&mut self, c4: &PlantedC4State) {
        if c4.defused {
            return;
        }
        if let Some(det_age) = c4.detonated_age_sec {
            if (0.0..0.65).contains(&det_age) {
                let power = (-det_age * 7.5).exp();
                self.point_lights.push(DynamicPointLight {
                    center_world: c4.position_world + Vec3::Y * 18.0,
                    color: [1.0, 0.44, 0.16],
                    radius: 560.0,
                    intensity: 18.0 * power,
                });
            }
            return;
        }
        let pulse = c4_led_blink_pulse(c4.planted_age_sec, c4.timer_sec.max(5.0));
        if pulse > 0.01 {
            self.point_lights.push(DynamicPointLight {
                center_world: c4.position_world + Vec3::new(3.5, 6.2, 1.75),
                color: [1.0, 0.02, 0.01],
                radius: 112.0,
                intensity: 2.2 * pulse,
            });
        }
    }

    /// Fixed-timestep 60Hz rigid-body physics for shell casings & dropped magazines.
    pub(super) fn step_casings_60hz(&mut self, dt: f32, bvh: Option<&WorldCollisionBvh>) {
        let fixed_dt = 1.0 / CASING_SIM_HZ;
        self.casing_accum = (self.casing_accum + dt).min(0.15);
        while self.casing_accum >= fixed_dt {
            self.casing_accum -= fixed_dt;
            for body in &mut self.casings_and_mags {
                body.age += fixed_dt;
                if body.settled {
                    continue;
                }
                let gravity = if body.is_mag { 420.0 } else { 320.0 };
                body.vel.y -= gravity * fixed_dt;
                let next_pos = body.pos + body.vel * fixed_dt;

                if let Some(bvh) = bvh {
                    let delta = next_pos - body.pos;
                    let dist = delta.length();
                    if dist > 1e-4 {
                        let dir = delta / dist;
                        if let Some(hit) = bvh.raycast(body.pos, dir, dist + body.radius) {
                            let is_floor = hit.normal.y >= 0.65;
                            let rest = if is_floor { 0.38 } else { 0.48 };
                            let friction = if is_floor { 0.42 } else { 0.28 };
                            let spin_damp = if is_floor { 0.68 } else { 0.80 };

                            let vn = body.vel.dot(hit.normal);
                            if vn < 0.0 {
                                let v_normal = hit.normal * vn;
                                let v_tan = body.vel - v_normal;
                                body.vel = v_tan * (1.0 - friction) - v_normal * rest;
                                body.ang_vel *= spin_damp;
                                body.bounces += 1;
                            }
                            body.pos = hit.point + hit.normal * (body.radius + 0.15);
                            if is_floor && (body.bounces >= 3 || body.vel.length_squared() < 100.0)
                            {
                                body.vel = Vec3::ZERO;
                                body.ang_vel = Vec3::ZERO;
                                body.settled = true;
                            }
                        } else {
                            body.pos = next_pos;
                        }
                    }
                } else {
                    body.pos = next_pos;
                }

                // Integrate angular velocity.
                let ang_speed = body.ang_vel.length();
                if ang_speed > 1e-3 {
                    let dq = Quat::from_axis_angle(body.ang_vel / ang_speed, ang_speed * fixed_dt);
                    body.rot = (dq * body.rot).normalize();
                    body.ang_vel *= 0.992;
                }
            }
        }
        self.casings_and_mags.retain(|b| b.age < b.life);
    }

    /// Fixed-timestep 90Hz rigid-body physics for breakable prop debris shards.
    pub(super) fn step_debris_90hz(&mut self, dt: f32, bvh: Option<&WorldCollisionBvh>) {
        let fixed_dt = 1.0 / DEBRIS_SIM_HZ;
        self.debris_accum = (self.debris_accum + dt).min(0.15);
        while self.debris_accum >= fixed_dt {
            self.debris_accum -= fixed_dt;
            for shard in &mut self.debris_shards {
                shard.age += fixed_dt;
                shard.vel.y -= 540.0 * fixed_dt;
                let next_pos = shard.pos + shard.vel * fixed_dt;
                let radius = shard.scale.y.max(0.8);

                if let Some(bvh) = bvh {
                    let delta = next_pos - shard.pos;
                    let dist = delta.length();
                    if dist > 1e-4 {
                        let dir = delta / dist;
                        if let Some(hit) = bvh.raycast(shard.pos, dir, dist + radius) {
                            let vn = shard.vel.dot(hit.normal);
                            if vn < 0.0 {
                                let v_normal = hit.normal * vn;
                                let v_tan = shard.vel - v_normal;
                                shard.vel = v_tan * 0.62 - v_normal * 0.34;
                                shard.ang_vel *= 0.65;
                                shard.bounces += 1;
                            }
                            shard.pos = hit.point + hit.normal * (radius + 0.15);
                        } else {
                            shard.pos = next_pos;
                        }
                    }
                } else {
                    shard.pos = next_pos;
                }

                let ang_speed = shard.ang_vel.length();
                if ang_speed > 1e-3 {
                    let dq = Quat::from_axis_angle(shard.ang_vel / ang_speed, ang_speed * fixed_dt);
                    shard.rot = (dq * shard.rot).normalize();
                    shard.ang_vel *= 0.994;
                }
            }
        }
        self.debris_shards.retain(|s| s.age < s.life);
    }
}
