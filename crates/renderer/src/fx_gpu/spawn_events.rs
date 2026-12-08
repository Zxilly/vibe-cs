use glam::Vec3;

use super::{
    CombatFxSystem,
    geometry::{hash01, ortho_basis, range_sample},
    types::{
        ActiveParticle, DynamicPointLight, GrenadeDetonateEvent, GrenadeKind, HurtEvent,
        KillEvent, SheetId,
    },
};

impl CombatFxSystem {
    pub(super) fn spawn_hurt_fx(&mut self, ev: &HurtEvent) {
        let dir = ev.shot_dir_world.normalize_or_zero();
        let dir = if dir.length_squared() > 0.5 { dir } else { Vec3::Y };
        let (t, b) = ortho_basis(dir);

        // Blood spray plumes.
        let count = if ev.headshot { 4 } else { 3 };
        for i in 0..count {
            let s = ev.seed.wrapping_add(i * 37);
            let vel = dir * (48.0 + hash01(s) * 62.0)
                + t * ((hash01(s ^ 3) - 0.5) * 34.0)
                + b * ((hash01(s ^ 5) - 0.5) * 34.0);
            self.particles.push(ActiveParticle {
                pos: ev.victim_pos_world,
                vel,
                gravity: 220.0,
                drag: 2.2,
                age: 0.0,
                life: 0.28 + hash01(s ^ 7) * 0.18,
                size_start: 5.0 + (ev.damage / 50.0).clamp(0.0, 3.0),
                size_end: 14.0 + (ev.damage / 20.0).clamp(0.0, 6.0),
                roll: hash01(s ^ 9) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x0B) - 0.5) * 4.0,
                color: [0.58, 0.03, 0.025, 0.88],
                sheet: SheetId::BloodSpray,
                additive: false,
                mode: 0.0,
                lit_factor: 0.85,
                soft_depth: 8.0,
                ground_aligned: false,
            });
        }

        // Headshot mist burst + metallic helmet dink sparks!
        if ev.headshot {
            self.particles.push(ActiveParticle {
                pos: ev.victim_pos_world,
                vel: dir * 24.0 + Vec3::Y * 14.0,
                gravity: 60.0,
                drag: 3.0,
                age: 0.0,
                life: 0.36,
                size_start: 8.0,
                size_end: 24.0,
                roll: hash01(ev.seed ^ 0xAA) * std::f32::consts::TAU,
                spin: 1.5,
                color: [0.72, 0.04, 0.03, 0.86],
                sheet: SheetId::Headshot,
                additive: false,
                mode: 0.0,
                lit_factor: 0.75,
                soft_depth: 8.0,
                ground_aligned: false,
            });
        }
        if ev.helmet_dink {
            self.spawn_sparks(
                ev.victim_pos_world,
                -dir,
                t,
                b,
                9,
                [4.2, 3.2, 1.5],
                ev.seed ^ 0xD14C,
            );
        }
    }

    pub(super) fn spawn_kill_fx(&mut self, ev: &KillEvent) {
        self.spawn_hurt_fx(&HurtEvent {
            victim_pos_world: ev.victim_pos_world,
            shot_dir_world: ev.shot_dir_world,
            damage: 100.0,
            headshot: ev.headshot,
            helmet_dink: false,
            seed: ev.seed,
        });
    }

    pub(super) fn spawn_grenade_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        match ev.kind {
            GrenadeKind::HeGrenade => {
                // Bright core flare + anamorphic lens streak + fireball flame + dark smoke shockwave.
                let flare_life = range_sample(
                    self.profiles.get("heFlare").and_then(|p| p.life),
                    [0.20, 0.30],
                    ev.seed,
                );
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 16.0,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: flare_life,
                    size_start: 75.0,
                    size_end: 185.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [5.5, 3.1, 1.2, 1.0],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 18.0,
                    ground_aligned: false,
                });
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 18.0,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.24,
                    size_start: 110.0,
                    size_end: 260.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [4.2, 2.2, 0.85, 0.9],
                    sheet: SheetId::HeLens,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 12.0,
                    ground_aligned: false,
                });
                // Fireball flame plumes.
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 53);
                    let ang = hash01(s) * std::f32::consts::TAU;
                    self.particles.push(ActiveParticle {
                        pos: ev.position_world
                            + Vec3::new(ang.cos() * 14.0, 12.0 + i as f32 * 5.0, ang.sin() * 14.0),
                        vel: Vec3::new(ang.cos() * 55.0, 85.0 + hash01(s ^ 3) * 65.0, ang.sin() * 55.0),
                        gravity: 25.0,
                        drag: 2.2,
                        age: 0.0,
                        life: 0.55 + hash01(s ^ 5) * 0.25,
                        size_start: 34.0,
                        size_end: 82.0,
                        roll: hash01(s ^ 7) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 9) - 0.5) * 2.5,
                        color: [3.2, 1.35, 0.35, 0.92],
                        sheet: SheetId::HeFlame,
                        additive: true,
                        mode: 0.0,
                        lit_factor: 0.0,
                        soft_depth: 22.0,
                        ground_aligned: false,
                    });
                }
                // Dark HE blast smoke plumes.
                for i in 0..7u32 {
                    let s = ev.seed.wrapping_add(200 + i * 31);
                    let ang = hash01(s) * std::f32::consts::TAU;
                    self.particles.push(ActiveParticle {
                        pos: ev.position_world + Vec3::new(ang.cos() * 18.0, 18.0, ang.sin() * 18.0),
                        vel: Vec3::new(ang.cos() * 80.0, 65.0 + hash01(s ^ 3) * 55.0, ang.sin() * 80.0),
                        gravity: -15.0,
                        drag: 1.9,
                        age: 0.0,
                        life: 1.65 + hash01(s ^ 5) * 0.75,
                        size_start: 38.0,
                        size_end: 118.0,
                        roll: hash01(s ^ 7) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 9) - 0.5) * 1.4,
                        color: [0.24, 0.22, 0.21, 0.78],
                        sheet: SheetId::HeSmoke,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 28.0,
                        ground_aligned: false,
                    });
                }
                self.spawn_he_debris_and_shockwave(ev.position_world, ev.seed);
                // Shockwave ring on the ground.
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 4.0,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.35,
                    size_start: 16.0,
                    size_end: 175.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [2.2, 1.3, 0.65, 0.75],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 3.0,
                    lit_factor: 0.0,
                    soft_depth: 0.0,
                    ground_aligned: true,
                });
                self.point_lights.push(DynamicPointLight {
                    center_world: ev.position_world + Vec3::Y * 20.0,
                    color: [1.0, 0.48, 0.15],
                    radius: 380.0,
                    intensity: 14.0,
                });
            }
            GrenadeKind::Flashbang => {
                self.particles.push(ActiveParticle {
                    pos: ev.position_world,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.22,
                    size_start: 48.0,
                    size_end: 190.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [7.5, 8.0, 9.5, 1.0],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 16.0,
                    ground_aligned: false,
                });
                self.particles.push(ActiveParticle {
                    pos: ev.position_world,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.28,
                    size_start: 18.0,
                    size_end: 140.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [4.5, 5.2, 6.5, 0.85],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 3.0,
                    lit_factor: 0.0,
                    soft_depth: 0.0,
                    ground_aligned: false,
                });
                self.point_lights.push(DynamicPointLight {
                    center_world: ev.position_world,
                    color: [0.88, 0.94, 1.0],
                    radius: 440.0,
                    intensity: 18.0,
                });
            }
            GrenadeKind::Decoy => {
                // Decoy muzzle pop flash + sparks.
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 4.0,
                    vel: Vec3::Y * 12.0,
                    gravity: 0.0,
                    drag: 2.0,
                    age: 0.0,
                    life: 0.08,
                    size_start: 12.0,
                    size_end: 22.0,
                    roll: hash01(ev.seed) * std::f32::consts::TAU,
                    spin: 0.0,
                    color: [3.2, 1.9, 0.7, 0.95],
                    sheet: SheetId::MuzzleFire,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 6.0,
                    ground_aligned: false,
                });
                self.spawn_sparks(
                    ev.position_world + Vec3::Y * 4.0,
                    Vec3::Y,
                    Vec3::X,
                    Vec3::Z,
                    5,
                    [3.2, 2.0, 0.7],
                    ev.seed,
                );
            }
            GrenadeKind::Smoke | GrenadeKind::Molotov | GrenadeKind::Incendiary => {}
        }
    }

    pub(super) fn spawn_c4_explosion_fx(&mut self, pos: Vec3, seed: u32) {
        self.particles.push(ActiveParticle {
            pos: pos + Vec3::Y * 24.0,
            vel: Vec3::ZERO,
            gravity: 0.0,
            drag: 0.0,
            age: 0.0,
            life: 0.65,
            size_start: 110.0,
            size_end: 360.0,
            roll: 0.0,
            spin: 0.0,
            color: [9.0, 4.2, 1.4, 1.0],
            sheet: SheetId::HeFlare,
            additive: true,
            mode: 0.0,
            lit_factor: 0.0,
            soft_depth: 24.0,
            ground_aligned: false,
        });
        self.particles.push(ActiveParticle {
            pos: pos + Vec3::Y * 2.0,
            vel: Vec3::ZERO,
            gravity: 0.0,
            drag: 0.0,
            age: 0.0,
            life: 0.65,
            size_start: 56.0,
            size_end: 515.0,
            roll: 0.0,
            spin: 0.0,
            color: [4.0, 1.8, 0.65, 0.9],
            sheet: SheetId::Procedural,
            additive: true,
            mode: 3.0,
            lit_factor: 0.0,
            soft_depth: 0.0,
            ground_aligned: true,
        });
        for i in 0..8u32 {
            let s = seed.wrapping_add(i * 67);
            let ang = hash01(s) * std::f32::consts::TAU;
            self.particles.push(ActiveParticle {
                pos: pos + Vec3::new(ang.cos() * 28.0, 20.0, ang.sin() * 28.0),
                vel: Vec3::new(ang.cos() * 140.0, 150.0 + hash01(s ^ 3) * 120.0, ang.sin() * 140.0),
                gravity: 20.0,
                drag: 1.5,
                age: 0.0,
                life: 1.4,
                size_start: 64.0,
                size_end: 195.0,
                roll: hash01(s ^ 5) * std::f32::consts::TAU,
                spin: (hash01(s ^ 7) - 0.5) * 1.8,
                color: [3.8, 1.5, 0.38, 0.92],
                sheet: SheetId::HeFlame,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 32.0,
                ground_aligned: false,
            });
        }
        self.point_lights.push(DynamicPointLight {
            center_world: pos + Vec3::Y * 24.0,
            color: [1.0, 0.44, 0.16],
            radius: 560.0,
            intensity: 24.0,
        });
    }
}
