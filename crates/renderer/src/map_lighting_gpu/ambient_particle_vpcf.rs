use glam::Vec3;
use vibe_cs_source_assets::{NativeParticleEmitter, NativeParticleKind};

use super::ambient_particle_styles::{
    AMBIENT_MASK_HEX_LEN, AMBIENT_MAX_CONTROL_POINTS, AMBIENT_RAIN_VOLUME_INITIAL,
    AMBIENT_RAIN_VOLUME_LIFE, AmbientParticleStyle, VPCF_MARKER, VpcfControlScalar, VpcfLayer,
    VpcfPlayback, VpcfSpawn,
};

pub(super) fn ambient_seed_of(text: &str) -> f64 {
    let mut hash: u32 = 2_166_136_261;
    for unit in text.encode_utf16() {
        hash = (hash ^ u32::from(unit)).wrapping_mul(16_777_619);
    }
    f64::from(hash) / 4_294_967_296.0
}

pub(super) struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    pub(super) fn from_seed(seed: f64) -> Self {
        let state = (seed * 4_294_967_296.0).floor() as u32;
        Self { state }
    }

    pub(super) fn next_f32(&mut self) -> f32 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let mut value = self.state;
        value = (value ^ (value >> 15)).wrapping_mul(value | 1);
        value ^= value.wrapping_add((value ^ (value >> 7)).wrapping_mul(value | 0x3d));
        (f64::from(value ^ (value >> 14)) / 4_294_967_296.0) as f32
    }
}

fn ambient_srgb_channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn ambient_srgb_to_linear(c: [f32; 3]) -> [f32; 3] {
    [
        ambient_srgb_channel_to_linear(c[0].max(0.0)),
        ambient_srgb_channel_to_linear(c[1].max(0.0)),
        ambient_srgb_channel_to_linear(c[2].max(0.0)),
    ]
}

fn contains_rain_token(name: &str) -> bool {
    let bytes = name.as_bytes();
    let needle = b"rain";
    if bytes.len() < needle.len() {
        return false;
    }
    for i in 0..=bytes.len() - needle.len() {
        if &bytes[i..i + needle.len()] == needle {
            let left_ok = i == 0 || bytes[i - 1] == b'_';
            let right = i + needle.len();
            let right_ok = right < bytes.len() && (bytes[right] == b'_' || bytes[right] == b'.');
            if left_ok && right_ok {
                return true;
            }
        }
    }
    false
}

fn contains_ordered_pair(haystack: &str, first: &str, second: &str) -> bool {
    haystack
        .find(first)
        .is_some_and(|idx| haystack[idx + first.len()..].contains(second))
}

fn fallback_particle_layers(emitter: &NativeParticleEmitter) -> Vec<VpcfLayer> {
    let basename = emitter
        .effect_name
        .rsplit('/')
        .next()
        .unwrap_or(&emitter.effect_name)
        .to_ascii_lowercase();
    let mut style = match emitter.kind {
        NativeParticleKind::Rain => AmbientParticleStyle::Rain,
        NativeParticleKind::Waterfall => AmbientParticleStyle::Spray,
        NativeParticleKind::Steam => AmbientParticleStyle::Steam,
        NativeParticleKind::DustMotes | NativeParticleKind::Other => AmbientParticleStyle::Dust,
        NativeParticleKind::DustFog => AmbientParticleStyle::Sand,
        NativeParticleKind::PaperDevil => AmbientParticleStyle::Leaf,
    };

    if contains_ordered_pair(&basename, "rain", "ground") || basename.contains("ripple") {
        style = AmbientParticleStyle::Ripple;
    } else if basename.contains("water_drip") || contains_rain_token(&basename) {
        style = AmbientParticleStyle::Rain;
    } else if contains_ordered_pair(&basename, "water", "spray") {
        style = AmbientParticleStyle::Spray;
    } else if basename.contains("steam") || basename.contains("mist") {
        style = AmbientParticleStyle::Steam;
    } else if basename.contains("paper")
        || basename.contains("leaf")
        || basename.contains("leaves")
        || basename.contains("petal")
        || basename.contains("confetti")
        || basename.contains("cofetti")
        || basename.contains("tv_monitor_impact")
    {
        style = AmbientParticleStyle::Leaf;
    } else if basename.contains("ember") || basename.contains("spark") {
        style = AmbientParticleStyle::Spark;
    } else if basename.contains("moth")
        || basename.contains("insect")
        || basename.contains("firefl")
        || basename.contains("flies")
    {
        style = AmbientParticleStyle::Insect;
    } else if basename.contains("fog") || basename.contains("sand") || basename.contains("haze") {
        style = AmbientParticleStyle::Sand;
    } else if basename.contains("smoke")
        || emitter
            .texture
            .as_deref()
            .is_some_and(|t| t.contains("/smoke"))
    {
        style = AmbientParticleStyle::Smoke;
    }

    let make_layer = |layer_style: AmbientParticleStyle,
                      spawn: Option<VpcfSpawn>,
                      velocity: Option<[[f32; 3]; 2]>,
                      initial: Option<f32>,
                      life: Option<[f32; 2]>| VpcfLayer {
        style: layer_style,
        texture: None,
        sheet: None,
        spawn,
        offset: None,
        local_offset: false,
        radius: None,
        radius_scale: None,
        color: None,
        alpha: None,
        life,
        rate: None,
        noise: None,
        initial,
        max_particles: None,
        velocity,
        gravity: None,
        drag: None,
        draw_distance: None,
        visibility: None,
        trail: None,
        spawn_control_point: None,
        visibility_control_point: None,
        radius_control: None,
        alpha_control: None,
        color_control: None,
        color_scale: None,
        additive: false,
        secondary: false,
    };

    let spawn = emitter.bounds.map(|bounds| VpcfSpawn::Box { bounds });
    let velocity = emitter.velocity.map(|v| [v, v]);

    if basename == "rain_volume.vpcf" || basename == "rain_volume.vpcf_c" {
        return vec![make_layer(
            style,
            spawn,
            velocity,
            Some(AMBIENT_RAIN_VOLUME_INITIAL),
            Some(AMBIENT_RAIN_VOLUME_LIFE),
        )];
    }

    let main_layer = make_layer(style, spawn, velocity, None, None);
    if emitter.kind == NativeParticleKind::Waterfall {
        vec![
            make_layer(AmbientParticleStyle::Foam, None, None, None, None),
            main_layer,
        ]
    } else {
        vec![main_layer]
    }
}

fn valid_control_scalar(c: &VpcfControlScalar) -> bool {
    c.point < AMBIENT_MAX_CONTROL_POINTS
        && c.component < 3
        && c.remap.is_none_or(|r| {
            r[0][0].is_finite() && r[0][1].is_finite() && r[1][0].is_finite() && r[1][1].is_finite()
        })
}

fn valid_vpcf_layer(layer: &VpcfLayer) -> bool {
    let opt_f = |v: Option<f32>| v.is_none_or(f32::is_finite);
    let opt_r2 = |v: Option<[f32; 2]>| v.is_none_or(|a| a[0].is_finite() && a[1].is_finite());
    let opt_v3 = |v: Option<[f32; 3]>| v.is_none_or(|a| a.iter().all(|x| x.is_finite()));
    let opt_v3p = |v: Option<[[f32; 3]; 2]>| {
        v.is_none_or(|p| p[0].iter().all(|x| x.is_finite()) && p[1].iter().all(|x| x.is_finite()))
    };
    if !(opt_f(layer.rate)
        && opt_f(layer.initial)
        && opt_f(layer.max_particles)
        && opt_f(layer.drag)
        && opt_f(layer.draw_distance))
    {
        return false;
    }
    if !(opt_r2(layer.radius)
        && opt_r2(layer.radius_scale)
        && opt_r2(layer.life)
        && opt_r2(layer.alpha)
        && layer.trail.as_ref().is_none_or(|trail| {
            opt_r2(trail.duration) && trail.length_scale.is_finite() && trail.max_length.is_finite()
        }))
    {
        return false;
    }
    if !(opt_v3p(layer.velocity) && opt_v3p(layer.offset) && opt_v3(layer.gravity)) {
        return false;
    }
    if let Some(c) = layer.color
        && !(c[0].iter().all(|x| x.is_finite()) && c[1].iter().all(|x| x.is_finite()))
    {
        return false;
    }
    if let Some(v) = &layer.visibility
        && !(v.distance[0].is_finite()
            && v.distance[1].is_finite()
            && v.alpha[0].is_finite()
            && v.alpha[1].is_finite()
            && v.radius[0].is_finite()
            && v.radius[1].is_finite())
    {
        return false;
    }
    if let Some(n) = &layer.noise
        && !(n.output[0].is_finite()
            && n.output[1].is_finite()
            && n.scale.is_finite()
            && n.offset.is_finite())
    {
        return false;
    }
    if layer
        .spawn_control_point
        .is_some_and(|p| p >= AMBIENT_MAX_CONTROL_POINTS)
        || layer
            .visibility_control_point
            .is_some_and(|p| p >= AMBIENT_MAX_CONTROL_POINTS)
        || layer
            .color_control
            .is_some_and(|p| p >= AMBIENT_MAX_CONTROL_POINTS)
        || layer
            .radius_control
            .as_ref()
            .is_some_and(|c| !valid_control_scalar(c))
        || layer
            .alpha_control
            .as_ref()
            .is_some_and(|c| !valid_control_scalar(c))
        || !opt_v3(layer.color_scale)
    {
        return false;
    }
    if let Some(spawn) = &layer.spawn {
        match spawn {
            VpcfSpawn::Box { bounds } => {
                if !(bounds[0].iter().all(|x| x.is_finite())
                    && bounds[1].iter().all(|x| x.is_finite()))
                {
                    return false;
                }
            }
            VpcfSpawn::Ring { radius } => {
                if !(radius[0].is_finite() && radius[1].is_finite()) {
                    return false;
                }
            }
            VpcfSpawn::Sphere {
                radius,
                bias,
                hemisphere,
            } => {
                if !(radius[0].is_finite()
                    && radius[1].is_finite()
                    && bias.iter().all(|x| x.is_finite())
                    && hemisphere.iter().all(|x| x.is_finite()))
                {
                    return false;
                }
            }
            VpcfSpawn::Snapshot => {}
        }
    }
    true
}

pub(super) fn parse_particle_playback(emitter: &NativeParticleEmitter) -> VpcfPlayback {
    if let Some(tex) = emitter.texture.as_deref()
        && let Some(idx) = tex.find(VPCF_MARKER)
        && let Ok(parsed) = serde_json::from_str::<VpcfPlayback>(&tex[idx + VPCF_MARKER.len()..])
        && (parsed.glow.is_some() || !parsed.layers.is_empty())
        && parsed.layers.iter().all(valid_vpcf_layer)
        && parsed.control_points.as_ref().is_none_or(|cps| {
            cps.iter().all(|(&k, cp)| {
                k < AMBIENT_MAX_CONTROL_POINTS
                    && cp.value.iter().all(|x| x.is_finite())
                    && cp.angles.is_none_or(|a| a.iter().all(|x| x.is_finite()))
                    && cp.parent.is_none_or(|p| p < AMBIENT_MAX_CONTROL_POINTS)
            })
        })
        && parsed.snapshot.as_ref().is_none_or(|snap| {
            snap.iter().all(|pt| {
                pt.position.iter().all(|x| x.is_finite())
                    && pt.color.iter().all(|x| x.is_finite())
                    && pt.radius.is_finite()
            })
        })
    {
        return parsed;
    }
    VpcfPlayback {
        layers: fallback_particle_layers(emitter),
        glow: None,
        snapshot: None,
        masks: None,
        control_points: None,
    }
}

pub(super) fn is_valid_mask_hex(s: &str) -> bool {
    s.len() == AMBIENT_MASK_HEX_LEN && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn sample_range(r: [f32; 2], t: f32) -> f32 {
    r[0] + (r[1] - r[0]) * t
}

pub(super) fn sample_vec_range(lo: [f32; 3], hi: [f32; 3], next: &mut dyn FnMut() -> f32) -> Vec3 {
    Vec3::new(
        sample_range([lo[0], hi[0]], next()),
        sample_range([lo[1], hi[1]], next()),
        sample_range([lo[2], hi[2]], next()),
    )
}

pub(super) fn sample_spawn_point(
    spawn: Option<&VpcfSpawn>,
    extent: [f32; 3],
    next: &mut dyn FnMut() -> f32,
) -> Vec3 {
    match spawn {
        Some(VpcfSpawn::Snapshot) => Vec3::ZERO,
        Some(VpcfSpawn::Ring { radius }) => {
            let angle = std::f32::consts::TAU * next();
            let r = sample_range(*radius, next());
            Vec3::new(r * angle.cos(), r * angle.sin(), 0.0)
        }
        Some(VpcfSpawn::Sphere {
            radius,
            bias,
            hemisphere,
        }) => {
            let angle = std::f32::consts::TAU * next();
            let z = 2.0 * next() - 1.0;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let r3 = sample_range([radius[0].powi(3), radius[1].powi(3)], next());
            let rad = r3.cbrt();
            let pt = [r * angle.cos(), r * angle.sin(), z];
            let axis = |i: usize| {
                let c = if hemisphere[i] == 0.0 {
                    pt[i]
                } else {
                    pt[i].abs()
                };
                c * rad * bias[i]
            };
            Vec3::new(axis(0), axis(1), axis(2))
        }
        Some(VpcfSpawn::Box { bounds }) => sample_vec_range(bounds[0], bounds[1], next),
        None => sample_vec_range([-extent[0], -extent[1], -extent[2]], extent, next),
    }
}

#[cfg(test)]
#[test]
fn ambient_playback_preserves_trail_duration_and_glow_marker() {
    let mut emitter = NativeParticleEmitter {
        position: [0.0; 3],
        angles: [0.0; 3],
        effect_name: "particles/effect.vpcf".into(),
        kind: NativeParticleKind::Rain,
        bounds: None,
        scale: [1.0; 3],
        tint: [1.0; 3],
        start_active: true,
        velocity: None,
        texture: Some(concat!(
            r#"#vpcf1={"layers":[{"style":"rain","trail":{"duration":[0.1,0.2],"lengthScale":0.5,"maxLength":16,"#,
            r#""minLength":0,"lengthFadeInTime":0,"ignoreDt":false,"constrainRadiusToLengthRatio":1,"#,
            r#""clampV":true,"clampUv":false,"effectsBloom":false,"scaleOffsetV":[1,0],"sequence":[0,0],"#,
            r#""fitLifetime":false,"bursts":[],"flipUvBasedOnPitchYaw":false,"textures":[]}}]}"#,
        ).into()),
        snapshot: None,
    };
    let parsed = parse_particle_playback(&emitter);
    let trail = parsed.layers[0].trail.as_ref().unwrap();
    assert_eq!(trail.duration, Some([0.1, 0.2]));
    assert_eq!(trail.length_scale, 0.5);
    assert_eq!(trail.max_length, 16.0);
    emitter.texture = Some(r#"#vpcf1={"layers":[],"glow":{"radius":[45,48],"alpha":0.784314,"color":[1,0,0],"renderers":[{"texture":"materials/sprites/glow04.vtex","effectsBloom":false,"radiusScale":0.3,"alphaScale":0.4117645,"selfIllum":1,"overbright":2,"featheringMaxDistance":15}]}}"#.into());
    assert!(parse_particle_playback(&emitter).glow.is_some());
}
