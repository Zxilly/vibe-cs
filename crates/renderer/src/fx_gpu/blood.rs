//! World-space blood from CS2's damage-dependent impact graphs. The visible spray and
//! fine mist and stretching trails are distinct from the victim's HUD.

use glam::Vec3;
use vibe_cs_source_assets::ParticleProfile;

use super::{
    CombatFxSystem,
    geometry::{
        biased_range, hash01, particle_bias, particle_curve, profile_drag, profile_gravity_y,
        profile_rgb, range_sample, vpcf_drag, vpcf_rgb_to_linear,
    },
    types::{ActiveParticle, HurtEvent, SheetId},
};

pub(super) const BLOOD_MIST_MODE: f32 = 11.;
const BLOOD_MIST_GAUSSIAN_MODE: f32 = 15.;
const BLOOD_FORWARD_MODE: f32 = 16.;
const SPRAY: f32 = 2.;
const SPRAY_CORE: f32 = 3.;
const TRAIL_LOW: f32 = 12.;
const TRAIL_MED: f32 = 13.;
const TRAIL_HIGH: f32 = 14.;

impl HurtEvent {
    // C_INIT_RandomColor on the mist and trails samples the hit point.
    // TintMin is authored as an sRGB byte. Keep HDR values above one for
    // the sunlit spray instead of lighting the card from the observer.
    pub(crate) fn set_probe_tint(&mut self, light: Vec3) {
        let min = Vec3::from_array(vpcf_rgb_to_linear([68.; 3]));
        self.probe_tint = Vec3::ONE.lerp(light.max(min), 0.5);
    }
}

// Both med and high map CP0-to-CP1 distance into CP4.x, the spray's
// m_flSourceAlphaValueToMapToZero. Untraced hits use the graph's literal.
fn spray_alpha_zero(distance: Option<f32>) -> f32 {
    distance.map_or(0.35, |d| {
        0.2 + 0.65 * ((d - 128.) / (1024. - 128.)).clamp(0., 1.)
    })
}

impl CombatFxSystem {
    pub(super) fn sample_blood_spray(&mut self, hit: &HurtEvent, dir: Vec3, side: Vec3, up: Vec3) {
        // Both VPCFs use CP2's local basis, with opposing longitudinal speeds.
        // The mist uses the same wispy_steam_burst_b atlas as the alternate flash.
        // The client defaults are damage_impact_medium=20 and
        // damage_impact_heavy=40. The low graph has no vis_spray child.
        let heavy = hit.damage > 40.;
        let (mist_id, spray_id, mist_default, spray_default) = if heavy {
            ("bloodMistHigh", Some("bloodSprayHigh"), 3, 1)
        } else if hit.damage >= 20. {
            ("bloodMist", Some("bloodSpray"), 4, 3)
        } else {
            ("bloodMistLow", None, 3, 0)
        };
        let mist = self.profiles.get(mist_id);
        let spray = spray_id.and_then(|id| self.profiles.get(id));
        let spray_count = spray
            .and_then(|p| p.high_detail_burst)
            .unwrap_or(spray_default);
        let mist_count = mist
            .and_then(|p| p.high_detail_burst)
            .unwrap_or(mist_default);
        let forward = self.profiles.get("bloodForward");
        let forward_count = forward.and_then(|p| p.high_detail_burst).unwrap_or(0);
        for (profile, sheet, count, is_forward) in [
            (mist, SheetId::MuzzleAlternate, mist_count, false),
            (spray, SheetId::BloodTop, spray_count, false),
            (forward, SheetId::BloodTop, forward_count, true),
        ] {
            for i in 0..count {
                let stream = if is_forward { 0x5f } else { sheet as u32 };
                let seed = (hit.seed ^ stream).wrapping_add(i * 37);
                let Some(mut particle) =
                    cloud_particle(profile, sheet, hit.age_sec, seed, is_forward)
                else {
                    continue;
                };
                let radial = sphere_axis(seed);
                let basis = glam::Mat3::from_cols(dir, side, up);
                let [x, y, z] = particle.vel.to_array();
                particle.pos = hit.victim_pos_world + basis * radial * spawn_radius(seed);
                particle.vel = dir * x + side * y + up * z;
                if sheet == SheetId::MuzzleAlternate {
                    if let Some(p) = profile {
                        particle.vel += basis * radial * sphere_speed(p, seed);
                    }
                    // InitialVelocityNoise adds lift in world space.
                    particle.vel.y += if hit.damage < 20. {
                        50.
                    } else {
                        range_sample(None, [30., 50.], seed ^ 0x6b)
                    };
                }
                // Each graph draws two sprite renderers on the same particles.
                // Keep the sequence, roll, age, velocity and depth test identical.
                let mut second = particle.clone();
                if sheet == SheetId::MuzzleAlternate {
                    // The second mist renderer uses the same atlas, with a later
                    // near-camera fade and a noise modulation centered at one.
                    second.mode = BLOOD_MIST_GAUSSIAN_MODE;
                    second.fade_size = Some([0.3, 0.5]);
                } else {
                    particle.source_alpha_zero = spray_alpha_zero(hit.shot_distance);
                    if is_forward {
                        particle.mode = BLOOD_FORWARD_MODE;
                    }
                    second.sheet = SheetId::BloodCore;
                    second.mode = SPRAY_CORE;
                    // static_smoke has a single clamped frame per sequence.
                    // Its end weight is one, so the next sample stays put.
                    second.motion_scale = None;
                    // Heavy uses the dark-to-bright ramp and full-radius core
                    // on both renderers. Only medium halves the core radius.
                    if heavy && !is_forward {
                        particle.mode = SPRAY_CORE;
                    } else {
                        second.size_start *= 0.5;
                        second.size_end *= 0.5;
                    }
                    second.fade_size = Some([0.354, 0.75]);
                }
                self.sampled_particles.push(particle);
                self.sampled_particles.push(second.clone());

                // Every visible blood mist/spray graph has a third renderer
                // isolated to the effects-bloom pass. Keep it on the same
                // particle clock while retaining the authored overbright.
                if let Some(p) = profile
                    && p.bloom_overbright.is_some()
                {
                    let mut bloom = if sheet == SheetId::MuzzleAlternate {
                        second.clone()
                    } else {
                        self.sampled_particles[self.sampled_particles.len() - 2].clone()
                    };
                    bloom.bloom_ratio =
                        p.bloom_overbright.unwrap_or(1.) * p.bloom_alpha_scale.unwrap_or(1.);
                    bloom.bloom_lighten = p.bloom_lighten.unwrap_or(false);
                    bloom.bloom_only = true;
                    if sheet == SheetId::MuzzleAlternate {
                        bloom.mode = BLOOD_MIST_MODE;
                    }
                    if sheet != SheetId::MuzzleAlternate {
                        // The bloom renderer in the spray VPCF uses the
                        // wispy card with the same motion field as blood mist.
                        bloom.sheet = SheetId::MuzzleAlternate;
                        bloom.mode = BLOOD_MIST_MODE;
                        bloom.motion_scale = mist.and_then(|m| m.motion_scale);
                        bloom.color = [
                            vpcf_rgb_to_linear([96., 0., 0.])[0],
                            vpcf_rgb_to_linear([96., 0., 0.])[1],
                            vpcf_rgb_to_linear([96., 0., 0.])[2],
                            bloom.color[3],
                        ];
                    }
                    self.sampled_particles.push(bloom);
                }
            }
        }
    }

    pub(super) fn sample_blood_trails(&mut self, hit: &HurtEvent, dir: Vec3, side: Vec3, up: Vec3) {
        let graphs: &[(&str, SheetId, f32)] = if hit.damage > 40. {
            &[
                ("bloodTrailHigh", SheetId::BloodTrailHigh, TRAIL_HIGH),
                ("bloodAwayHigh", SheetId::BloodTrailHigh, SPRAY),
            ]
        } else if hit.damage >= 20. {
            &[
                ("bloodTrailMed", SheetId::BloodTrailMed, TRAIL_MED),
                ("bloodAwayMed", SheetId::BloodSpray, TRAIL_HIGH),
            ]
        } else {
            &[("bloodTrailLow", SheetId::BloodTrailLow, TRAIL_LOW)]
        };
        for &(id, sheet, mode) in graphs {
            let Some(p) = self.profiles.get(id) else {
                continue;
            };
            let (Some(life), Some(radius), Some([lo, hi])) = (p.life, p.radius, p.velocity) else {
                continue;
            };
            // A literal count in the single high visible and medium away emitters
            // does not depend on detail level.
            for i in 0..p.high_detail_burst.unwrap_or(1) {
                let seed = (hit.seed ^ sheet as u32 ^ (mode as u32 * 257)).wrapping_add(i * 37);
                let age = hit.age_sec;
                let life = biased_range(life, p.life_bias, seed);
                let offset = range_sample(p.age_noise, [0.; 2], seed ^ 0x11);
                let t = age / life + offset;
                if t >= 1. {
                    continue;
                }
                let [start, end, bias] = p.growth.unwrap_or([1., 1., 0.5]);
                let size = biased_range(radius, p.radius_bias, seed ^ 0x12)
                    * (start + (end - start) * particle_bias(t, bias));
                let local_velocity = std::array::from_fn(|j| {
                    range_sample(None, [lo[j], hi[j]], seed ^ (0x20 + j as u32))
                });
                let basis = glam::Mat3::from_cols(dir, side, up);
                let axis = basis * sphere_axis(seed);
                let mut vel =
                    basis * Vec3::from_array(local_velocity) + axis * sphere_speed(p, seed);
                let seq_seed = match id {
                    "bloodTrailLow" => 1 + seed % 3,
                    "bloodTrailMed" => seed % 4,
                    "bloodTrailHigh" => 1,
                    "bloodAwayMed" => 2,
                    _ => 0,
                };
                if id.starts_with("bloodTrail") {
                    vel.y += range_sample(None, [25., 50.], seed ^ 0x6B);
                    // InitialVelocityNoise is in Source world axes.
                    if id == "bloodTrailHigh" {
                        vel.z -= 50.;
                    }
                }
                let frame = p
                    .frame_curve
                    .as_deref()
                    .map_or(t, |curve| particle_curve(curve, t))
                    * range_sample(p.frame_random, [1.; 2], seed ^ 0x13);
                let fade = range_sample(p.fade_out, [0.125, 0.25], seed ^ 0x14);
                self.sampled_particles.push(ActiveParticle {
                    sheet,
                    seq_seed,
                    mode,
                    motion_scale: p.motion_scale,
                    pos: hit.victim_pos_world + axis * spawn_radius(seed),
                    vel,
                    ribbon_tail: Some(hit.victim_pos_world + Vec3::Y * trail_drop(age)),
                    gravity: profile_gravity_y(Some(p), 450.),
                    drag: profile_drag(Some(p), vpcf_drag(0.05)),
                    life: life * (1. - offset),
                    size_start: size,
                    size_end: size,
                    manual_frame: Some([frame, 0.]),
                    source_alpha_zero: spray_alpha_zero(hit.shot_distance),
                    fade_out_sec: Some(life * fade),
                    fade_size: p.fade_size,
                    lit_factor: 0.5,
                    ..Default::default()
                });
            }
        }
    }
}

// The half sphere follows the control point, including when the shot
// points along negative world X. Position and radial speed use the same axis.
fn sphere_axis(seed: u32) -> Vec3 {
    let x = hash01(seed ^ 0x73);
    let angle = hash01(seed ^ 0x74) * std::f32::consts::TAU;
    let r = (1. - x * x).sqrt();
    Vec3::new(x, r * angle.sin(), r * angle.cos())
}

fn spawn_radius(seed: u32) -> f32 {
    2. * hash01(seed ^ 0x76).cbrt()
}

fn sphere_speed(p: &ParticleProfile, seed: u32) -> f32 {
    range_sample(p.speed, [0.; 2], seed ^ 0x75)
}

// All five blood RenderTrails use field 17, initialized from the impact.
// Each update adds the collection-age ramp in field 30 to that initial
// point. Integrate the cubic speed curve independently of the output FPS.
fn trail_drop(age: f32) -> f32 {
    const FALL: [[f32; 4]; 3] = [
        [0., 0., -31.906_946, -31.906_946],
        [0.355_508, -11.343_178, -110., -110.],
        [1., -110., -153.076_9, -153.076_9],
    ];
    let mut drop = 0.;
    for knots in FALL.windows(2) {
        let a = knots[0][0];
        let b = age.min(knots[1][0]);
        if b <= a {
            break;
        }
        drop += (b - a) / 6.
            * (particle_curve(knots, a)
                + 4. * particle_curve(knots, f32::midpoint(a, b))
                + particle_curve(knots, b));
    }
    drop
}

fn cloud_particle(
    profile: Option<&ParticleProfile>,
    sheet: SheetId,
    age: f32,
    seed: u32,
    forward: bool,
) -> Option<ActiveParticle> {
    let mist = sheet == SheetId::MuzzleAlternate;
    let layer = |a, b| if mist { a } else { b };
    let life = biased_range(
        profile
            .and_then(|p| p.life)
            .unwrap_or_else(|| layer([0.5, 1.0], [0.5, 0.7])),
        profile.and_then(|p| p.life_bias),
        seed,
    );
    // AgeNoise starts the sprite partway into its expansion and animation.
    // World motion still begins at the actual hit position.
    let offset = range_sample(
        profile.and_then(|p| p.age_noise),
        layer([0.1, 0.125], [0.25, 0.5]),
        seed ^ 0x11,
    );
    let t = age / life + offset;
    if t >= 1.0 {
        return None;
    }
    let radius = biased_range(
        profile
            .and_then(|p| p.radius)
            .unwrap_or_else(|| layer([9., 12.], [11., 16.])),
        profile.and_then(|p| p.radius_bias),
        seed ^ 0x12,
    );
    let [start, end, bias] = profile.and_then(|p| p.growth).unwrap_or(if mist {
        [0.25, 3.0, 0.75]
    } else {
        [0.1, 2.0, 0.52]
    });
    // low_forw_spray has a delayed C_OP_InterpolateRadius start.
    let growth_t = if forward {
        ((t - 0.3) / 0.7).max(0.)
    } else {
        t
    };
    let size = radius * (start + (end - start) * particle_bias(growth_t, bias));
    let [lo, hi] = profile.and_then(|p| p.velocity).unwrap_or(if mist {
        [[-75., 20., -50.], [-250., 50., 50.]]
    } else {
        [[50., -12., -15.], [120., 15., 15.]]
    });
    let velocity =
        std::array::from_fn(|i| range_sample(None, [lo[i], hi[i]], seed ^ (0x20 + i as u32)));
    let progress = profile
        .and_then(|p| p.frame_curve.as_deref())
        .map_or(t, |curve| particle_curve(curve, t));
    let frame = progress
        * range_sample(
            profile.and_then(|p| p.frame_random),
            layer([0.8, 1.], [1., 1.]),
            seed ^ 0x13,
        );
    let alpha = range_sample(
        profile.and_then(|p| p.alpha),
        layer([0.3, 0.65], [0.784_314, 0.862_745]),
        seed ^ 0x14,
    );
    let fade = range_sample(
        profile.and_then(|p| p.fade_out),
        layer([0.6, 1.], [0.5, 0.6]),
        seed ^ 0x15,
    );
    let [r, g, b] = if mist {
        profile_rgb(profile, vpcf_rgb_to_linear([96., 0., 0.]), seed ^ 0x16)
    } else {
        // The spray renderer replaces texture RGB via a one-dimensional lookup.
        [1.; 3]
    };
    Some(ActiveParticle {
        sheet,
        seq_seed: seed,
        vel: Vec3::from_array(velocity),
        gravity: profile_gravity_y(profile, if mist { 50. } else { 250. }),
        drag: profile_drag(profile, vpcf_drag(if mist { 0.135 } else { 0.05 })),
        life: life * (1. - offset),
        size_start: size,
        size_end: size,
        roll: hash01(seed ^ 0x17) * std::f32::consts::TAU,
        spin: 4.0_f32.to_radians(),
        color: [r, g, b, alpha],
        mode: if mist { BLOOD_MIST_MODE } else { SPRAY },
        motion_scale: profile.and_then(|p| p.motion_scale),
        fade_out_sec: Some(life * fade),
        fade_size: profile.and_then(|p| p.fade_size),
        manual_frame: Some([frame, 0.]),
        lit_factor: 0.5,
        soft_depth: if mist { 4.0 } else { 0.0 },
        ..Default::default()
    })
}

#[cfg(test)]
#[test]
fn blood_spray_source_alpha_clamps_to_the_impact_graph_distance_range() {
    assert_eq!(spray_alpha_zero(None), 0.35);
    assert_eq!(spray_alpha_zero(Some(80.)), 0.2);
    assert!((spray_alpha_zero(Some(576.)) - 0.525).abs() < 1e-6);
    assert!((spray_alpha_zero(Some(1400.)) - 0.85).abs() < 1e-6);
}

#[cfg(test)]
#[test]
fn mist_expands_against_the_shot_while_spray_falls_forward() {
    for sheet in [SheetId::MuzzleAlternate, SheetId::BloodTop] {
        let sample = |age| {
            let mut p = cloud_particle(None, sheet, age, 0x6AFA, false).unwrap();
            p.integrate_motion(age);
            p
        };
        let later = sample(0.15);
        let start = sample(0.);
        let repeated = sample(0.15);
        assert_eq!(start.pos, Vec3::ZERO);
        assert_eq!(later.pos, repeated.pos);
        assert_eq!(later.manual_frame, repeated.manual_frame);
        assert!(later.size_start > start.size_start);
        assert!(later.manual_frame.unwrap()[0] > start.manual_frame.unwrap()[0]);
        assert_eq!(later.pos.x < 0., sheet == SheetId::MuzzleAlternate);
        if sheet == SheetId::MuzzleAlternate {
            assert!(later.color[0] > later.color[1] * 10.);
        } else {
            assert_eq!(later.mode, 2.);
        }
        assert!(cloud_particle(None, sheet, 1.0, 0x6AFA, false).is_none());
    }
}
