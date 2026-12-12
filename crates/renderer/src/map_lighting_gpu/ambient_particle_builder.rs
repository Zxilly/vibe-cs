use std::collections::{BTreeMap, HashMap};

use glam::{EulerRot, Quat, Vec3};
use vibe_cs_source_assets::NativeAmbient;

use crate::camera::source_to_world;

use super::{
    AmbientParticleInstance,
    ambient_particle_styles::{
        AMBIENT_DRAG_MULTIPLIER, AMBIENT_ENVELOPE_BASE_PADDING, AMBIENT_ENVELOPE_RADIUS_SCALE,
        AMBIENT_ENVELOPE_WIND_SCALE, AMBIENT_MASK_EDGE, AMBIENT_MASK_NIBBLE_TO_BYTE,
        AMBIENT_MAX_MASK_LAYERS, AMBIENT_MIN_ACTIVE_FRACTION, AMBIENT_MIN_LIFE,
        AMBIENT_MIN_RADIUS, AMBIENT_NOISE_SEED_STRIDE, AMBIENT_RAIN_ALPHA_THRESHOLD,
        AMBIENT_RAIN_DENSITY_GAIN_CAP, AMBIENT_SAND_DENSITY_GAIN_CAP, AMBIENT_SEED_JITTER,
        AmbientParticleStyle, VpcfControlPoint, VpcfControlScalar, VpcfSnapshotPoint, VpcfSpawn,
    },
    ambient_particle_vpcf::{
        Mulberry32, ambient_seed_of, ambient_srgb_to_linear, is_valid_mask_hex,
        parse_particle_playback, sample_range, sample_spawn_point, sample_vec_range,
    },
};

/// CPU-prepared ambient particle instances + 64x64 `R8Unorm` sprite masks built from [`NativeAmbient`].
#[derive(Debug, Clone)]
pub struct AmbientParticleCpuData {
    pub instances: Vec<AmbientParticleInstance>,
    pub mask_bytes: Vec<u8>,
    pub mask_layers: u32,
    pub active_emitter_count: usize,
    pub(super) sheet_instances: BTreeMap<String, Vec<AmbientParticleInstance>>,
}

/// Builds deterministic GPU ambient particle instances & sprite masks matching `968dc392:mapAmbientEffects.ts`.
pub fn build_ambient_particle_data(ambient: &NativeAmbient) -> Option<AmbientParticleCpuData> {
    let mask_texels = (AMBIENT_MASK_EDGE * AMBIENT_MASK_EDGE) as usize;
    let mut instances = Vec::new();
    let mut sheet_instances = BTreeMap::<String, Vec<_>>::new();
    let mut mask_ids: HashMap<String, u32> = HashMap::new();
    let mut mask_bytes: Vec<u8> = vec![255u8; mask_texels];
    let mut active_emitter_count = 0usize;

    let wind_limit = ambient
        .wind
        .map_or(0.0_f32, |w| w.max_speed.max(w.gust_speed[1]));

    for emitter in &ambient.emitters {
        if !emitter.start_active {
            continue;
        }
        let playback = parse_particle_playback(emitter);
        let Some(first_layer) = playback.layers.first() else {
            continue;
        };
        active_emitter_count += 1;
        let seed_key = format!(
            "{}/{},{},{}",
            emitter.effect_name, emitter.position[0], emitter.position[1], emitter.position[2]
        );
        let seed = ambient_seed_of(&seed_key);
        let mut rng = Mulberry32::from_seed(seed);

        let scale = Vec3::from_array(emitter.scale);
        let radius_scale = emitter
            .scale
            .iter()
            .map(|v| v.abs())
            .fold(0.0_f32, f32::max);
        let cp0 = VpcfControlPoint {
            value: emitter.position,
            angles: Some(emitter.angles),
            parent: None,
        };
        let get_cp = |idx: Option<usize>| -> &VpcfControlPoint {
            let i = idx.unwrap_or(0);
            playback
                .control_points
                .as_ref()
                .and_then(|m| m.get(&i))
                .unwrap_or(&cp0)
        };
        let eval_control_scalar = |c: &VpcfControlScalar| -> f32 {
            let val = get_cp(Some(c.point)).value[c.component];
            match c.remap {
                None => val,
                Some([[from, to], [min_v, max_v]]) => {
                    let t = if (from - to).abs() < 1e-12 {
                        if val >= to { 1.0 } else { 0.0 }
                    } else {
                        ((val - from) / (to - from)).clamp(0.0, 1.0)
                    };
                    sample_range([min_v, max_v], t)
                }
            }
        };

        let mut samples: Vec<f32> = Vec::new();
        let mut profile = first_layer.style.profile();

        for layer in &playback.layers {
            if !layer.secondary {
                samples.clear();
                profile = layer.style.profile();
            }
            let mut sample_idx = 0usize;
            let mut random = || -> f32 {
                if sample_idx == samples.len() {
                    samples.push(rng.next_f32());
                }
                let v = samples[sample_idx];
                sample_idx += 1;
                v
            };

            let control = get_cp(layer.spawn_control_point);
            let [pitch, yaw, roll] = control.angles.unwrap_or_else(|| {
                control
                    .parent
                    .and_then(|p| get_cp(Some(p)).angles)
                    .unwrap_or(emitter.angles)
            });
            let rotation = Quat::from_euler(
                EulerRot::ZYX,
                yaw.to_radians(),
                pitch.to_radians(),
                roll.to_radians(),
            );
            let world = Vec3::from_array(control.value);
            let mode = layer.style.mode_f32();

            let sheet = layer.sheet.zip(layer.texture.as_ref());
            let mut mask_id = 0u32;
            if let Some(tex_name) = layer.texture.as_deref()
                && let Some(mask_hex) = playback.masks.as_ref().and_then(|m| m.get(tex_name))
                && is_valid_mask_hex(mask_hex)
            {
                if let Some(&existing) = mask_ids.get(mask_hex) {
                    mask_id = existing;
                } else if mask_ids.len() < AMBIENT_MAX_MASK_LAYERS {
                    let next_id = (mask_bytes.len() / mask_texels) as u32;
                    for b in mask_hex.bytes() {
                        let nibble = if b.is_ascii_digit() { b - b'0' } else { b - b'a' + 10 };
                        mask_bytes.push(nibble * AMBIENT_MASK_NIBBLE_TO_BYTE);
                    }
                    mask_ids.insert(mask_hex.clone(), next_id);
                    mask_id = next_id;
                }
            }

            let lives = layer.life.unwrap_or(profile.life);
            let points = if matches!(layer.spawn, Some(VpcfSpawn::Snapshot)) {
                playback.snapshot.as_deref()
            } else {
                None
            };
            let rate = match &layer.noise {
                None => layer.rate,
                Some(n) => Some(n.output[1].max(0.0) + layer.rate.unwrap_or(0.0)),
            };
            if layer.noise.is_some()
                && rate == Some(0.0)
                && layer.initial.is_none_or(|v| v == 0.0)
            {
                continue;
            }
            let expected = match rate {
                None => layer.initial.unwrap_or(profile.count as f32),
                Some(r) => layer
                    .initial
                    .unwrap_or(0.0)
                    .max(r * (lives[0] + lives[1]) * 0.5),
            };
            let max_p = layer
                .max_particles
                .map_or(profile.limit, |v| (v.max(1.0) as usize).min(profile.limit));
            let limit = max_p.max(1);
            let pt_len = points.map_or(0, <[VpcfSnapshotPoint]>::len);
            let count = (expected.round().max(1.0) as usize).max(pt_len).min(limit);

            let gravity_src = layer.gravity.unwrap_or(profile.gravity);
            let gravity_w = source_to_world(gravity_src);
            let base_growth = layer.radius_scale.unwrap_or(profile.growth);
            let control_radius = layer
                .radius_control
                .as_ref()
                .map_or(1.0, |c| eval_control_scalar(c).max(0.0));
            let growth = [base_growth[0] * control_radius, base_growth[1] * control_radius];
            let profile_trail = if layer.style == AmbientParticleStyle::Spark && layer.life.is_some() {
                [0.0; 2]
            } else {
                profile.trail.unwrap_or([0.0; 2])
            };
            let velocity_range = layer.velocity.unwrap_or_else(|| {
                if layer.gravity.is_some() {
                    [[0.0; 3], [0.0; 3]]
                } else {
                    [profile.velocity, profile.velocity]
                }
            });
            let distance = layer
                .draw_distance
                .filter(|&d| d != 0.0)
                .unwrap_or(profile.distance)
                .max(1.0);
            let drag = layer.drag.unwrap_or(0.0).max(0.0) * AMBIENT_DRAG_MULTIPLIER;

            let mut placement_tint = emitter.tint;
            if let Some(cs) = layer.color_scale {
                placement_tint[0] *= cs[0];
                placement_tint[1] *= cs[1];
                placement_tint[2] *= cs[2];
            }
            if let Some(cc) = layer.color_control {
                let cv = get_cp(Some(cc)).value;
                placement_tint[0] *= (cv[0] / 255.0).clamp(0.0, 1.0);
                placement_tint[1] *= (cv[1] / 255.0).clamp(0.0, 1.0);
                placement_tint[2] *= (cv[2] / 255.0).clamp(0.0, 1.0);
            }
            let control_alpha = layer
                .alpha_control
                .as_ref()
                .map_or(1.0, |c| eval_control_scalar(c).max(0.0));
            let fade = layer.visibility.as_ref();
            let ratio_sqrt = (expected / count as f32).max(1.0).sqrt();
            let density_gain = match layer.style {
                AmbientParticleStyle::Rain => ratio_sqrt.min(AMBIENT_RAIN_DENSITY_GAIN_CAP),
                AmbientParticleStyle::Sand => ratio_sqrt.min(AMBIENT_SAND_DENSITY_GAIN_CAP),
                _ => 1.0,
            };

            let vis_cp_w = source_to_world(get_cp(layer.visibility_control_point).value);
            let blend_alpha = if layer.additive || layer.style == AmbientParticleStyle::Spark {
                0.0
            } else {
                1.0
            };

            for index in 0..count {
                let point = points.filter(|p| !p.is_empty()).map(|p| &p[index % p.len()]);
                let mut pos_src = match point {
                    Some(pt) => Vec3::from_array(pt.position),
                    None => sample_spawn_point(layer.spawn.as_ref(), profile.extent, &mut random),
                };
                let offset = match layer.offset {
                    Some([lo, hi]) => sample_vec_range(lo, hi, &mut random),
                    None => Vec3::ZERO,
                };
                if layer.local_offset {
                    pos_src += offset;
                }
                pos_src = rotation * (pos_src * scale) + world;
                if !layer.local_offset {
                    pos_src += offset;
                }
                let vel_src =
                    rotation * sample_vec_range(velocity_range[0], velocity_range[1], &mut random);
                let life = sample_range(lives, random()).max(AMBIENT_MIN_LIFE);
                let base_rad = match point {
                    Some(pt) if pt.radius != 0.0 => pt.radius,
                    _ => sample_range(layer.radius.unwrap_or(profile.radius), random()),
                };
                let radius = (base_rad * radius_scale).max(AMBIENT_MIN_RADIUS);

                let mut color = profile.color;
                if let Some([ca, cb]) = layer.color {
                    let m = random();
                    color = [
                        sample_range([ca[0], cb[0]], m),
                        sample_range([ca[1], cb[1]], m),
                        sample_range([ca[2], cb[2]], m),
                    ];
                }
                if let Some(pt) = point {
                    color[0] *= pt.color[0];
                    color[1] *= pt.color[1];
                    color[2] *= pt.color[2];
                }
                color[0] *= placement_tint[0];
                color[1] *= placement_tint[1];
                color[2] *= placement_tint[2];
                let linear_color = ambient_srgb_to_linear(color);

                let alpha = layer
                    .alpha
                    .map_or(profile.opacity, |a| sample_range(a, random()))
                    * control_alpha;
                let trail = layer.trail.as_ref().map_or(profile_trail, |trail| {
                    let duration = trail.duration.map_or(profile_trail[0], |range| {
                        sample_range(range, random())
                    });
                    [duration * trail.length_scale, trail.max_length]
                });
                let max_speed = vel_src.length() + gravity_w.length() * life;
                let max_growth = growth[0].max(growth[1]);
                let max_fade_rad = fade.map_or(1.0_f32, |f| f.radius[0].max(f.radius[1]));
                let padding = max_speed * life
                    + AMBIENT_ENVELOPE_RADIUS_SCALE * radius * max_growth * max_fade_rad
                    + (max_speed * trail[0]).min(trail[1]) * 0.5
                    + AMBIENT_ENVELOPE_WIND_SCALE * wind_limit * life
                    + AMBIENT_ENVELOPE_BASE_PADDING;

                let pos_w = source_to_world(pos_src.to_array());
                let vel_w = source_to_world(vel_src.to_array());
                let variation = (index as f32 + random() * AMBIENT_SEED_JITTER) / count as f32;

                let weighted_alpha = if layer.style == AmbientParticleStyle::Rain
                    && alpha >= AMBIENT_RAIN_ALPHA_THRESHOLD
                {
                    alpha
                } else {
                    alpha * density_gain
                };
                let fraction = if (pt_len > 0 || layer.noise.is_some())
                    && let Some(r) = rate
                {
                    (r * life / count as f32).clamp(AMBIENT_MIN_ACTIVE_FRACTION, 1.0)
                } else {
                    1.0
                };
                let fade_rad = fade.map_or([1.0, 1.0], |f| f.radius);
                let fade_dist = fade.map_or([0.0, 0.0], |f| f.distance);
                let fade_alpha = fade.map_or([1.0, 1.0], |f| f.alpha);
                let emission_noise = match (&layer.noise, rate) {
                    (Some(n), Some(r)) if r != 0.0 => {
                        let base_rate = layer.rate.unwrap_or(0.0);
                        [
                            (n.output[0] + base_rate) / r,
                            (n.output[1] + base_rate) / r,
                            n.scale,
                            n.offset + (seed as f32) * AMBIENT_NOISE_SEED_STRIDE,
                        ]
                    }
                    _ => [0.0; 4],
                };

                let instance = AmbientParticleInstance {
                    source_mode: [pos_w.x, pos_w.y, pos_w.z, mode],
                    speed_life: [vel_w.x, vel_w.y, vel_w.z, life],
                    gravity_bounds: [gravity_w.x, gravity_w.y, gravity_w.z, padding],
                    shape_seed: [radius, trail[0], trail[1], variation],
                    appearance: [growth[0], growth[1], drag, distance],
                    tint: [
                        linear_color[0],
                        linear_color[1],
                        linear_color[2],
                        weighted_alpha.min(1.0),
                    ],
                    timing_mask: sheet.map_or(
                        [fraction, mask_id as f32, fade_rad[0], fade_rad[1]],
                        |(sheet, _)| [fraction, sheet.animation_rate, sheet.center_y, 0.0],
                    ),
                    control_point: [vis_cp_w.x, vis_cp_w.y, vis_cp_w.z, blend_alpha],
                    visibility: [fade_dist[0], fade_dist[1], fade_alpha[0], fade_alpha[1]],
                    emission_noise,
                };
                if let Some((_, texture)) = sheet {
                    sheet_instances.entry(texture.clone()).or_default().push(instance);
                } else {
                    instances.push(instance);
                }
            }
        }
    }

    if instances.is_empty() && sheet_instances.is_empty() {
        return None;
    }

    let mask_layers = (mask_bytes.len() / mask_texels) as u32;
    Some(AmbientParticleCpuData {
        instances,
        mask_bytes,
        mask_layers,
        active_emitter_count,
        sheet_instances,
    })
}
