use glam::Vec3;

use super::{
    CombatFxSystem,
    geometry::{
        hash01, ortho_basis, particle_curve, profile_drag, profile_gravity_y, profile_rgb,
        profile_size_pair, range_sample, vpcf_drag, vpcf_rgb_to_linear,
    },
    types::{ActiveParticle, DynamicPointLight, FireEvent, ImpactEvent, SheetId},
};
use crate::decals_gpu::SurfaceMaterialKind;

impl CombatFxSystem {
    pub(super) fn spawn_muzzle_fx(&mut self, ev: &FireEvent, light_delay_sec: f32) {
        // The AK graph lists one primary and two alternate flash children.
        // Use the stable fire seed because demo packets omit the cosmetic RNG.
        let ak = ev.weapon.eq_ignore_ascii_case("AK-47")
            || crate::scene::weapon_name_to_item_def(&ev.weapon) == Some(7);
        let profile_id = if ev.is_sniper {
            "muzzleSniper"
        } else if ev.is_pistol {
            "muzzlePistol"
        } else if ak && !ev.seed.is_multiple_of(3) && self.profiles.get("muzzleAlternate").is_some()
        {
            "muzzleAlternate"
        } else {
            "muzzleRifle"
        };
        let profile = self.profiles.get(profile_id);
        let life = range_sample(profile.and_then(|p| p.life), [0.05; 2], ev.seed);
        let fwd = ev.muzzle_forward.normalize_or_zero();
        let origin = ev.pov.map_or(ev.muzzle_pos_world, |p| p.position);
        let sprite_axis = ev.pov.map_or(fwd, |p| p.axis);
        let right = ev.muzzle_right.normalize_or_zero();
        let up = ev.muzzle_up.normalize_or_zero();

        // The light and the sprite share a socket, but only the sprite
        // needs projection into the world camera's field of view.
        let light_age = ev.age_sec - light_delay_sec;
        if !ev.suppressed
            && let Some(light) = self.profiles.get("muzzleLight")
            && let (Some(rgb), Some(radius), Some(scale), Some(intensity), Some(lifetime)) = (
                light.light_color,
                light.radius,
                light.light_radius_scale,
                light.light_intensity,
                light.life,
            )
            && light_age >= -1e-6
            && light_age + 1e-6 < range_sample(Some(lifetime), lifetime, ev.seed)
        {
            let offset = light.local_offset.map_or(Vec3::ZERO, |[a, b]| {
                Vec3::from_array(a).lerp(Vec3::from_array(b), hash01(ev.seed))
            });
            let center = ev.muzzle_pos_world + fwd * offset.x - right * offset.y + up * offset.z;
            self.point_lights.push(DynamicPointLight {
                inverse_square: true,
                center_world: center,
                color: vpcf_rgb_to_linear(rgb),
                radius: range_sample(Some(radius), radius, ev.seed) * scale,
                intensity,
            });
        }
        if !ev.suppressed && ev.age_sec <= life {
            // The primary flash distributes its capped burst along local X.
            // Keep the sequence stable across seeks and paused redraws.
            let count = profile
                .and_then(|p| p.max_particles)
                .unwrap_or(3)
                .clamp(1, 16);
            let [near, far] = profile
                .and_then(|p| p.offset)
                .map_or([1.5, 7.5], |[a, b]| [a[0], b[0]]);
            let length = range_sample(
                profile.and_then(|p| p.collection_scale),
                [0.5, 1.0],
                ev.seed ^ 0x21,
            );
            let curve = profile.and_then(|p| p.radius_curve.as_deref());
            // uweapon_muzflsh_ak47_fps sets the local scale in CP5.x.
            let scale = if ak && ev.pov.is_some() && curve.is_some() {
                0.35
            } else {
                1.0
            };
            let fade = profile
                .filter(|p| p.fade_out_absolute)
                .and_then(|p| p.fade_out);
            let velocity = profile.and_then(|p| p.velocity).map(|[a, b]| [a[0], b[0]]);
            let drag = profile_drag(profile, 0.);
            let travel_time = if drag > 0. {
                -(-drag * ev.age_sec).exp_m1() / drag
            } else {
                ev.age_sec
            };
            for i in 0..count {
                let seed = ev.seed.wrapping_add(i * 97);
                let fraction = length * i as f32 / count as f32;
                let speed = range_sample(velocity, [0.; 2], seed ^ 0x81);
                let distance = (near + (far - near) * fraction + speed * travel_time) * scale;
                let radius = range_sample(profile.and_then(|p| p.radius), [1.0, 1.5], seed)
                    * profile.and_then(|p| p.radius_scale).unwrap_or(1.0)
                    * curve.map_or(1., |knots| particle_curve(knots, fraction))
                    * scale
                    * ev.pov.map_or(1., |p| p.radius_scale);
                let color = profile_rgb(profile, [2.4, 1.8, 0.72], seed ^ 0x53);
                let alpha = range_sample(profile.and_then(|p| p.alpha), [0.24, 0.59], seed ^ 0x13);
                self.muzzle_flashes.push(ActiveParticle {
                    age: ev.age_sec,
                    pos: origin + sprite_axis * distance,
                    life,
                    size_start: radius,
                    size_end: radius,
                    roll: hash01(seed ^ 0x22) * std::f32::consts::TAU,
                    color: [color[0], color[1], color[2], alpha],
                    sheet: if profile_id == "muzzleAlternate" {
                        SheetId::MuzzleAlternate
                    } else if ak && curve.is_some() {
                        SheetId::MuzzleFire
                    } else if i == 0 {
                        SheetId::MuzzleFlame
                    } else if i % 2 == 1 {
                        SheetId::MuzzleFire
                    } else {
                        SheetId::MuzzleAlternate
                    },
                    additive: true,
                    soft_depth: if ev.pov.is_some() { 0.0 } else { 5.0 },
                    bloom_ratio: profile.map_or(1.0, |p| {
                        p.bloom_overbright.unwrap_or(0.0) / p.overbright.unwrap_or(1.0).max(0.5)
                    }),
                    seq_seed: seed,
                    fade_out_sec: fade.map(|range| range_sample(Some(range), range, seed)),
                    manual_frame: profile.and_then(|p| {
                        let [start, end] = p.frame_remap?;
                        let x = range_sample(p.frame_random, [fraction; 2], seed ^ 0x38);
                        Some(
                            (start + x * (end - start) + ev.age_sec * p.frame_ramp.unwrap_or(0.))
                                .clamp(0., 1.),
                        )
                    }),
                    barrel_axis: (i == 0 && curve.is_none()).then_some(fwd),
                    pov_overlay: ev.pov.is_some(),
                    ..Default::default()
                });
            }
        }

        if !ev.newly_emitted {
            return;
        }
        let first = self.particles.len();
        // Muzzle smoke wisp.
        let smoke_prof = self.profiles.get("muzzleSmoke");
        let smoke_life = range_sample(
            smoke_prof.and_then(|p| p.life),
            [0.35, 0.65],
            ev.seed ^ 0x33,
        );
        for i in 0..2u32 {
            let s = ev.seed.wrapping_add(i * 31);
            let smoke_alpha = range_sample(smoke_prof.and_then(|p| p.alpha), [0.15, 0.30], s);
            let rgb = profile_rgb(smoke_prof, [0.40, 0.40, 0.40], s);
            let (size_start, size_end) = profile_size_pair(smoke_prof, [4.0, 7.0], 2.0, s);
            let speed = smoke_prof
                .and_then(|p| p.velocity)
                .map_or([50., 350.], |[a, b]| [a[0], b[0]]);
            self.particles.push(ActiveParticle {
                pos: origin + sprite_axis * (4.0 + i as f32 * 5.0),
                vel: fwd * range_sample(None, speed, s),
                gravity: profile_gravity_y(smoke_prof, -40.0),
                drag: profile_drag(smoke_prof, 10.5),
                life: smoke_life,
                size_start,
                size_end,
                roll: hash01(s ^ 0x0D) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x11) - 0.5) * 2.4,
                color: [rgb[0], rgb[1], rgb[2], smoke_alpha],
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
                pos: origin + dir * 2.0,
                vel: dir * (180.0 + hash01(s ^ 9) * 160.0),
                gravity: 220.0,
                drag: 1.5,
                life: 0.08 + hash01(s ^ 0x0B) * 0.06,
                size_start: 0.52,
                size_end: 0.22,
                color: [2.5, 1.14, 0.34, 0.70],
                sheet: SheetId::Tracer,
                additive: true,
                velocity_streak: 0.018,
                ..Default::default()
            });
        }

        for particle in &mut self.particles[first..] {
            particle.advance(ev.age_sec);
        }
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
                let count = base
                    .and_then(|p| p.max_particles)
                    .unwrap_or(concrete_base_vpcf::MAX_PARTICLES);
                let [vmin, vmax] = base
                    .and_then(|p| p.velocity)
                    .unwrap_or(concrete_base_vpcf::VELOCITY);
                let [smin, smax] = smoke
                    .and_then(|p| p.velocity)
                    .unwrap_or(concrete_base_vpcf::SMOKE_VELOCITY);
                let dust_r = range_sample(smoke.and_then(|p| p.radius), [5.0, 9.0], ev.seed ^ 0x2B);
                let fallback_rgb = vpcf_rgb_to_linear(concrete_base_vpcf::COLOR[0])
                    .map(|c| c * concrete_base_vpcf::OVERBRIGHT);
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
                        life: range_sample(
                            base.and_then(|p| p.life),
                            concrete_base_vpcf::LIFE,
                            s ^ 0x19,
                        ),
                        size_start: dust_r,
                        size_end: dust_r * 2.6,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 3.0,
                        color: [
                            rgb[0],
                            rgb[1],
                            rgb[2],
                            range_sample(
                                base.and_then(|p| p.alpha),
                                concrete_base_vpcf::ALPHA,
                                s ^ 0x21,
                            ),
                        ],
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
                    let dir =
                        (n + t * ((hash01(s) - 0.5) * 1.2) + b * ((hash01(s ^ 3) - 0.5) * 1.2))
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
                    let dir =
                        (n + t * ((hash01(s) - 0.5) * 1.4) + b * ((hash01(s ^ 3) - 0.5) * 1.4))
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
                    let dir =
                        (n + t * ((hash01(s) - 0.5) * 0.9) + b * ((hash01(s ^ 3) - 0.5) * 0.9))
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
            let dir =
                (n + t * ((hash01(s) - 0.5) * 1.5) + b * ((hash01(s ^ 3) - 0.5) * 1.5)).normalize();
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
