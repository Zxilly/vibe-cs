//! Velocity-stretched spark.vtex trails selected by the weapon's shoot animation.

use std::sync::Arc;

use super::{
    ActiveParticle, FireEvent, MuzzleTrail, ParticleProfile, SheetId, TrailTime, biased_range,
    bloom_ratio, hash01, is_pistol_item, is_smg_item, is_sniper_item, omitted_child, profile_drag,
    profile_gravity_y, profile_rgb, range_sample,
};

/// The parent VPCFs choose two children of group 2. Each group lists the
/// spark child in a different slot. The suppressed rifle and SMG graphs
/// have only two children in that group, so both survive.
pub(super) fn profile_id(item: Option<u32>, suppressed: bool, seed: u32) -> Option<&'static str> {
    match item? {
        _ if suppressed => Some("muzzleSmgSpark"),
        1 => (seed % 3 != 2).then_some("muzzleSpark"),
        7 | 13 | 39 | 60 => (omitted_child(seed) != 2).then_some("muzzleSpark"),
        10 | 16 => Some("muzzleSpark"),
        14 | 28 => (omitted_child(seed) != 1).then_some("muzzleMachineGunSpark"),
        25 | 27 | 29 | 35 => seed.is_multiple_of(2).then_some("muzzleShotgunSpark"),
        64 => (seed % 3 != 2).then_some("muzzlePistolSpark"),
        id if is_sniper_item(id) => Some("muzzleSniperSpark"),
        id if is_pistol_item(id) => Some("muzzlePistolSpark"),
        id if is_smg_item(id) => (omitted_child(seed) != 1).then_some("muzzleSmgSpark"),
        _ => None,
    }
}

pub(super) fn emit(out: &mut Vec<ActiveParticle>, ev: &FireEvent, graph: &ParticleProfile) {
    let (Some(spark), Some([lo, hi]), Some(life), Some(radius), Some(time)) = (
        &graph.spark,
        graph.velocity,
        graph.life,
        graph.radius,
        graph.trail_time,
    ) else {
        return;
    };
    let count = range_sample(None, spark.burst, ev.seed ^ 0x71).round() as u32;
    let origin = ev.pov.map_or(ev.muzzle_pos_world, |p| p.position);
    let local = |x, y, z| ev.muzzle_forward * x - ev.muzzle_right * y + ev.muzzle_up * z;
    let [start, end, bias] = graph.growth.unwrap_or([1., 1., 0.5]);
    let curve = spark.trail_curve.clone().map(Arc::new);
    for i in 0..count {
        let seed = ev.seed.wrapping_add(101 + i * 19);
        // CreateWithinSphereTransform folds X into the forward hemisphere
        // and halves both lateral spans. The demo omits the noise phase.
        let x = hash01(seed ^ 0x21);
        let (sin, cos) = (hash01(seed ^ 0x22) * std::f32::consts::TAU).sin_cos();
        let side = (1. - x * x).sqrt() * 0.5;
        let distance = spark.spawn_radius * hash01(seed ^ 0x23).cbrt();
        let pos = origin + local(x, side * cos, side * sin) * distance;
        let noise = |axis: usize| range_sample(None, [lo[axis], hi[axis]], seed ^ axis as u32);
        let vel = local(
            noise(0) + range_sample(graph.speed, [0.; 2], seed ^ 0x24),
            noise(1),
            noise(2),
        );
        let life = biased_range(life, graph.life_bias, seed ^ 0x31);
        let age = life * range_sample(graph.age_noise, [0.; 2], seed ^ 0x32);
        let radius = biased_range(radius, graph.radius_bias, seed ^ 0x33);
        let time = biased_range(time, graph.trail_time_bias, seed ^ 0x34);
        let rgb = profile_rgb(Some(graph), [1.; 3], seed ^ 0x35);
        // Both renderers share the same position, velocity and random values.
        // The colour fades to black, equivalent to fading alpha for additive RGB.
        for layer in &spark.layers {
            let duration = time * layer.length_scale;
            let size = radius * layer.radius_scale;
            out.push(ActiveParticle {
                pos,
                vel,
                age,
                life,
                gravity: profile_gravity_y(Some(graph), 0.),
                drag: profile_drag(Some(graph), 0.),
                size_start: size * start,
                size_end: size * end,
                growth_bias: bias,
                color: [rgb[0], rgb[1], rgb[2], 1.],
                fade_out_sec: graph
                    .color_fade_window
                    .map(|[start, end]| life * (end - start)),
                sheet: SheetId::Tracer,
                additive: true,
                bloom_ratio: bloom_ratio(graph),
                bloom_lighten: graph.bloom_lighten == Some(true),
                velocity_streak: duration,
                muzzle_trail: Some(MuzzleTrail {
                    bloom_layers: None,
                    radius_taper: layer.taper,
                    tail_color: rgb,
                    time: match &curve {
                        Some(knots) => TrailTime::Curve {
                            knots: Arc::clone(knots),
                            scale: layer.length_scale,
                        },
                        None => TrailTime::Ramp(
                            spark.trail_end.map_or(0., |end| -duration / (life * end)),
                        ),
                    },
                    time_limits: [
                        0.,
                        graph.max_trail_length.unwrap_or(f32::INFINITY) / vel.length(),
                    ],
                    length_fade_in: layer.fade_in,
                    max_size: layer.max_size,
                }),
                ..Default::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn shot(item: u32) -> FireEvent {
        FireEvent {
            age_sec: 0.,
            newly_emitted: true,
            weapon_item_def: Some(item),
            pov: None,
            muzzle_pos_world: Vec3::new(3., 8., -4.),
            muzzle_forward: Vec3::NEG_Z,
            muzzle_right: Vec3::X,
            muzzle_up: Vec3::Y,
            suppressed: false,
            seed: 0,
            eject: None,
        }
    }

    #[test]
    fn spark_selection_follows_the_parent_child_groups() {
        assert_eq!(profile_id(Some(1), false, 2), None);
        assert_eq!(profile_id(Some(1), false, 0), Some("muzzleSpark"));
        assert_eq!(profile_id(Some(33), false, 3), None);
        assert_eq!(profile_id(Some(33), false, 6), Some("muzzleSmgSpark"));
        assert_eq!(profile_id(Some(60), true, 3), Some("muzzleSmgSpark"));
        assert_eq!(profile_id(Some(61), false, 3), Some("muzzlePistolSpark"));
        for item in [9, 11, 38, 40] {
            assert_eq!(profile_id(Some(item), false, 3), Some("muzzleSniperSpark"));
        }
        assert_eq!(profile_id(Some(8), false, 0), None);
    }

    #[test]
    fn spark_layers_share_motion_and_fade_to_zero_length() {
        let graph: ParticleProfile = serde_json::from_value(serde_json::json!({
            "birth_times": [0.], "fade_out_absolute": false, "life": [0.5, 0.5],
            "radius": [0.25, 0.25], "speed": [100., 100.],
            "velocity": [[200., 100., 50.], [200., 100., 50.]],
            "gravity": [0., 0., -500.], "drag": 0.2,
            "overbright": 4., "bloom_overbright": 4.,
            "trail_time": [0.01, 0.01], "color_fade_window": [0.25, 1.],
            "spark": {
                "burst": [2., 2.], "spawn_radius": 1.5, "trail_end": 0.65,
                "layers": [
                    {"length_scale": 2., "fade_in": 0.1, "radius_scale": 1., "taper": 1.},
                    {"length_scale": 3., "fade_in": 0.5, "radius_scale": 5., "taper": 0.5}
                ]
            }
        }))
        .unwrap();
        let shot = shot(1);
        let mut out = Vec::new();
        emit(&mut out, &shot, &graph);
        assert_eq!(out.len(), 4);
        for pair in out.chunks_exact(2) {
            let (core, glow) = (&pair[0], &pair[1]);
            let offset = core.pos - shot.muzzle_pos_world;
            assert!(offset.length() <= 1.5 && offset.z <= 0.);
            assert_eq!(core.pos, glow.pos);
            assert_eq!(core.vel, Vec3::new(-100., 50., -300.));
            assert_eq!(core.vel, glow.vel);
            assert_eq!((core.gravity, core.drag), (500., 6.));
            assert_eq!(core.fade_out_sec, Some(0.375));
            assert_eq!(core.bloom_ratio, 1.);
            assert_eq!(core.size_start, 0.25);
            assert_eq!(glow.size_start, 1.25);
            assert_eq!(core.streak_at(0.), 0.);
            assert!(core.streak_at(0.1) > glow.streak_at(0.1));
            assert_eq!(core.streak_at(0.4), 0.);
        }
    }

    #[test]
    fn sniper_spark_curve_replaces_initial_trail_time_before_length_scaling() {
        let graph: ParticleProfile = serde_json::from_value(serde_json::json!({
            "birth_times": [0.], "fade_out_absolute": false, "life": [0.4, 0.4],
            "radius": [0.25, 0.25], "velocity": [[500., 0., 0.], [500., 0., 0.]],
            "trail_time": [0.1, 0.1], "max_trail_length": 10.,
            "spark": {
                "burst": [1., 1.], "spawn_radius": 1.5,
                "trail_curve": [[0., 0., 0., 0.], [0.5, 0.005, 0., 0.], [0.75, 0.1, 0., 0.]],
                "layers": [
                    {"length_scale": 1., "fade_in": 0., "radius_scale": 1., "taper": 1.},
                    {"length_scale": 3., "fade_in": 0., "radius_scale": 5., "taper": 0.5}
                ]
            }
        }))
        .unwrap();
        let mut out = Vec::new();
        emit(&mut out, &shot(9), &graph);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].bloom_ratio, 0.);
        assert_eq!(out[0].streak_at(0.), 0.);
        assert_eq!(out[0].streak_at(0.2), 0.005);
        assert_eq!(out[1].streak_at(0.2), 0.015);
        assert_eq!(out[1].streak_at(0.3), 10. / 500.);
    }
}
