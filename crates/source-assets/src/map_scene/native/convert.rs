use super::super::shading::{
    Animation, Atmosphere, Blend, Bloom, Border, Channel, Exposure, ExposureMetering, Facing,
    FogLayer, Softness, SunShadow, WaterSkyboxFade,
};
use super::lighting_types::{
    NativeAtmosphere, NativeBloom, NativeExposure, NativeExposureMetering, NativeFogLayer,
    NativeSunShadow,
};
use super::material_effects_types::{NativeFoliageNoise, NativeFoliageWind};
use super::material_types::{
    Encoding, NativeAnimation, NativeBorder, NativeFacing, NativeLayerBorder, NativeLayerOcclusion,
    NativeMip, NativeSoftness, NativeTexture, NativeWaterSkyboxFade,
};
use super::scene_types::{
    NativeAmbient, NativeBackdrop, NativeParticleEmitter, NativeParticleKind, NativeRopeSegment,
    NativeSkyEffectAddress, NativeSkyEffectBlend, NativeSkyEffectFade, NativeSkyEffectFeather,
    NativeWind, SceneBackdrop,
};
use crate::{
    MapRenderBatch,
    map_render::{
        ambient::{MapAmbientBundle, MapParticleEmitter, MapParticleKind, MapRopeSegment, MapWind},
        sky::effects::{SkyEffectAddress, SkyEffectBlend, SkyEffectFade, SkyEffectFeather},
    },
    material::{FoliageNoise, FoliageWind, LayerBorder, LayerOcclusion, srgb_to_linear},
};
// ── Conversion helpers ──────────────────────────────────────────────────────────────────

pub(super) const fn channel_to_u8(channel: Channel) -> u8 {
    match channel {
        Channel::R => 0,
        Channel::G => 1,
        Channel::A => 3,
    }
}

pub(super) const fn convert_facing(f: Facing) -> NativeFacing {
    NativeFacing {
        direction: f.direction,
        spread: f.spread,
        softness: f.softness,
    }
}

pub(super) const fn convert_softness(s: Softness) -> NativeSoftness {
    match s {
        Softness::Constant { value } => NativeSoftness::Constant { value },
        Softness::MaskRed => NativeSoftness::MaskRed,
        Softness::PaintAlpha => NativeSoftness::PaintAlpha,
    }
}

pub(super) const fn convert_border(b: Border) -> NativeBorder {
    NativeBorder {
        offset: b.offset,
        softness: b.softness,
        strength: b.strength,
        tint: b.tint,
    }
}

pub(super) const fn convert_animation(a: Animation) -> NativeAnimation {
    NativeAnimation {
        grid: a.grid,
        frames: a.frames,
        frame_seconds: a.frame_seconds,
        offset_seconds: a.offset_seconds,
    }
}

pub(super) const fn convert_water_skybox_fade(f: WaterSkyboxFade) -> NativeWaterSkyboxFade {
    NativeWaterSkyboxFade {
        min: f.min,
        max: f.max,
        range: f.range,
    }
}

pub(super) fn convert_foliage_wind(w: &FoliageWind) -> NativeFoliageWind {
    match w {
        FoliageWind::Sway { sway, flutter } => NativeFoliageWind::Sway {
            sway: *sway,
            flutter: *flutter,
        },
        FoliageWind::Noise {
            layers,
            use_env_wind,
        } => NativeFoliageWind::Noise {
            layers: layers.each_ref().map(|n: &FoliageNoise| NativeFoliageNoise {
                scale: n.scale,
                speed: n.speed,
                strength: n.strength,
                falloff: n.falloff,
            }),
            use_env_wind: *use_env_wind,
        },
    }
}

pub(super) fn convert_layer_border(border: &LayerBorder) -> NativeLayerBorder {
    serde_json::to_value(border)
        .and_then(serde_json::from_value)
        .expect("LayerBorder schema matches NativeLayerBorder")
}

pub(super) fn convert_layer_occlusion(occlusion: &LayerOcclusion) -> NativeLayerOcclusion {
    serde_json::to_value(occlusion)
        .and_then(serde_json::from_value)
        .expect("LayerOcclusion schema matches NativeLayerOcclusion")
}

pub(super) fn convert_backdrop(bd: SceneBackdrop) -> NativeBackdrop {
    NativeBackdrop {
        size: bd.size,
        levels: bd.levels,
        intensity: bd.intensity,
        shader: bd.shader,
        yaw: bd.yaw,
    }
}

pub(super) const fn convert_sun_shadow(s: SunShadow) -> NativeSunShadow {
    NativeSunShadow {
        cast_shadows: s.cast_shadows,
        angular_diameter: s.angular_diameter,
    }
}

pub(super) const fn convert_exposure(e: Exposure) -> NativeExposure {
    NativeExposure {
        enabled: e.enabled,
        min: e.min,
        max: e.max,
        speed_up: e.speed_up,
        speed_down: e.speed_down,
        bias_scale: e.bias_scale,
        compensation: e.compensation,
        metering: match e.metering {
            Some(m) => Some(convert_exposure_metering(m)),
            None => None,
        },
    }
}

pub(super) const fn convert_exposure_metering(m: ExposureMetering) -> NativeExposureMetering {
    NativeExposureMetering {
        min_shadow_lum: m.min_shadow_lum,
        max_shadow_lum: m.max_shadow_lum,
        min_highlight_lum: m.min_highlight_lum,
        max_highlight_lum: m.max_highlight_lum,
        exposure_bias_shadows: m.exposure_bias_shadows,
        exposure_bias_highlights: m.exposure_bias_highlights,
    }
}

pub(super) const fn convert_bloom(b: Bloom) -> NativeBloom {
    NativeBloom {
        add_strength: b.add_strength,
        screen_strength: b.screen_strength,
        blur_strength: b.blur_strength,
        threshold: b.threshold,
        threshold_width: b.threshold_width,
        skybox_strength: b.skybox_strength,
        start_value: b.start_value,
        blend_mode: b.blend_mode,
        weights: b.weights,
        tints: b.tints,
    }
}

const fn convert_fog_layer(f: &FogLayer) -> NativeFogLayer {
    NativeFogLayer {
        enabled: f.enabled,
        start: f.start,
        end: f.end,
        max_opacity: f.max_opacity,
        color: f.color,
        height: f.height,
        exponent: f.exponent,
        lod: f.lod,
    }
}

pub(super) fn convert_atmosphere(a: &Atmosphere, fog_backdrop: Option<NativeBackdrop>) -> NativeAtmosphere {
    NativeAtmosphere {
        gradient: a.gradient.as_ref().map(convert_fog_layer),
        cubemap: a.cubemap.as_ref().map(convert_fog_layer),
        fog_backdrop,
    }
}

pub(super) const fn convert_sky_effect_address(a: SkyEffectAddress) -> NativeSkyEffectAddress {
    match a {
        SkyEffectAddress::Repeat => NativeSkyEffectAddress::Repeat,
        SkyEffectAddress::Mirror => NativeSkyEffectAddress::Mirror,
        SkyEffectAddress::Clamp => NativeSkyEffectAddress::Clamp,
    }
}

pub(super) const fn convert_sky_effect_blend(b: SkyEffectBlend) -> NativeSkyEffectBlend {
    match b {
        SkyEffectBlend::Translucent => NativeSkyEffectBlend::Translucent,
        SkyEffectBlend::Additive => NativeSkyEffectBlend::Additive,
    }
}

pub(super) const fn convert_sky_effect_fade(f: &SkyEffectFade) -> NativeSkyEffectFade {
    NativeSkyEffectFade {
        min: f.min,
        max: f.max,
        falloff: f.falloff,
    }
}

pub(super) const fn convert_sky_effect_feather(f: &SkyEffectFeather) -> NativeSkyEffectFeather {
    NativeSkyEffectFeather {
        distance: f.distance,
        falloff: f.falloff,
    }
}

pub(super) fn convert_ambient(bundle: MapAmbientBundle) -> NativeAmbient {
    NativeAmbient {
        emitters: bundle
            .emitters
            .into_iter()
            .map(|e: MapParticleEmitter| NativeParticleEmitter {
                position: e.position,
                angles: e.angles,
                effect_name: e.effect_name,
                kind: match e.kind {
                    MapParticleKind::Rain => NativeParticleKind::Rain,
                    MapParticleKind::Waterfall => NativeParticleKind::Waterfall,
                    MapParticleKind::Steam => NativeParticleKind::Steam,
                    MapParticleKind::DustMotes => NativeParticleKind::DustMotes,
                    MapParticleKind::DustFog => NativeParticleKind::DustFog,
                    MapParticleKind::PaperDevil => NativeParticleKind::PaperDevil,
                    MapParticleKind::Other => NativeParticleKind::Other,
                },
                bounds: e.bounds,
                scale: e.scale,
                tint: e.tint,
                start_active: e.start_active,
                velocity: e.velocity,
                texture: e.texture,
                snapshot: e.snapshot,
            })
            .collect(),
        ropes: bundle
            .ropes
            .into_iter()
            .map(|r: MapRopeSegment| NativeRopeSegment {
                start: r.start,
                end: r.end,
                slack: r.slack,
                width: r.width,
                radius_scales: r.radius_scales,
                color: r.color,
                node_colors: r.node_colors,
                material: r.material,
                subdivisions: r.subdivisions,
            })
            .collect(),
        wind: bundle.wind.map(|w: MapWind| NativeWind {
            direction: w.direction,
            min_speed: w.min_speed,
            max_speed: w.max_speed,
            gust_interval: w.gust_interval,
            gust_speed: w.gust_speed,
            gust_duration: w.gust_duration,
        }),
    }
}

// ── Material tint baking & cutout mip coverage thresholds ───────────────────────────────

fn linear_to_srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// Applies `material tint * mix(1, linear(instance), model_tint_amount)` per vertex for
/// non-height-blended batches (height blends tint each layer independently from raw instance tints).
pub(super) fn resolve_batch_tints(batch: &MapRenderBatch) -> Vec<[u8; 4]> {
    if matches!(batch.surface.blend.as_deref(), Some(Blend::Height { .. })) {
        return batch.tints.clone();
    }
    let amount = batch.surface.model_tint_amount;
    let table: [[u8; 256]; 3] = batch.surface.tint.map(|material| {
        std::array::from_fn(|byte| {
            #[allow(clippy::cast_precision_loss, reason = "a byte value")]
            let instance = srgb_to_linear(byte as f32 / 255.0);
            let total = material * ((1.0 - amount) + instance * amount);
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the byte range first"
            )]
            let encoded = (linear_to_srgb(total.clamp(0.0, 1.0)) * 255.0).round() as u8;
            encoded
        })
    });
    batch
        .tints
        .iter()
        .map(|&[r, g, b, a]| {
            [
                table[0][usize::from(r)],
                table[1][usize::from(g)],
                table[2][usize::from(b)],
                a,
            ]
        })
        .collect()
}

fn alpha_histogram(encoding: Encoding, mip: &NativeMip) -> Option<[usize; 256]> {
    let mut counts = [0; 256];
    match encoding {
        Encoding::Rgba8 => {
            for pixel in mip.data.as_chunks::<4>().0 {
                counts[usize::from(pixel[3])] += 1;
            }
        }
        Encoding::Bc3 | Encoding::Bc7 => {
            let (width, height) = (mip.width as usize, mip.height as usize);
            let mut decoded = vec![0; width * height];
            match encoding {
                Encoding::Bc3 => {
                    texture2ddecoder::decode_bc3(&mip.data, width, height, &mut decoded)
                }
                _ => texture2ddecoder::decode_bc7(&mip.data, width, height, &mut decoded),
            }
            .ok()?;
            for pixel in decoded {
                counts[usize::from(pixel.to_le_bytes()[3])] += 1;
            }
        }
        _ => return None,
    }
    Some(counts)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "alpha bytes, texel counts and normalized thresholds"
)]
pub(super) fn coverage_cutoffs(texture: &NativeTexture, reference: f32) -> Vec<f32> {
    if texture.mips.len() < 2 || !(0.0..1.0).contains(&reference) {
        return Vec::new();
    }
    let top = &texture.mips[0];
    let Some(base) = alpha_histogram(texture.encoding, top) else {
        return Vec::new();
    };
    let covered = base[(reference * 255.0).ceil() as usize..]
        .iter()
        .sum::<usize>();
    if covered == 0 || covered == top.width as usize * top.height as usize {
        return Vec::new();
    }
    let coverage = covered as f64 / (f64::from(top.width) * f64::from(top.height));
    let mut thresholds = vec![reference];
    for mip in &texture.mips[1..] {
        let Some(histogram) = alpha_histogram(texture.encoding, mip) else {
            return Vec::new();
        };
        let expected = (coverage * f64::from(mip.width) * f64::from(mip.height)).round() as usize;
        let mut kept = 0;
        let mut best = (usize::MAX, f32::INFINITY, reference);
        for (bin, count) in histogram.into_iter().enumerate().rev() {
            kept += count;
            let cutoff = bin as f32 / 255.0;
            if cutoff < reference * 0.45 || cutoff > 0.98 {
                continue;
            }
            let score = (kept.abs_diff(expected), (cutoff - reference).abs(), cutoff);
            if score.0 < best.0 || score.0 == best.0 && score.1 < best.1 {
                best = score;
            }
        }
        thresholds.push(best.2);
    }
    thresholds
}
