use glam::Vec3;

use super::{
    CombatFxSystem,
    geometry::{
        hash01, ortho_basis, profile_drag, profile_gravity_y, profile_light, profile_rgb,
        range_sample, vpcf_drag, vpcf_rgb_to_linear,
    },
    he_blast::{blood_vpcf, burst},
    types::{
        ActiveParticle, DynamicPointLight, GrenadeDetonateEvent, GrenadeKind, HurtEvent, KillEvent,
        SheetId,
    },
};

impl CombatFxSystem {
    pub(super) fn spawn_hurt_fx(&mut self, ev: &HurtEvent) {
        let dir = ev.shot_dir_world.normalize_or_zero();
        let dir = if dir.length_squared() > 0.5 {
            dir
        } else {
            Vec3::Y
        };
        let (t, b) = ortho_basis(dir);

        // Blood drops driven by `particles/blood_impact/blood_impact_drops1.vpcf_c` (count, life,
        // radius x `m_flRadiusScale`, alpha, color, gravity, drag). The graph authors no velocity,
        // so the shot-direction cone speeds below stay renderer-chosen.
        let blood = self.profiles.get("bloodDrops");
        let radius_scale = blood
            .and_then(|p| p.radius_scale)
            .unwrap_or(blood_vpcf::RADIUS_SCALE);
        let fallback_rgb = vpcf_rgb_to_linear(blood_vpcf::COLOR);
        for i in 0..burst(blood, blood_vpcf::COUNT) {
            let s = ev.seed.wrapping_add(i * 37);
            let vel = dir * (48.0 + hash01(s) * 62.0)
                + t * ((hash01(s ^ 3) - 0.5) * 34.0)
                + b * ((hash01(s ^ 5) - 0.5) * 34.0);
            let size = range_sample(blood.and_then(|p| p.radius), blood_vpcf::RADIUS, s ^ 0x0D)
                * radius_scale;
            let rgb = profile_rgb(blood, fallback_rgb, s ^ 0x0F);
            let alpha = range_sample(blood.and_then(|p| p.alpha), blood_vpcf::ALPHA, s ^ 0x11);
            self.particles.push(ActiveParticle {
                pos: ev.victim_pos_world,
                vel,
                gravity: profile_gravity_y(blood, -blood_vpcf::GRAVITY_Z),
                drag: profile_drag(blood, vpcf_drag(blood_vpcf::DRAG)),
                age: 0.0,
                life: range_sample(blood.and_then(|p| p.life), blood_vpcf::LIFE, s ^ 7),
                size_start: size,
                size_end: size,
                roll: hash01(s ^ 9) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x0B) - 0.5) * 4.0,
                color: [rgb[0], rgb[1], rgb[2], alpha],
                sheet: SheetId::BloodSpray,
                additive: false,
                mode: 0.0,
                lit_factor: 0.85,
                soft_depth: 8.0,
                seq_seed: s,
                ..Default::default()
            });
        }

        // Headshot mist burst + metallic helmet dink sparks!
        if ev.headshot {
            self.particles.push(ActiveParticle {
                pos: ev.victim_pos_world,
                vel: dir * 24.0 + Vec3::Y * 14.0,
                gravity: 60.0,
                drag: 3.0,
                life: 0.15,
                size_start: 8.0,
                size_end: 22.0,
                roll: hash01(ev.seed ^ 0xAA) * std::f32::consts::TAU,
                spin: 1.5,
                color: [0.72, 0.04, 0.03, 0.86],
                sheet: SheetId::Headshot,
                lit_factor: 0.75,
                soft_depth: 8.0,
                seq_seed: ev.seed ^ 0xAA,
                ..Default::default()
            });
        }
        if ev.helmet_dink {
            self.spawn_sparks(
                ev.victim_pos_world,
                -dir,
                t,
                b,
                7,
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
                // Drive HE flare, brief core, lens streak, ground burst, and fireball from parsed
                // `.vpcf_c` ParticleProfiles + VPK sheets (`heFlare`, `heBriefFlare`, `heLens`, `heCore`, `heGround`).
                let flare_p = self.profiles.get("heFlare");
                let flare_life = range_sample(flare_p.and_then(|p| p.life), [0.20, 0.30], ev.seed);
                let flare_r = range_sample(
                    flare_p.and_then(|p| p.radius),
                    [75.0, 120.0],
                    ev.seed ^ 0x11,
                );
                let flare_gain = flare_p.and_then(|p| p.overbright).unwrap_or(4.0);
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 16.0,
                    life: flare_life,
                    size_start: flare_r,
                    size_end: flare_r * 2.2,
                    color: [flare_gain, flare_gain * 0.56, flare_gain * 0.22, 1.0],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    soft_depth: 18.0,
                    ..Default::default()
                });
                let brief_p = self.profiles.get("heBriefFlare");
                let brief_life =
                    range_sample(brief_p.and_then(|p| p.life), [0.06, 0.10], ev.seed ^ 0x13);
                let brief_r =
                    range_sample(brief_p.and_then(|p| p.radius), [55.0, 85.0], ev.seed ^ 0x17);
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 16.0,
                    life: brief_life,
                    size_start: brief_r,
                    size_end: brief_r * 1.5,
                    color: [6.0, 3.8, 1.6, 1.0],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    soft_depth: 12.0,
                    ..Default::default()
                });
                let lens_p = self.profiles.get("heLens");
                let lens_life =
                    range_sample(lens_p.and_then(|p| p.life), [0.18, 0.26], ev.seed ^ 0x19);
                let lens_r = range_sample(
                    lens_p.and_then(|p| p.radius),
                    [110.0, 180.0],
                    ev.seed ^ 0x1D,
                );
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 18.0,
                    life: lens_life,
                    size_start: lens_r,
                    size_end: lens_r * 2.1,
                    color: [4.2, 2.2, 0.85, 0.9],
                    sheet: SheetId::HeLens,
                    additive: true,
                    soft_depth: 12.0,
                    ..Default::default()
                });
                let core_p = self.profiles.get("heCore");
                let core_life =
                    range_sample(core_p.and_then(|p| p.life), [0.45, 0.70], ev.seed ^ 0x21);
                let core_r =
                    range_sample(core_p.and_then(|p| p.radius), [34.0, 52.0], ev.seed ^ 0x25);
                // Fireball flame plumes.
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 53);
                    let ang = hash01(s) * std::f32::consts::TAU;
                    self.particles.push(ActiveParticle {
                        pos: ev.position_world
                            + Vec3::new(ang.cos() * 14.0, 12.0 + i as f32 * 5.0, ang.sin() * 14.0),
                        vel: Vec3::new(
                            ang.cos() * 55.0,
                            85.0 + hash01(s ^ 3) * 65.0,
                            ang.sin() * 55.0,
                        ),
                        gravity: 25.0,
                        drag: 2.2,
                        life: core_life * (0.85 + hash01(s ^ 5) * 0.3),
                        size_start: core_r,
                        size_end: core_r * 2.3,
                        roll: hash01(s ^ 7) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 9) - 0.5) * 2.5,
                        color: [3.2, 1.35, 0.35, 0.92],
                        sheet: SheetId::HeFlame,
                        additive: true,
                        soft_depth: 22.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
                // Dark HE blast smoke plumes & ground dust burst (`heGround`).
                let ground_p = self.profiles.get("heGround");
                let ground_life =
                    range_sample(ground_p.and_then(|p| p.life), [1.4, 2.2], ev.seed ^ 0x29);
                for i in 0..7u32 {
                    let s = ev.seed.wrapping_add(200 + i * 31);
                    let ang = hash01(s) * std::f32::consts::TAU;
                    self.particles.push(ActiveParticle {
                        pos: ev.position_world
                            + Vec3::new(ang.cos() * 18.0, 18.0, ang.sin() * 18.0),
                        vel: Vec3::new(
                            ang.cos() * 80.0,
                            65.0 + hash01(s ^ 3) * 55.0,
                            ang.sin() * 80.0,
                        ),
                        gravity: -15.0,
                        drag: 1.9,
                        life: ground_life * (0.85 + hash01(s ^ 5) * 0.3),
                        size_start: 38.0,
                        size_end: 118.0,
                        roll: hash01(s ^ 7) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 9) - 0.5) * 1.4,
                        color: [0.24, 0.22, 0.21, 0.78],
                        sheet: SheetId::HeSmoke,
                        lit_factor: 0.9,
                        soft_depth: 28.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
                self.spawn_he_debris_and_shockwave(ev.position_world, ev.seed);
                let (he_l_rgb, he_l_rad, he_l_int) =
                    profile_light(self.profiles.get("heLight"), [1.0, 0.48, 0.15], 380.0, 14.0);
                self.point_lights.push(DynamicPointLight {
                    inverse_square: false,
                    center_world: ev.position_world + Vec3::Y * 20.0,
                    color: he_l_rgb,
                    radius: he_l_rad.clamp(240.0, 520.0),
                    intensity: he_l_int.clamp(8.0, 22.0),
                });
            }
            GrenadeKind::Flashbang => {
                let flash_p = self.profiles.get("flash");
                let flash_life = range_sample(flash_p.and_then(|p| p.life), [0.18, 0.26], ev.seed);
                let flash_r =
                    range_sample(flash_p.and_then(|p| p.radius), [48.0, 96.0], ev.seed ^ 0x15);
                self.particles.push(ActiveParticle {
                    pos: ev.position_world,
                    life: flash_life,
                    size_start: flash_r,
                    size_end: flash_r * 3.0,
                    color: [7.5, 8.0, 9.5, 1.0],
                    sheet: SheetId::FlashSprite,
                    additive: true,
                    soft_depth: 16.0,
                    ..Default::default()
                });
                self.particles.push(ActiveParticle {
                    pos: ev.position_world,
                    life: flash_life * 0.85,
                    size_start: flash_r * 1.4,
                    size_end: flash_r * 3.6,
                    color: [4.5, 5.2, 6.5, 0.85],
                    sheet: SheetId::HeLens,
                    additive: true,
                    soft_depth: 12.0,
                    ..Default::default()
                });
                self.point_lights.push(DynamicPointLight {
                    inverse_square: false,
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
                    drag: 2.0,
                    life: 0.08,
                    size_start: 12.0,
                    size_end: 22.0,
                    roll: hash01(ev.seed) * std::f32::consts::TAU,
                    color: [3.2, 1.9, 0.7, 0.95],
                    sheet: SheetId::MuzzleFire,
                    additive: true,
                    soft_depth: 6.0,
                    seq_seed: ev.seed,
                    ..Default::default()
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
            GrenadeKind::Molotov => self.spawn_molotov_detonate_fx(ev),
            GrenadeKind::Incendiary => self.spawn_incendiary_detonate_fx(ev),
            GrenadeKind::Smoke => self.spawn_smoke_detonate_fx(ev),
        }
    }

    pub(super) fn spawn_c4_explosion_fx(&mut self, pos: Vec3, seed: u32) {
        // Matches `08e0becc:worldDynamics.ts::C4_CONFIG.detonation` (`flashBaseSize: 94`,
        // `flashGrowth: 130`, `groundBaseSize: 56`, `groundGrowth: 515`, `detonationSeconds: 0.65`).
        self.particles.push(ActiveParticle {
            pos: pos + Vec3::Y * 24.0,
            life: 0.65,
            size_start: 94.0,
            size_end: 224.0,
            color: [9.0, 4.2, 1.4, 1.0],
            sheet: SheetId::HeFlare,
            additive: true,
            soft_depth: 24.0,
            ..Default::default()
        });
        self.particles.push(ActiveParticle {
            pos: pos + Vec3::Y * 2.0,
            life: 0.65,
            size_start: 56.0,
            size_end: 571.0,
            color: [4.0, 1.8, 0.65, 0.9],
            sheet: SheetId::HeLens,
            additive: true,
            ground_aligned: true,
            ..Default::default()
        });
        for i in 0..8u32 {
            let s = seed.wrapping_add(i * 67);
            let ang = hash01(s) * std::f32::consts::TAU;
            self.particles.push(ActiveParticle {
                pos: pos + Vec3::new(ang.cos() * 28.0, 20.0, ang.sin() * 28.0),
                vel: Vec3::new(
                    ang.cos() * 140.0,
                    150.0 + hash01(s ^ 3) * 120.0,
                    ang.sin() * 140.0,
                ),
                gravity: 20.0,
                drag: 1.5,
                life: 1.4,
                size_start: 64.0,
                size_end: 195.0,
                roll: hash01(s ^ 5) * std::f32::consts::TAU,
                spin: (hash01(s ^ 7) - 0.5) * 1.8,
                color: [3.8, 1.5, 0.38, 0.92],
                sheet: SheetId::HeFlame,
                additive: true,
                soft_depth: 32.0,
                seq_seed: s,
                ..Default::default()
            });
        }
        let (c4_l_rgb, c4_l_rad, c4_l_int) =
            profile_light(self.profiles.get("c4Light"), [1.0, 0.44, 0.16], 560.0, 24.0);
        self.point_lights.push(DynamicPointLight {
            inverse_square: false,
            center_world: pos + Vec3::Y * 24.0,
            color: c4_l_rgb,
            radius: c4_l_rad.clamp(380.0, 720.0),
            intensity: c4_l_int.clamp(14.0, 32.0),
        });
    }
}
