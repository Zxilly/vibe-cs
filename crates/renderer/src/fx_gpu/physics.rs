use glam::{Quat, Vec3};

use super::{
    CombatFxSystem,
    geometry::{c4_led_blink_pulse, hash01},
    types::{
        ActiveParticle, BreakableEvent, CASING_GRAVITY, CASING_SIM_HZ, DEBRIS_SIM_HZ, DebrisShard,
        DynamicPointLight, MagDropEvent, PlantedC4State, RigidBodyProp, SheetId,
    },
};
use crate::decals_gpu::{SurfaceMaterialKind, WorldCollisionBvh};

impl RigidBodyProp {
    /// Each emitter starts its own 60 Hz clock. Keep collisions on that grid
    /// and present the fractional step, even when exporting above 60 fps.
    pub(super) fn advance(&mut self, dt: f32, bvh: Option<&WorldCollisionBvh>) {
        let steps = |age: f32| (age * CASING_SIM_HZ + 1e-4).floor() as u32;
        let from = steps(self.age);
        self.age += dt;
        if let Some((pos, rot)) = self.fixed_pose.take() {
            self.pos = pos;
            self.rot = rot;
        }
        let to = steps(self.age);
        for _ in from..to {
            if self.settled {
                return;
            }
            self.step_fixed(bvh);
        }
        let fraction = self.age * CASING_SIM_HZ - to as f32;
        if !self.settled && fraction > 0. {
            // Interpolate towards the collision-resolved pose. Predicting
            // from velocity alone would carry the brass through a wall.
            let mut next = self.clone();
            next.step_fixed(bvh);
            self.fixed_pose = Some((self.pos, self.rot));
            self.pos = self.pos.lerp(next.pos, fraction);
            self.rot = self.rot.slerp(next.rot, fraction);
        }
    }

    fn step_fixed(&mut self, bvh: Option<&WorldCollisionBvh>) {
        let dt = 1. / CASING_SIM_HZ;
        self.vel.y -= self.gravity * dt;
        self.vel *= 1. - self.drag * dt;
        let next_pos = self.pos + self.vel * dt;

        if let Some(bvh) = bvh {
            let delta = next_pos - self.pos;
            let dist = delta.length();
            if dist > 1e-4 {
                let dir = delta / dist;
                if let Some(hit) = bvh.raycast(self.pos, dir, dist + self.radius) {
                    let is_floor = hit.normal.y >= 0.65;
                    let rest = if is_floor { 0.38 } else { 0.48 };
                    let friction = if is_floor { 0.42 } else { 0.28 };
                    let spin_damp = if is_floor { 0.68 } else { 0.80 };

                    let vn = self.vel.dot(hit.normal);
                    if vn < 0.0 {
                        let v_normal = hit.normal * vn;
                        let v_tan = self.vel - v_normal;
                        self.vel = v_tan * (1.0 - friction) - v_normal * rest;
                        self.ang_vel *= spin_damp;
                        self.bounces += 1;
                    }
                    self.pos = hit.point + hit.normal * (self.radius + 0.15);
                    if is_floor && (self.bounces >= 3 || self.vel.length_squared() < 100.0) {
                        self.vel = Vec3::ZERO;
                        self.ang_vel = Vec3::ZERO;
                        self.settled = true;
                    }
                } else {
                    self.pos = next_pos;
                }
            }
        } else {
            self.pos = next_pos;
        }

        // Integrate angular velocity.
        let ang_speed = self.ang_vel.length();
        if ang_speed > 1e-3 {
            let dq = Quat::from_axis_angle(self.ang_vel / ang_speed, ang_speed * dt);
            self.rot = (dq * self.rot).normalize();
            // RotateVector keeps a casing's sampled spin constant in flight.
            if self.casing.is_none() {
                self.ang_vel *= 0.992;
            }
        }
    }
}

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
            fixed_pose: None,
            vel: ev.velocity_world,
            gravity: CASING_GRAVITY,
            drag: 0.,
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
            // Unified with `animation_rig::MAGAZINE_LIFETIME_SEC` (10.0 s).
            life: crate::animation_rig::MAGAZINE_LIFETIME_SEC,
            bounces: 0,
            settled: false,
            color: [0.16, 0.17, 0.19, 1.0],
            metalness: 0.65,
            roughness: 0.48,
            casing: None,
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
                // Source `sv_gravity = 800` u/s² (same world gravity as casings & ragdolls).
                gravity: CASING_GRAVITY,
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
                vel: Vec3::new(
                    (hash01(s ^ 7) - 0.5) * 45.0,
                    22.0,
                    (hash01(s ^ 9) - 0.5) * 45.0,
                ),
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

    pub(super) fn emit_c4_lights(&mut self, c4: &PlantedC4State) {
        if c4.defused {
            return;
        }
        if let Some(det_age) = c4.detonated_age_sec {
            if (0.0..0.65).contains(&det_age) {
                let power = (-det_age * 7.5).exp();
                self.point_lights.push(DynamicPointLight {
                    inverse_square: false,
                    center_world: c4.position_world + Vec3::Y * 18.0,
                    color: [1.0, 0.44, 0.16],
                    radius: 560.0,
                    intensity: 18.0 * power,
                });
            }
            return;
        }
        let pulse = c4_led_blink_pulse(c4.planted_age_sec, c4.timer_sec.max(5.0));
        if let Some(led) = crate::shadows_gpu::DynamicPointLight::c4_led(
            c4.position_world + Vec3::new(3.5, 6.2, 1.75),
            pulse,
        ) {
            self.point_lights.push(DynamicPointLight {
                inverse_square: false,
                center_world: led.position,
                color: led.color.to_array(),
                radius: led.radius,
                intensity: led.intensity,
            });
        }
    }

    /// Fixed-timestep 60Hz rigid-body physics for shell casings & dropped magazines.
    pub(super) fn step_casings_60hz(&mut self, dt: f32, bvh: Option<&WorldCollisionBvh>) {
        for body in &mut self.casings_and_mags {
            body.advance(dt.min(0.15), bvh);
        }
        self.casings_and_mags.retain(|b| b.age < b.life);
    }
}

impl DebrisShard {
    /// Integrate whole 90 Hz steps from each shard's own emission time.
    pub(super) fn advance(&mut self, dt: f32, bvh: Option<&WorldCollisionBvh>) {
        let fixed_dt = 1.0 / DEBRIS_SIM_HZ;
        let steps = |age: f32| (age * DEBRIS_SIM_HZ + 1e-4).floor() as u32;
        let from = steps(self.age);
        self.age += dt;
        if self.age >= self.life {
            return;
        }
        for _ in from..steps(self.age) {
            // Per-shard gravity: world `sv_gravity` (props) or authored `.vpcf_c` `m_Gravity`.
            self.vel.y -= self.gravity * fixed_dt;
            let next_pos = self.pos + self.vel * fixed_dt;
            let radius = self.scale.y.max(0.8);

            if let Some(bvh) = bvh {
                let delta = next_pos - self.pos;
                let dist = delta.length();
                if dist > 1e-4 {
                    let dir = delta / dist;
                    if let Some(hit) = bvh.raycast(self.pos, dir, dist + radius) {
                        let vn = self.vel.dot(hit.normal);
                        if vn < 0.0 {
                            let v_normal = hit.normal * vn;
                            let v_tan = self.vel - v_normal;
                            self.vel = v_tan * 0.62 - v_normal * 0.34;
                            self.ang_vel *= 0.65;
                            self.bounces += 1;
                        }
                        self.pos = hit.point + hit.normal * (radius + 0.15);
                    } else {
                        self.pos = next_pos;
                    }
                }
            } else {
                self.pos = next_pos;
            }

            let ang_speed = self.ang_vel.length();
            if ang_speed > 1e-3 {
                let dq = Quat::from_axis_angle(self.ang_vel / ang_speed, ang_speed * fixed_dt);
                self.rot = (dq * self.rot).normalize();
                self.ang_vel *= 0.994;
            }
        }
    }
}
