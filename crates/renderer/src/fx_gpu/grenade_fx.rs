//! Grenade flight trails/lights, POV Molotov wick flame, and
//! Molotov / Incendiary / Smoke detonation VFX.

use glam::{EulerRot, Quat, Vec3};

use super::{
    CombatFxSystem,
    geometry::{
        hash01, profile_drag, profile_gravity_y, profile_light, profile_rgb, profile_size_pair,
        range_sample,
    },
    types::{
        ActiveParticle, DebrisShard, DynamicPointLight, FlyingGrenadeState, GrenadeDetonateEvent,
        GrenadeKind, SheetId,
    },
};

/// Official CS2 grenade gravity (`0.4 * sv_gravity = 320 u/s^2`, `CBaseCSGrenadeProjectile`).
const GRENADE_GRAVITY_U_S2: f32 = 320.0;

impl CombatFxSystem {
    /// Only Molotov bottles emit a flight trail. CS2's weapon_incend_thrown
    /// has no initial particles, emitters or children. Its ground fire and
    /// detonation use separate graphs.
    pub(super) fn emit_molotov_trails(&mut self, flying: &[FlyingGrenadeState], dt: f32) {
        const TRAIL_STEP: f32 = 1.0 / 48.0;
        let (molo_l_rgb, molo_l_rad, molo_l_int) = profile_light(
            self.profiles
                .get("molotovThrownGlow")
                .or_else(|| self.profiles.get("molotovLight")),
            [1.0, 0.52, 0.14],
            132.0,
            3.4,
        );
        for g in flying.iter().filter(|g| g.kind == GrenadeKind::Molotov) {
            let phase = self.sim_time_sec * 23.0 + (g.id as f32) * 1.37;
            let flicker = 0.84 + 0.16 * (phase.sin() * 0.6 + (phase * 2.13).cos() * 0.4);
            self.point_lights.push(DynamicPointLight {
                inverse_square: false,
                center_world: g.position_world + Vec3::Y * 4.0,
                color: molo_l_rgb,
                radius: molo_l_rad.min(180.0),
                intensity: molo_l_int.min(4.5) * flicker,
            });
        }

        if dt <= 0.0 {
            return;
        }
        self.trail_accum = (self.trail_accum + dt).min(0.12);
        let molo_p = self
            .profiles
            .get("molotovThrown")
            .or_else(|| self.profiles.get("molotovWarm"));
        let smoke_p = self.profiles.get("muzzleSmoke");
        while self.trail_accum >= TRAIL_STEP {
            self.trail_accum -= TRAIL_STEP;
            let step_seed = (self.sim_time_sec * 1000.0) as u32;
            for g in flying.iter().filter(|g| g.kind == GrenadeKind::Molotov) {
                let speed_sq = g.velocity_world.length_squared();
                let s = (g.id as u32).wrapping_mul(37) ^ step_seed;
                let spin_ang = g.age_sec * 6.8 + hash01(g.id as u32) * std::f32::consts::TAU;
                let neck = Vec3::new(
                    spin_ang.cos() * 3.5,
                    spin_ang.sin().abs() * 4.5 + 1.5,
                    spin_ang.sin() * 3.5,
                );
                let life =
                    range_sample(molo_p.and_then(|p| p.life), [0.18, 0.28], s).clamp(0.10, 0.45);
                let (sz0, sz1) = profile_size_pair(molo_p, [3.8, 5.2], 2.1, s ^ 1);
                let rgb = profile_rgb(molo_p, [2.8, 1.05, 0.24], s ^ 2);
                self.particles.push(ActiveParticle {
                    pos: g.position_world + neck,
                    vel: -g.velocity_world * 0.07 + Vec3::Y * (16.0 + hash01(s) * 12.0),
                    gravity: profile_gravity_y(molo_p, -14.0).clamp(-40.0, 40.0),
                    drag: profile_drag(molo_p, 3.0).clamp(0.5, 6.0),
                    life,
                    size_start: sz0.clamp(2.5, 8.0),
                    size_end: sz1.clamp(4.0, 14.0),
                    roll: hash01(s ^ 3) * std::f32::consts::TAU,
                    spin: (hash01(s ^ 5) - 0.5) * 4.5,
                    color: [rgb[0], rgb[1], rgb[2], 0.86],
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
                        life: range_sample(smoke_p.and_then(|p| p.life), [0.30, 0.42], s ^ 0x11)
                            .min(0.45),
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
                        gravity: GRENADE_GRAVITY_U_S2 * 0.55,
                        drag: 1.4,
                        life: 0.18,
                        size_start: 0.55,
                        size_end: 0.18,
                        color: [rgb[0], rgb[1], rgb[2], 0.82],
                        sheet: SheetId::Tracer,
                        additive: true,
                        velocity_streak: 0.022,
                        ..Default::default()
                    });
                }
            }
        }
    }

    /// Emits a flickering POV-overlay wick flame driven by `weapon_molotov_fp_fire.vpcf_c`.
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
        let fp_p = self.profiles.get("molotovFpFire");
        let s = ((self.sim_time_sec * 1000.0) as u32).wrapping_mul(29) ^ 0x5A31;
        let flicker = 0.86 + 0.28 * hash01(s);
        let (sz0, sz1) = profile_size_pair(fp_p, [2.0, 2.6], 1.8, s ^ 1);
        let rgb = profile_rgb(fp_p, [2.7, 1.15, 0.28], s ^ 2);
        let life = range_sample(fp_p.and_then(|p| p.life), [0.075, 0.11], s ^ 3).clamp(0.06, 0.18);
        self.particles.push(ActiveParticle {
            pos,
            vel: Vec3::new(
                (hash01(s ^ 3) - 0.5) * 4.0,
                14.0 + hash01(s ^ 5) * 6.0,
                (hash01(s ^ 7) - 0.5) * 4.0,
            ),
            gravity: profile_gravity_y(fp_p, -18.0).clamp(-36.0, 12.0),
            drag: profile_drag(fp_p, 4.5).clamp(1.0, 8.0),
            life,
            size_start: sz0.clamp(1.5, 4.2) * flicker,
            size_end: sz1.clamp(2.4, 6.8) * flicker,
            roll: hash01(s ^ 9) * std::f32::consts::TAU,
            spin: (hash01(s ^ 0x0B) - 0.5) * 5.0,
            color: [rgb[0] * flicker, rgb[1] * flicker, rgb[2] * flicker, 0.90],
            sheet: SheetId::HeFlame,
            additive: true,
            soft_depth: 0.0,
            seq_seed: s,
            pov_overlay: true,
            ..Default::default()
        });
    }

    pub(super) fn spawn_molotov_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        // Driven by CS2 VPK `.vpcf_c`: `molotov_broken_glass`, `molotov_explosion_child_flash`,
        // `molotov_explosion_child_fireball2` (`fireball`), and `molotov_groundfire_lighting`.
        let glass_p = self.profiles.get("molotovBrokenGlass");
        let flash_p = self.profiles.get("molotovExplodeFlash");
        let fb_p = self.profiles.get("fireball");
        let glass_life =
            range_sample(glass_p.and_then(|p| p.life), [2.2, 3.0], ev.seed).clamp(1.0, 4.0);
        let tau = std::f32::consts::TAU;
        for i in 0..12u32 {
            let s = ev.seed.wrapping_add(300 + i * 31);
            let ang = hash01(s) * tau;
            let spd = 65.0 + hash01(s ^ 3) * 115.0;
            if self.debris_shards.len() >= 192 {
                self.debris_shards.remove(0);
            }
            self.debris_shards.push(DebrisShard {
                pos: ev.position_world + Vec3::new(ang.cos() * 4.0, 5.0, ang.sin() * 4.0),
                vel: Vec3::new(
                    ang.cos() * spd,
                    55.0 + hash01(s ^ 5) * 95.0,
                    ang.sin() * spd,
                ),
                rot: Quat::from_euler(
                    EulerRot::XYZ,
                    hash01(s ^ 7) * tau,
                    hash01(s ^ 9) * tau,
                    hash01(s ^ 0x0B) * tau,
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
                life: glass_life,
                bounces: 0,
                color: [0.42, 0.54, 0.34, 0.82],
                metalness: 0.12,
                roughness: 0.10,
                gravity: super::types::CASING_GRAVITY,
            });
        }
        let (fl0, fl1) = profile_size_pair(flash_p, [26.0, 34.0], 2.2, ev.seed ^ 0x11);
        let fl_rgb = profile_rgb(flash_p, [5.2, 2.2, 0.55], ev.seed ^ 0x12);
        self.particles.push(ActiveParticle {
            pos: ev.position_world + Vec3::Y * 10.0,
            life: range_sample(flash_p.and_then(|p| p.life), [0.14, 0.22], ev.seed ^ 0x13)
                .clamp(0.10, 0.40),
            size_start: fl0.clamp(18.0, 48.0),
            size_end: fl1.clamp(36.0, 96.0),
            color: [fl_rgb[0], fl_rgb[1], fl_rgb[2], 0.95],
            sheet: SheetId::HeFlare,
            additive: true,
            soft_depth: 14.0,
            ..Default::default()
        });
        for i in 0..5u32 {
            let s = ev.seed.wrapping_add(340 + i * 29);
            let ang = hash01(s) * std::f32::consts::TAU;
            let (sz0, sz1) = profile_size_pair(fb_p, [15.0, 20.0], 2.7, s ^ 1);
            let rgb = profile_rgb(fb_p, [3.2, 1.25, 0.28], s ^ 2);
            self.particles.push(ActiveParticle {
                pos: ev.position_world + Vec3::new(ang.cos() * 10.0, 8.0, ang.sin() * 10.0),
                vel: Vec3::new(
                    ang.cos() * 55.0,
                    48.0 + hash01(s ^ 3) * 45.0,
                    ang.sin() * 55.0,
                ),
                gravity: profile_gravity_y(fb_p, 10.0).clamp(-40.0, 120.0),
                drag: profile_drag(fb_p, 2.4).clamp(0.5, 5.0),
                life: range_sample(fb_p.and_then(|p| p.life), [0.34, 0.50], s ^ 5)
                    .clamp(0.20, 0.90),
                size_start: sz0.clamp(12.0, 32.0),
                size_end: sz1.clamp(28.0, 72.0),
                roll: hash01(s ^ 7) * std::f32::consts::TAU,
                spin: (hash01(s ^ 9) - 0.5) * 3.0,
                color: [rgb[0], rgb[1], rgb[2], 0.90],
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
                vel: Vec3::new(
                    ang.cos() * 34.0,
                    40.0 + hash01(s ^ 3) * 24.0,
                    ang.sin() * 34.0,
                ),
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
        let (l_rgb, l_rad, l_int) = profile_light(
            self.profiles.get("molotovLight"),
            [1.0, 0.48, 0.14],
            280.0,
            11.0,
        );
        self.point_lights.push(DynamicPointLight {
            inverse_square: false,
            center_world: ev.position_world + Vec3::Y * 14.0,
            color: l_rgb,
            radius: l_rad.clamp(160.0, 380.0),
            intensity: l_int.clamp(6.0, 16.0),
        });
    }

    pub(super) fn spawn_incendiary_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        // Driven by CS2 VPK `.vpcf_c`: `incendiary_child_flame01a`, `incendiary_groundfire_fillsparks`,
        // and `incendiary_groundfire_lighting`.
        let spark_rgb = profile_rgb(
            self.profiles.get("incendiarySparks"),
            [2.4, 2.8, 3.6],
            ev.seed ^ 0x41,
        );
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
            spark_rgb,
            ev.seed ^ 0x41,
        );
        let inc_p = self.profiles.get("incendiaryFlame");
        for i in 0..4u32 {
            let s = ev.seed.wrapping_add(410 + i * 27);
            let ang = hash01(s) * std::f32::consts::TAU;
            let (sz0, sz1) = profile_size_pair(inc_p, [14.0, 18.0], 2.4, s ^ 1);
            let rgb = profile_rgb(inc_p, [3.0, 2.15, 1.15], s ^ 2);
            self.particles.push(ActiveParticle {
                pos: ev.position_world + Vec3::new(ang.cos() * 8.0, 8.0, ang.sin() * 8.0),
                vel: Vec3::new(
                    ang.cos() * 48.0,
                    42.0 + hash01(s ^ 3) * 40.0,
                    ang.sin() * 48.0,
                ),
                gravity: profile_gravity_y(inc_p, 12.0).clamp(-40.0, 120.0),
                drag: profile_drag(inc_p, 2.5).clamp(0.5, 5.0),
                life: range_sample(inc_p.and_then(|p| p.life), [0.30, 0.42], s ^ 5)
                    .clamp(0.18, 0.85),
                size_start: sz0.clamp(12.0, 28.0),
                size_end: sz1.clamp(24.0, 64.0),
                roll: hash01(s ^ 7) * std::f32::consts::TAU,
                spin: (hash01(s ^ 9) - 0.5) * 3.0,
                color: [rgb[0], rgb[1], rgb[2], 0.88],
                sheet: SheetId::HeFlame,
                additive: true,
                soft_depth: 14.0,
                seq_seed: s,
                ..Default::default()
            });
        }
        let (l_rgb, l_rad, l_int) = profile_light(
            self.profiles.get("incendiaryLight"),
            [0.85, 0.93, 1.0],
            260.0,
            12.0,
        );
        self.point_lights.push(DynamicPointLight {
            inverse_square: false,
            center_world: ev.position_world + Vec3::Y * 14.0,
            color: l_rgb,
            radius: l_rad.clamp(160.0, 380.0),
            intensity: l_int.clamp(6.0, 16.0),
        });
    }

    pub(super) fn spawn_smoke_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        // Driven by CS2 VPK `particles/explosions_fx/explosion_smokegrenade_init.vpcf_c` (`smokeInit`).
        let smoke_p = self.profiles.get("smokeInit");
        for i in 0..4u32 {
            let s = ev.seed.wrapping_add(450 + i * 23);
            let ang = (i as f32 / 4.0) * std::f32::consts::TAU + hash01(s) * 0.7;
            let (sz0, sz1) = profile_size_pair(smoke_p, [14.0, 20.0], 2.8, s ^ 1);
            self.particles.push(ActiveParticle {
                pos: ev.position_world + Vec3::new(ang.cos() * 8.0, 6.0, ang.sin() * 8.0),
                vel: Vec3::new(
                    ang.cos() * 44.0,
                    24.0 + hash01(s ^ 3) * 20.0,
                    ang.sin() * 44.0,
                ),
                gravity: profile_gravity_y(smoke_p, 10.0).clamp(-30.0, 80.0),
                drag: profile_drag(smoke_p, 2.4).clamp(0.5, 5.0),
                life: range_sample(smoke_p.and_then(|p| p.life), [0.58, 0.80], s ^ 5)
                    .clamp(0.35, 1.40),
                size_start: sz0.clamp(10.0, 32.0),
                size_end: sz1.clamp(28.0, 72.0),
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
