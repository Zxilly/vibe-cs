//! Absolute-age samples of the helmet impact, including its metal trails and flares.
use glam::Vec3;
use vibe_cs_source_assets::ParticleProfiles;

use super::{
    geometry::{hash01, profile_gravity_y, profile_rgb, range_sample},
    he_blast::burst,
    types::{ActiveParticle, HurtEvent, MuzzleTrail, SheetId, TrailTime},
};
use crate::camera::source_to_world;

// BasicMovement damps velocity *before* each 1/30 s displacement. Integrate
// the geometric sum continuously so a seek and sequential playback agree.
fn spark_motion(loss: f32) -> (f32, f32) {
    if loss == 0. {
        return (0., 1.);
    }
    let exponent = -(-loss).ln_1p();
    (30. * exponent, (1. - loss) * exponent / loss)
}

fn spark_trail(velocity: Vec3, rgb: [f32; 3], max_length: f32, fade_in: f32) -> MuzzleTrail {
    MuzzleTrail {
        bloom_layers: None,
        radius_taper: 1.,
        tail_color: rgb,
        time: TrailTime::Ramp(0.),
        time_limits: [0., max_length / velocity.length()],
        length_fade_in: fade_in,
        max_size: None,
    }
}

pub(super) fn sample(
    out: &mut Vec<ActiveParticle>,
    profiles: &ParticleProfiles,
    hit: &HurtEvent,
    frame_sec: f32,
) {
    // The first image of the impact already contains moving trails. Sample
    // halfway through that exposure even after a pause or an arbitrary seek.
    let age = hit.age_sec + 0.5 * frame_sec.min(1. / 30.);
    let tangent = Vec3::Y
        .cross(hit.shot_dir_world)
        .try_normalize()
        .unwrap_or(Vec3::X);
    let forward = tangent.cross(Vec3::Y);
    for (name, trailing) in [("helmetSparks", false), ("helmetTrails", true)] {
        let graph = profiles.get(name);
        let [lo, hi] = graph.and_then(|p| p.velocity).unwrap_or(if trailing {
            [[-100., -100., 150.], [100., 100., 350.]]
        } else {
            [[-900., -900., 550.], [900., 900., 950.]]
        });
        let life = if trailing { [0.05, 0.425] } else { [0.05, 0.3] };
        let radius = if trailing { [0.25, 0.5] } else { [0.35, 0.9] };
        let count = burst(graph, if trailing { 4 } else { 15 });
        let (drag, speed_scale) =
            spark_motion(
                graph
                    .and_then(|p| p.drag)
                    .unwrap_or(if trailing { 0.1 } else { 0.5 }),
            );
        for i in 0..count {
            let seed = (hit.seed ^ if trailing { 0x711 } else { 0x47 }).wrapping_add(i * 37);
            let life = range_sample(graph.and_then(|p| p.life), life, seed);
            if age >= life {
                continue;
            }
            let mut vel = source_to_world(std::array::from_fn(|j| {
                range_sample(None, [lo[j], hi[j]], seed ^ (j as u32 + 1))
            }));
            // The sphere initializer folds radial speed into the upper
            // hemisphere. Only the parent adds a further Z noise component.
            let up = hash01(seed ^ 4);
            let side = (1. - up * up).sqrt();
            let (sin, cos) = (hash01(seed ^ 5) * std::f32::consts::TAU).sin_cos();
            let radial = Vec3::new(side * cos, up, side * sin);
            vel += radial * hash01(seed ^ 6) * if trailing { 100. } else { 300. };
            if !trailing {
                // The demo omits the velocity-noise phase. Bias the sample
                // toward the lower part of the authored 0..500 u/s range.
                vel.y += hash01(seed ^ 7).powi(2) * 500.;
            }
            // Reflected sparks can fan out unobstructed toward the
            // shooter. Forward sparks are confined by the helmet.
            let spread = if !trailing && vel.z < 0. { 1. } else { 0.5 };
            vel = (Vec3::Y * vel.y + tangent * (vel.x * spread) + forward * (vel.z * 0.5))
                * speed_scale;
            if !trailing {
                // Carry a small reflected component back toward the shooter.
                vel -= forward * (90. * speed_scale);
            }
            let size = range_sample(graph.and_then(|p| p.radius), radius, seed ^ 8)
                * graph.and_then(|p| p.radius_scale).unwrap_or(0.5)
                * 1.35;
            let rgb = profile_rgb(graph, [0.35, 2.5, 2.8], seed ^ 9);
            let alpha = range_sample(graph.and_then(|p| p.alpha), [0.502, 1.], seed ^ 0x0A);
            let mut particle = ActiveParticle {
                pos: hit.victim_pos_world + radial * hash01(seed ^ 0x0B),
                vel,
                gravity: profile_gravity_y(graph, if trailing { 700. } else { 300. }),
                drag,
                life,
                size_start: size,
                size_end: size,
                color: [rgb[0], rgb[1], rgb[2], alpha],
                sheet: SheetId::ImpactSpark,
                additive: true,
                fade_out_sec: Some(0.),
                seq_seed: seed & 1,
                velocity_streak: range_sample(
                    graph.and_then(|p| p.trail_time),
                    [0.1; 2],
                    seed ^ 0x0C,
                ),
                ..Default::default()
            };
            particle.integrate_motion(age);
            particle.muzzle_trail = Some(spark_trail(
                particle.vel,
                rgb,
                graph.and_then(|p| p.max_trail_length).unwrap_or(25.),
                0.1,
            ));
            out.push(particle);
        }
    }

    // The short child has no BasicMovement. Its two RenderTrails use
    // negative local Z velocity to stretch upward from a fixed contact.
    if let Some(graph) = profiles.get("helmetContact")
        && let Some([lo, hi]) = graph.velocity
    {
        let [start, end, bias] = graph.growth.unwrap_or([4., 0.5, 0.95]);
        for i in 0..burst(Some(graph), 2) {
            let seed = (hit.seed ^ 0x639).wrapping_add(i * 37);
            let life = range_sample(graph.life, [0.09, 0.1], seed);
            if age >= life {
                continue;
            }
            let [x, y, z] =
                std::array::from_fn(|j| range_sample(None, [lo[j], hi[j]], seed ^ (j as u32 + 1)));
            let vel = (tangent * x - forward * y) * 0.5 + Vec3::Y * z;
            let rgb = profile_rgb(Some(graph), [0.35, 2.5, 2.8], seed ^ 4);
            let size =
                range_sample(graph.radius, [4., 6.], seed ^ 5) * graph.radius_scale.unwrap_or(0.5);
            out.push(ActiveParticle {
                pos: hit.victim_pos_world,
                vel,
                age,
                life,
                size_start: size * start,
                size_end: size * end,
                growth_bias: bias,
                color: [rgb[0], rgb[1], rgb[2], 1.],
                sheet: SheetId::ImpactSpark,
                additive: true,
                fade_out_sec: Some(life),
                seq_seed: 3 + (seed & 1),
                velocity_streak: range_sample(graph.trail_time, [0.0142, 0.0205], seed ^ 6),
                muzzle_trail: Some(spark_trail(
                    vel,
                    rgb,
                    graph.max_trail_length.unwrap_or(64.),
                    0.051,
                )),
                ..Default::default()
            });
        }
    }

    for (name, sheet) in [
        ("helmetGlow", SheetId::C4Led),
        ("helmetHalo", SheetId::HeFlare),
    ] {
        let Some(graph) = profiles.get(name) else {
            continue;
        };
        let seed = hit.seed ^ sheet as u32;
        let life = range_sample(graph.life, [0.1; 2], seed);
        if age >= life {
            continue;
        }
        let radius =
            range_sample(graph.radius, [1.; 2], seed ^ 1) * graph.radius_scale.unwrap_or(1.);
        let [start, end, bias] = graph.growth.unwrap_or([1., 1., 0.5]);
        let rgb = profile_rgb(Some(graph), [1.; 3], seed ^ 2);
        let alpha = range_sample(graph.alpha, [1.; 2], seed ^ 3);
        let offset = graph.local_offset.map_or(0., |v| v[0][2]);
        let mut flare = ActiveParticle {
            pos: hit.victim_pos_world + Vec3::Y * offset,
            vel: graph.velocity.map_or(Vec3::ZERO, |v| source_to_world(v[0])),
            drag: 30. * graph.drag.unwrap_or(0.),
            life,
            size_start: radius * start,
            size_end: radius * end,
            growth_bias: bias,
            roll: std::f32::consts::TAU * hash01(seed ^ 4),
            color: [rgb[0], rgb[1], rgb[2], alpha],
            sheet,
            additive: true,
            fade_out_sec: Some(life),
            ..Default::default()
        };
        flare.integrate_motion(age);
        out.push(flare);
    }
}

#[test]
fn helmet_spark_drag_matches_the_discrete_motion_at_step_boundaries() {
    for loss in [0., 0.5, 0.1] {
        let (drag, speed_scale) = spark_motion(loss);
        let mut displacement = 0.;
        let mut speed = 900.;
        for frame in 1..=8 {
            speed *= 1. - loss;
            displacement += speed / 30.;
            let mut p = ActiveParticle {
                vel: Vec3::Y * 900. * speed_scale,
                drag,
                ..Default::default()
            };
            p.integrate_motion(frame as f32 / 30.);
            assert!((p.pos.y - displacement).abs() < 0.0001);
        }
    }
}

#[test]
fn short_helmet_trails_stay_at_the_contact_until_the_child_expires() {
    let mut profiles = ParticleProfiles::default();
    profiles.0.insert(
        "helmetContact".into(),
        serde_json::from_value(serde_json::json!({
            "velocity": [[-900., -900., -1600.], [900., 900., -400.]],
            "birth_times": [0.], "fade_out_absolute": false
        }))
        .unwrap(),
    );
    for (age_sec, count) in [(0.01, 2), (0.07, 2), (0.11, 0)] {
        let hit = HurtEvent {
            victim_pos_world: Vec3::new(3., 7., 10.),
            shot_dir_world: Vec3::X,
            shot_distance: Some(806.),
            probe_tint: Vec3::ONE,
            age_sec,
            damage: 148.,
            helmet_dink: true,
            seed: 13,
        };
        let mut out = Vec::new();
        sample(&mut out, &profiles, &hit, 1. / 30.);
        let contacts: Vec<_> = out.iter().filter(|p| p.seq_seed >= 3).collect();
        assert_eq!(contacts.len(), count);
        for p in contacts {
            assert_eq!(p.pos, hit.victim_pos_world);
            let tail = p.pos - p.vel * p.streak_at(p.age);
            assert!(tail.y > p.pos.y);
        }
    }
}

#[test]
fn helmet_trails_use_the_impact_clock_on_repeated_and_skipped_frames() {
    let particles = |age_sec| {
        let hit = HurtEvent {
            victim_pos_world: Vec3::ZERO,
            shot_dir_world: Vec3::X,
            shot_distance: Some(806.),
            probe_tint: Vec3::ONE,
            age_sec,
            damage: 148.,
            helmet_dink: true,
            seed: 37,
        };
        let mut out = Vec::new();
        sample(&mut out, &ParticleProfiles::default(), &hit, 1. / 30.);
        out
    };
    let opening = particles(0.007);
    assert_eq!(opening.len(), 19);
    assert!(
        opening
            .iter()
            .all(|p| p.sheet == SheetId::ImpactSpark && p.additive && p.pos.y > 0.)
    );
    let later = particles(0.075);
    assert!(!later.is_empty());
    for (a, b) in later.iter().zip(particles(0.075)) {
        assert_eq!(a.pos, b.pos);
        assert_eq!(a.color, b.color);
        assert_eq!(a.vel, b.vel);
        assert!(a.streak_at(a.age) * a.vel.length() <= 25.001);
    }
    assert!(particles(0.5).is_empty());
}
