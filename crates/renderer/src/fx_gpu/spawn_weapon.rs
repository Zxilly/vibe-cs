use glam::Vec3;

use super::{
    CombatFxSystem,
    geometry::{
        hash01, ortho_basis, profile_drag, profile_gravity_y, profile_rgb, range_sample, vpcf_drag,
        vpcf_rgb_to_linear,
    },
    types::{ActiveParticle, DynamicPointLight, FireEvent, ImpactEvent, SheetId},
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
        let life = range_sample(profile.and_then(|p| p.life), [0.060, 0.075], ev.seed)
            .max(if ev.is_pov_shooter { 0.060 } else { 0.045 });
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

        // Muzzle flash barrel tongue + hot core glow + secondary gas (dimmed for suppressed M4A1-S / USP-S).
        // POV muzzle flashes render in Pass 4c (after smoke & viewmodel) with FOV-locked muzzle position.
        let pov_rad_scale = if ev.is_pov_shooter { 1.15 } else { 1.0 };
        let pov_gain = if ev.is_pov_shooter { 1.35 } else { 1.0 };
        let pov_soft = if ev.is_pov_shooter { 0.0 } else { 5.0 };
        if !ev.suppressed {
            let tongue_r = base_r * 0.90 * pov_rad_scale;
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (tongue_r * 0.42),
                vel: fwd * 20.0,
                drag: 2.5,
                life,
                size_start: tongue_r * 0.95,
                size_end: tongue_r * 1.40,
                color: [2.4 * pov_gain, 1.80 * pov_gain, 0.72 * pov_gain, 0.95],
                sheet: SheetId::MuzzleFire,
                additive: true,
                soft_depth: pov_soft,
                seq_seed: ev.seed,
                barrel_axis: Some(fwd),
                pov_overlay: ev.is_pov_shooter,
                ..Default::default()
            });
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (tongue_r * 0.18),
                vel: fwd * 12.0,
                drag: 3.0,
                life: (life * 0.90).max(0.058),
                size_start: tongue_r * 0.88,
                size_end: tongue_r * 1.20,
                roll: hash01(ev.seed ^ 0x22) * std::f32::consts::TAU,
                color: [2.8 * pov_gain, 2.05 * pov_gain, 0.80 * pov_gain, 0.92],
                sheet: if ev.seed & 1 == 0 {
                    SheetId::MuzzleFlame
                } else {
                    SheetId::MuzzleAlternate
                },
                additive: true,
                soft_depth: pov_soft,
                seq_seed: ev.seed ^ 0x22,
                pov_overlay: ev.is_pov_shooter,
                ..Default::default()
            });
            // Hot golden muzzle flare core (`he_flare` texture, triggers authentic CS2 muzzle bloom).
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * 1.5,
                life: 0.060,
                size_start: tongue_r * 1.10,
                size_end: tongue_r * 0.65,
                color: [2.6 * pov_gain, 1.95 * pov_gain, 0.72 * pov_gain, 0.88],
                sheet: SheetId::HeFlare,
                additive: true,
                soft_depth: pov_soft,
                pov_overlay: ev.is_pov_shooter,
                ..Default::default()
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
                life: smoke_life,
                size_start: 4.0 * pov_rad_scale,
                size_end: 16.0 * pov_rad_scale,
                roll: hash01(s ^ 0x0D) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x11) - 0.5) * 2.4,
                color: [0.78, 0.78, 0.80, if ev.suppressed { 0.20 } else { 0.30 }],
                sheet: SheetId::MuzzleSmoke,
                additive: false,
                lit_factor: 0.85,
                soft_depth: 10.0,
                seq_seed: s,
                ..Default::default()
            });
        }

        // Velocity-stretched muzzle sparks (`COMBAT_SHAPE_KIND.spark` ribbon using CS2 `spark.vtex_c`).
        let spark_count = if ev.suppressed { 1 } else { 4 };
        for i in 0..spark_count {
            let s = ev.seed.wrapping_add(101 + i * 19);
            let spread_r = (hash01(s) - 0.5) * 0.45;
            let spread_u = (hash01(s ^ 5) - 0.5) * 0.45;
            let dir = (fwd + right * spread_r + up * spread_u).normalize_or_zero();
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + dir * 2.0,
                vel: dir * (180.0 + hash01(s ^ 9) * 160.0),
                gravity: 220.0,
                drag: 1.5,
                life: 0.08 + hash01(s ^ 0x0B) * 0.06,
                size_start: 0.52 * pov_rad_scale,
                size_end: 0.22 * pov_rad_scale,
                color: [2.5 * pov_gain, 1.14 * pov_gain, 0.34 * pov_gain, 0.70],
                sheet: SheetId::Tracer,
                additive: true,
                velocity_streak: 0.018,
                ..Default::default()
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
        if ev.world_light {
            self.point_lights.push(DynamicPointLight {
                center_world: ev.muzzle_pos_world + fwd * 4.0 + up * 2.0,
                color: [1.0, 0.55, 0.22],
                radius: light_radius,
                intensity: light_intensity,
            });
        }

        // Eject a round-persistent brass casing from the weapon eject attachment.
        self.spawn_brass_casing(ev);
    }

    pub(super) fn spawn_impact_fx(&mut self, ev: &ImpactEvent) {
        let n = ev.normal_world.normalize_or_zero();
        let n = if n.length_squared() > 0.5 { n } else { Vec3::Y };
        let (t, b) = ortho_basis(n);

        match ev.material {
            SurfaceMaterialKind::Concrete => {
                // Concrete dust driven by `impact_concrete_child_base.vpcf_c` (`impactConcreteBase`):
                // count/life/alpha/colour/drag/normal velocity, with lateral spread + gravity from the
                // sibling `impact_concrete_child_smoke.vpcf_c` (`impactConcrete`).
                let base = self.profiles.get("impactConcreteBase");
                let smoke = self.profiles.get("impactConcrete");
                let count = base.and_then(|p| p.max_particles).unwrap_or(concrete_base_vpcf::MAX_PARTICLES);
                let [vmin, vmax] = base.and_then(|p| p.velocity).unwrap_or(concrete_base_vpcf::VELOCITY);
                let [smin, smax] = smoke.and_then(|p| p.velocity).unwrap_or(concrete_base_vpcf::SMOKE_VELOCITY);
                let dust_r = range_sample(smoke.and_then(|p| p.radius), [5.0, 9.0], ev.seed ^ 0x2B);
                let fallback_rgb = vpcf_rgb_to_linear(concrete_base_vpcf::COLOR[0]).map(|c| c * concrete_base_vpcf::OVERBRIGHT);
                for i in 0..count {
                    let s = ev.seed.wrapping_add(i * 23);
                    let lerp = |a: f32, b: f32, h: f32| a + (b - a) * h;
                    // Source Z (`C_INIT_VelocityRandom`) runs along the impact normal; X/Y span the surface.
                    let along = lerp(vmin[2], vmax[2], hash01(s));
                    let rgb = profile_rgb(base, fallback_rgb, s ^ 0x0F);
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * (2.5 + i as f32 * 1.8),
                        vel: n * along
                            + t * lerp(smin[0], smax[0], hash01(s ^ 3))
                            + b * lerp(smin[1], smax[1], hash01(s ^ 5)),
                        gravity: profile_gravity_y(smoke, -concrete_base_vpcf::SMOKE_GRAVITY_Z),
                        drag: profile_drag(base, vpcf_drag(concrete_base_vpcf::DRAG)),
                        age: 0.0,
                        life: range_sample(base.and_then(|p| p.life), concrete_base_vpcf::LIFE, s ^ 0x19),
                        size_start: dust_r,
                        size_end: dust_r * 2.6,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 3.0,
                        color: [rgb[0], rgb[1], rgb[2], range_sample(base.and_then(|p| p.alpha), concrete_base_vpcf::ALPHA, s ^ 0x21)],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 10.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
                self.spawn_sparks(ev.end_world, n, t, b, 8, [2.5, 1.60, 0.52], ev.seed ^ 0x55);
            }
            SurfaceMaterialKind::Metal => {
                self.spawn_sparks(ev.end_world, n, t, b, 8, [3.2, 2.1, 0.9], ev.seed);
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + n * 1.5,
                    life: 0.07,
                    size_start: 6.0,
                    size_end: 1.8,
                    color: [3.5, 2.4, 1.1, 0.9],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    soft_depth: 4.0,
                    ..Default::default()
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
                        life: 0.35 + hash01(s ^ 7) * 0.22,
                        size_start: 2.8,
                        size_end: 1.8,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 14.0,
                        color: [0.62, 0.44, 0.26, 0.92],
                        sheet: SheetId::ImpactDust,
                        lit_factor: 0.9,
                        soft_depth: 4.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
            }
            SurfaceMaterialKind::Glass => {
                // Sparkling glass shards + crisp white glint. Motion/lifetime follow
                // `particles/impact_fx/impact_glass_child_bits.vpcf_c` (`C_OP_BasicMovement`
                // `m_Gravity` z=-400 / `m_fDrag` 0.05, `C_INIT_InitFloat` life 0.5 s).
                let glass = self.profiles.get("impactGlassBits");
                let glass_gravity = profile_gravity_y(glass, 400.0);
                let glass_drag = profile_drag(glass, vpcf_drag(0.05));
                for i in 0..6u32 {
                    let s = ev.seed.wrapping_add(i * 37);
                    let dir = (n + t * ((hash01(s) - 0.5) * 1.4) + b * ((hash01(s ^ 3) - 0.5) * 1.4))
                        .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 1.5,
                        vel: dir * (80.0 + hash01(s ^ 5) * 110.0),
                        gravity: glass_gravity,
                        drag: glass_drag,
                        life: range_sample(glass.and_then(|p| p.life), [0.5, 0.5], s ^ 7),
                        size_start: 3.4,
                        size_end: 2.2,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 16.0,
                        color: [1.6, 1.8, 2.0, 0.82],
                        sheet: SheetId::ImpactSpark,
                        additive: true,
                        soft_depth: 4.0,
                        seq_seed: s,
                        ..Default::default()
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
                        life: 0.45 + hash01(s ^ 7) * 0.25,
                        size_start: 4.5,
                        size_end: 15.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 4.0,
                        color: [0.46, 0.36, 0.24, 0.78],
                        sheet: SheetId::ImpactDust,
                        lit_factor: 0.9,
                        soft_depth: 8.0,
                        seq_seed: s,
                        ..Default::default()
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
                        life: 0.42 + hash01(s ^ 7) * 0.18,
                        size_start: 4.0,
                        size_end: 9.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        color: [0.82, 0.92, 1.0, 0.72],
                        sheet: SheetId::ImpactDust,
                        lit_factor: 0.85,
                        soft_depth: 6.0,
                        seq_seed: s,
                        ..Default::default()
                    });
                }
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + Vec3::Y * 0.6,
                    life: 0.45,
                    size_start: 4.0,
                    size_end: 24.0,
                    color: [0.85, 0.95, 1.0, 0.45],
                    sheet: SheetId::ImpactDust,
                    additive: false,
                    lit_factor: 0.85,
                    ground_aligned: true,
                    seq_seed: ev.seed ^ 0x77,
                    ..Default::default()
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
                vel: dir * (120.0 + hash01(s ^ 5) * 165.0),
                gravity: 300.0,
                drag: 1.4,
                life: 0.11 + hash01(s ^ 7) * 0.10,
                size_start: 0.54,
                size_end: 0.22,
                color: [rgb[0], rgb[1], rgb[2], 0.92],
                sheet: SheetId::Tracer,
                additive: true,
                velocity_streak: 0.020,
                ..Default::default()
            });
        }
    }
}

/// VPK-measured `particles/impact_fx/impact_concrete_child_base.vpcf_c` defaults (plus the sibling
/// `impact_concrete_child_smoke.vpcf_c` spread/gravity) used when no `NativeUtilitySprites` are loaded.
pub(super) mod concrete_base_vpcf {
    /// `m_nMaxParticles`.
    pub(crate) const MAX_PARTICLES: u32 = 2;
    /// `C_INIT_InitFloat` lifetime.
    pub(crate) const LIFE: [f32; 2] = [0.5, 1.0];
    /// `C_INIT_InitFloat` alpha (48/255 .. 64/255).
    pub(crate) const ALPHA: [f32; 2] = [0.188_235, 0.250_98];
    /// `C_INIT_RandomColor` min/max (sRGB 0..255).
    pub(crate) const COLOR: [[f32; 3]; 2] = [[169.0, 177.0, 182.0], [236.0, 240.0, 245.0]];
    /// `m_flOverbrightFactor`.
    pub(crate) const OVERBRIGHT: f32 = 1.5;
    /// `C_OP_BasicMovement::m_fDrag`.
    pub(crate) const DRAG: f32 = 0.2;
    /// `C_INIT_VelocityRandom` min/max (Source Z = along the impact normal).
    pub(crate) const VELOCITY: [[f32; 3]; 2] = [[0.0, 0.0, 100.0], [0.0, 0.0, 140.0]];
    /// `impact_concrete_child_smoke` `C_INIT_VelocityRandom` (X/Y lateral spread).
    pub(crate) const SMOKE_VELOCITY: [[f32; 3]; 2] = [[-65.0, -65.0, 50.0], [65.0, 65.0, 125.0]];
    /// `impact_concrete_child_smoke` `C_OP_BasicMovement::m_Gravity.z`.
    pub(crate) const SMOKE_GRAVITY_Z: f32 = -60.0;
}
