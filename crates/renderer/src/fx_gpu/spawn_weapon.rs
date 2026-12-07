use glam::{Quat, Vec3};

use super::{
    CombatFxSystem,
    geometry::{hash01, ortho_basis, range_sample},
    types::{ActiveParticle, DynamicPointLight, FireEvent, ImpactEvent, RigidBodyProp, SheetId},
};
use crate::decals_gpu::SurfaceMaterialKind;

impl CombatFxSystem {
    pub(super) fn spawn_muzzle_fx(&mut self, ev: &FireEvent) {
        let profile_id = if ev.is_sniper {
            "muzzleSniper"
        } else if ev.is_pistol {
            "muzzlePistol"
        } else {
            "muzzleRifle"
        };
        let profile = self.profiles.get(profile_id);
        let life = range_sample(profile.and_then(|p| p.life), [0.045, 0.065], ev.seed);
        let base_r = range_sample(profile.and_then(|p| p.radius), [8.0, 14.0], ev.seed ^ 0x11)
            * if ev.suppressed {
                0.42
            } else if ev.is_sniper {
                1.45
            } else {
                1.0
            };

        let fwd = ev.muzzle_forward.normalize_or_zero();
        let right = ev.muzzle_right.normalize_or_zero();
        let up = ev.muzzle_up.normalize_or_zero();

        // Muzzle flash core + gas burst (dimmed for suppressed M4A1-S / USP-S).
        if !ev.suppressed {
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (base_r * 0.35),
                vel: fwd * 25.0,
                gravity: 0.0,
                drag: 2.0,
                age: 0.0,
                life,
                size_start: base_r * 0.9,
                size_end: base_r * 1.45,
                roll: hash01(ev.seed) * std::f32::consts::TAU,
                spin: 0.0,
                color: [2.8, 1.7, 0.65, 0.95],
                sheet: SheetId::MuzzleFire,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 6.0,
                ground_aligned: false,
            });
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (base_r * 0.65),
                vel: fwd * 40.0,
                gravity: 0.0,
                drag: 3.0,
                age: 0.0,
                life: life * 0.85,
                size_start: base_r * 0.7,
                size_end: base_r * 1.15,
                roll: hash01(ev.seed ^ 0x22) * std::f32::consts::TAU,
                spin: 0.0,
                color: [3.2, 2.2, 1.1, 0.9],
                sheet: SheetId::MuzzleFlame,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 4.0,
                ground_aligned: false,
            });
        }

        // Muzzle smoke wisp.
        let smoke_prof = self.profiles.get("muzzleSmoke");
        let smoke_life = range_sample(smoke_prof.and_then(|p| p.life), [0.35, 0.65], ev.seed ^ 0x33);
        for i in 0..2u32 {
            let s = ev.seed.wrapping_add(i * 31);
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (4.0 + i as f32 * 5.0),
                vel: fwd * (42.0 + hash01(s) * 28.0) + Vec3::Y * 18.0 + right * ((hash01(s ^ 7) - 0.5) * 14.0),
                gravity: -12.0,
                drag: 2.8,
                age: 0.0,
                life: smoke_life,
                size_start: 4.5,
                size_end: 18.0,
                roll: hash01(s ^ 0x0D) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x11) - 0.5) * 2.4,
                color: [0.78, 0.78, 0.80, if ev.suppressed { 0.24 } else { 0.36 }],
                sheet: SheetId::MuzzleSmoke,
                additive: false,
                mode: 0.0,
                lit_factor: 0.85,
                soft_depth: 10.0,
                ground_aligned: false,
            });
        }

        // Muzzle sparks.
        let spark_count = if ev.suppressed { 2 } else { 5 };
        for i in 0..spark_count {
            let s = ev.seed.wrapping_add(101 + i * 19);
            let spread_r = (hash01(s) - 0.5) * 0.45;
            let spread_u = (hash01(s ^ 5) - 0.5) * 0.45;
            let dir = (fwd + right * spread_r + up * spread_u).normalize_or_zero();
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world,
                vel: dir * (160.0 + hash01(s ^ 9) * 140.0),
                gravity: 220.0,
                drag: 1.5,
                age: 0.0,
                life: 0.09 + hash01(s ^ 0x0B) * 0.08,
                size_start: 2.2,
                size_end: 0.8,
                roll: hash01(s ^ 0x0F) * std::f32::consts::TAU,
                spin: 0.0,
                color: [3.6, 2.0, 0.6, 0.95],
                sheet: SheetId::ImpactSpark,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 0.0,
                ground_aligned: false,
            });
        }

        // Dynamic point-light burst for shadows_gpu.
        let (light_radius, light_intensity) = if ev.suppressed {
            (43.0, 0.55)
        } else if ev.is_sniper {
            (148.0, 8.0)
        } else {
            (110.0, 5.2)
        };
        self.point_lights.push(DynamicPointLight {
            center_world: ev.muzzle_pos_world + fwd * 4.0 + up * 2.0,
            color: [1.0, 0.55, 0.22],
            radius: light_radius,
            intensity: light_intensity,
        });

        // Eject a 60Hz spinning brass shell casing from the weapon breech.
        let eject_pos = ev.muzzle_pos_world - fwd * 14.0 + right * 2.2 + up * 1.0;
        let eject_vel = right * (62.0 + hash01(ev.seed ^ 0x44) * 34.0)
            + up * (48.0 + hash01(ev.seed ^ 0x55) * 26.0)
            - fwd * (14.0 + hash01(ev.seed ^ 0x66) * 18.0);
        let scale_mul = if ev.is_bolt_action || ev.is_sniper {
            1.28
        } else if ev.is_pistol {
            0.82
        } else {
            1.0
        };
        if self.casings_and_mags.len() >= 96 {
            self.casings_and_mags.remove(0);
        }
        self.casings_and_mags.push(RigidBodyProp {
            pos: eject_pos,
            vel: eject_vel,
            rot: Quat::from_euler(
                glam::EulerRot::XYZ,
                hash01(ev.seed) * std::f32::consts::TAU,
                hash01(ev.seed ^ 0x03) * std::f32::consts::TAU,
                0.0,
            ),
            ang_vel: Vec3::new(
                (hash01(ev.seed ^ 0x47) - 0.5) * 32.0,
                16.0 + hash01(ev.seed ^ 0x49) * 22.0,
                (hash01(ev.seed ^ 0x4F) - 0.5) * 28.0,
            ),
            radius: 1.2 * scale_mul,
            scale: Vec3::splat(scale_mul),
            age: 0.0,
            life: 1.8,
            bounces: 0,
            settled: false,
            color: [0.88, 0.68, 0.24, 1.0],
            metalness: 0.92,
            roughness: 0.24,
            is_mag: false,
        });
    }

    pub(super) fn spawn_impact_fx(&mut self, ev: &ImpactEvent) {
        let n = ev.normal_world.normalize_or_zero();
        let n = if n.length_squared() > 0.5 { n } else { Vec3::Y };
        let (t, b) = ortho_basis(n);

        match ev.material {
            SurfaceMaterialKind::Concrete => {
                // Dust cloud + stone chips + tiny impact flash.
                for i in 0..3u32 {
                    let s = ev.seed.wrapping_add(i * 23);
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * (2.5 + i as f32 * 1.8),
                        vel: n * (32.0 + hash01(s) * 24.0)
                            + t * ((hash01(s ^ 3) - 0.5) * 28.0)
                            + b * ((hash01(s ^ 5) - 0.5) * 28.0),
                        gravity: 40.0,
                        drag: 2.5,
                        age: 0.0,
                        life: 0.42 + hash01(s ^ 7) * 0.25,
                        size_start: 5.0,
                        size_end: 19.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 3.0,
                        color: [0.76, 0.74, 0.70, 0.62],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 10.0,
                        ground_aligned: false,
                    });
                }
                self.spawn_sparks(ev.end_world, n, t, b, 3, [2.8, 2.0, 1.0], ev.seed ^ 0x55);
            }
            SurfaceMaterialKind::Metal => {
                self.spawn_sparks(ev.end_world, n, t, b, 8, [3.8, 2.5, 1.1], ev.seed);
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + n * 1.5,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.07,
                    size_start: 7.0,
                    size_end: 2.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [4.0, 2.8, 1.4, 0.95],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 1.0,
                    lit_factor: 0.0,
                    soft_depth: 4.0,
                    ground_aligned: false,
                });
            }
            SurfaceMaterialKind::Wood => {
                // Wood splinters + warm tan sawdust.
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 29);
                    let dir = (n + t * ((hash01(s) - 0.5) * 1.2) + b * ((hash01(s ^ 3) - 0.5) * 1.2))
                        .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 1.5,
                        vel: dir * (70.0 + hash01(s ^ 5) * 80.0),
                        gravity: 280.0,
                        drag: 1.2,
                        age: 0.0,
                        life: 0.35 + hash01(s ^ 7) * 0.22,
                        size_start: 2.8,
                        size_end: 1.8,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 14.0,
                        color: [0.62, 0.44, 0.26, 0.92],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 4.0,
                        ground_aligned: false,
                    });
                }
            }
            SurfaceMaterialKind::Glass => {
                // Sparkling glass shards + crisp white glint.
                for i in 0..6u32 {
                    let s = ev.seed.wrapping_add(i * 37);
                    let dir = (n + t * ((hash01(s) - 0.5) * 1.4) + b * ((hash01(s ^ 3) - 0.5) * 1.4))
                        .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 1.5,
                        vel: dir * (80.0 + hash01(s ^ 5) * 110.0),
                        gravity: 340.0,
                        drag: 0.8,
                        age: 0.0,
                        life: 0.38 + hash01(s ^ 7) * 0.2,
                        size_start: 3.4,
                        size_end: 2.2,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 16.0,
                        color: [1.6, 1.8, 2.0, 0.82],
                        sheet: SheetId::ImpactSpark,
                        additive: true,
                        mode: 0.0,
                        lit_factor: 0.0,
                        soft_depth: 4.0,
                        ground_aligned: false,
                    });
                }
            }
            SurfaceMaterialKind::Dirt => {
                for i in 0..4u32 {
                    let s = ev.seed.wrapping_add(i * 41);
                    let dir = (n + t * ((hash01(s) - 0.5) * 0.9) + b * ((hash01(s ^ 3) - 0.5) * 0.9))
                        .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 2.0,
                        vel: dir * (45.0 + hash01(s ^ 5) * 55.0),
                        gravity: 240.0,
                        drag: 1.8,
                        age: 0.0,
                        life: 0.45 + hash01(s ^ 7) * 0.25,
                        size_start: 4.5,
                        size_end: 15.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 4.0,
                        color: [0.46, 0.36, 0.24, 0.78],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 8.0,
                        ground_aligned: false,
                    });
                }
            }
            SurfaceMaterialKind::Water => {
                // Vertical water splash droplets + expanding horizontal ripple ring!
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 43);
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + Vec3::Y * 2.0,
                        vel: Vec3::new(
                            (hash01(s) - 0.5) * 45.0,
                            85.0 + hash01(s ^ 3) * 70.0,
                            (hash01(s ^ 5) - 0.5) * 45.0,
                        ),
                        gravity: 340.0,
                        drag: 0.8,
                        age: 0.0,
                        life: 0.42 + hash01(s ^ 7) * 0.18,
                        size_start: 4.0,
                        size_end: 9.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: 0.0,
                        color: [0.82, 0.92, 1.0, 0.72],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.85,
                        soft_depth: 6.0,
                        ground_aligned: false,
                    });
                }
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + Vec3::Y * 0.6,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.55,
                    size_start: 4.0,
                    size_end: 26.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [0.85, 0.95, 1.0, 0.65],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 3.0,
                    lit_factor: 0.0,
                    soft_depth: 0.0,
                    ground_aligned: true,
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_sparks(
        &mut self,
        origin: Vec3,
        n: Vec3,
        t: Vec3,
        b: Vec3,
        count: u32,
        rgb: [f32; 3],
        seed: u32,
    ) {
        for i in 0..count {
            let s = seed.wrapping_add(i * 17);
            let dir = (n + t * ((hash01(s) - 0.5) * 1.5) + b * ((hash01(s ^ 3) - 0.5) * 1.5))
                .normalize();
            self.particles.push(ActiveParticle {
                pos: origin + n * 1.2,
                vel: dir * (110.0 + hash01(s ^ 5) * 150.0),
                gravity: 300.0,
                drag: 1.4,
                age: 0.0,
                life: 0.14 + hash01(s ^ 7) * 0.14,
                size_start: 2.8,
                size_end: 0.9,
                roll: hash01(s ^ 9) * std::f32::consts::TAU,
                spin: 0.0,
                color: [rgb[0], rgb[1], rgb[2], 0.95],
                sheet: SheetId::ImpactSpark,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 0.0,
                ground_aligned: false,
            });
        }
    }
}
