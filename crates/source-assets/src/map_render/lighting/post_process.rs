use super::{AssetSource, Entity, unusable};
use crate::{
    Kv3Value, Result, SourceAssetError,
    map_scene::{Bloom, ColorCorrection, Exposure, ExposureMetering, Tonemap},
};

pub(super) const BASE_POSTPROCESS: &str = "lighting/postprocessing/basepostprocess.vpost";

/// The curve and adaptation settings of the enabled master post volume.
pub(super) fn master_post(
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Result<(Kv3Value, Exposure)> {
    let volume = entities
        .iter()
        .find(|entity| {
            entity.class() == "post_processing_volume"
                && entity.flag("master")
                && !entity.flag("startdisabled")
        })
        .ok_or_else(|| unusable("no master post_processing_volume"))?;
    let name = volume.path("postprocessing");
    let data = source
        .data(&name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))?;
    let mut exposure = exposure(volume);
    // Stock post processing meters the full HDR luminance histogram. Its
    // tonemap shadow/highlight ramps do not reject samples from that histogram.
    if name != BASE_POSTPROCESS {
        exposure.metering = data.get("m_toneMapParams").and_then(exposure_metering);
    }
    Ok((data, exposure))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "entity exposure values are authored as f32"
)]
pub(super) fn exposure(volume: &Entity) -> Exposure {
    let enabled = volume.flag("enableexposure");
    let bound = |linear, log| {
        volume
            .number(linear)
            .or_else(|| volume.number(log).map(f64::exp2))
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && *value > 0.0)
    };
    let low = bound("minexposure", "minlogexposure");
    let high = bound("maxexposure", "maxlogexposure");
    // scenesystem.dll RVAs 0x18d184–0x18d19c and 0x18d326–0x18d333.
    let min = low.unwrap_or(if enabled { 0.25 } else { 1.0 });
    let max = high.unwrap_or(if enabled { 8.0 } else { 1.0 }).max(min);
    let rate = |key, default| {
        volume
            .number(key)
            .filter(|&value| value >= 0.0)
            .map_or(default, |value| value as f32)
    };
    // Scales the clamped target, as VRF's PostProcessRenderer does.
    let compensation = volume
        .number("exposurecompensation")
        .map(|value| value.exp2() as f32)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0);
    Exposure {
        enabled,
        min,
        max,
        speed_up: rate("exposurespeedup", 0.0),
        speed_down: rate("exposurespeeddown", 2.0),
        bias_scale: 1.0,
        compensation,
        metering: None,
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "VPOST stores single precision parameters"
)]
fn exposure_metering(params: &Kv3Value) -> Option<ExposureMetering> {
    let number = |name| {
        let value = params.get(name)?.float().ok()? as f32;
        value.is_finite().then_some(value)
    };
    let metering = ExposureMetering {
        min_shadow_lum: number("m_flMinShadowLum")?,
        max_shadow_lum: number("m_flMaxShadowLum")?,
        min_highlight_lum: number("m_flMinHighlightLum")?,
        max_highlight_lum: number("m_flMaxHighlightLum")?,
        exposure_bias_shadows: number("m_flExposureBiasShadows").unwrap_or_default(),
        exposure_bias_highlights: number("m_flExposureBiasHighlights").unwrap_or_default(),
    };
    metering.valid().then_some(metering)
}

pub(super) fn tonemap(data: &Kv3Value, exposure: f64) -> Result<(Tonemap, f32)> {
    if !data
        .get("m_bHasTonemapParams")
        .map_or(Ok(false), Kv3Value::boolean)?
    {
        return Err(unusable("master VPOST has no tone mapping"));
    }
    curve(data.field("m_toneMapParams")?, exposure)
}

pub(super) fn curve(params: &Kv3Value, exposure: f64) -> Result<(Tonemap, f32)> {
    let number = |name: &str| -> Result<f64> {
        let value = params.field(name)?.float()?;
        value
            .is_finite()
            .then_some(value)
            .ok_or_else(|| unusable(format!("{name} is not finite")))
    };
    let single = |value: f64| -> Result<f32> {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "the curve is evaluated in single precision"
        )]
        let narrowed = value as f32;
        narrowed
            .is_finite()
            .then_some(narrowed)
            .ok_or_else(|| unusable("tone mapping out of range"))
    };
    let stored = |name: &str| number(name).and_then(single);
    let bias = number("m_flExposureBias")?.exp2();
    let bias_scale = single(bias)?;
    let scale = single(f64::from(Tonemap::PRE_SCALE) * bias * exposure)?;
    if bias_scale <= 0.0 || scale <= 0.0 {
        return Err(unusable("tone mapping exposure out of range"));
    }
    Ok((
        Tonemap {
            scale,
            shoulder: stored("m_flShoulderStrength")?,
            linear_strength: stored("m_flLinearStrength")?,
            linear_angle: stored("m_flLinearAngle")?,
            toe_strength: stored("m_flToeStrength")?,
            toe_num: stored("m_flToeNum")?,
            toe_den: stored("m_flToeDenom")?,
            white: single(number("m_flWhitePoint")?.exp2())?,
        },
        bias_scale,
    ))
}

// PostProcessing.GetColorCorrectionLUT and ScenePostProcessVolume use the
// compiled RGBA8888 bytes directly. The decompiler's .raw export strips alpha.
pub(super) fn color_correction(data: &Kv3Value) -> Result<Option<ColorCorrection<Vec<u8>>>> {
    if !data
        .get("m_bHasColorCorrection")
        .map_or(Ok(true), Kv3Value::boolean)?
    {
        return Ok(None);
    }
    let size = usize::try_from(data.field("m_nColorCorrectionVolumeDim")?.integer()?)
        .map_err(|_| unusable("invalid VPOST color correction dimension"))?;
    let expected = crate::map_scene::lut_bytes(size)
        .filter(|&len| len <= 16 * 1024 * 1024)
        .ok_or_else(|| unusable("oversized VPOST color correction volume"))?;
    let values = data.field("m_colorCorrectionVolumeData")?;
    let bytes = match values {
        Kv3Value::Blob(bytes) if bytes.len() == expected => bytes.clone(),
        Kv3Value::Array(values) if values.len() == expected => values
            .iter()
            .map(|value| {
                u8::try_from(value.integer()?)
                    .map_err(|_| unusable("invalid VPOST color correction byte"))
            })
            .collect::<Result<Vec<_>>>()?,
        _ => return Err(unusable("invalid VPOST color correction byte length")),
    };
    Ok((size != 0).then_some(ColorCorrection { size, data: bytes }))
}

// Ported from ScenePostProcessVolume.cs, BloomSettings.ParseFromKVObject,
// ValveResourceFormat eae48c065659747a133cb01eab331981c9f29894 (MIT).
pub(super) fn bloom(data: &Kv3Value) -> Result<Option<Bloom>> {
    if !data
        .get("m_bHasBloomParams")
        .map_or(Ok(false), Kv3Value::boolean)?
    {
        return Ok(None);
    }
    let params = data.field("m_bloomParams")?;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "GPU uniforms use f32; checked below"
    )]
    let scalar = |key: &str| -> Result<f32> { Ok(params.field(key)?.float()? as f32) };
    let optional_scalar = |key| params.get(key).map(|_| scalar(key)).transpose();
    let blend_mode = params
        .get("m_blendMode")
        .map(|value| match value.string()? {
            "BLOOM_BLEND_ADD" => Ok(0),
            "BLOOM_BLEND_SCREEN" => Ok(1),
            "BLOOM_BLEND_BLUR" => Ok(2),
            _ => Err(unusable("invalid VPOST bloom blend mode")),
        })
        .transpose()?;
    let colors = params.field("m_vBlurTint")?.array()?;
    let mut tints = [[0.0; 3]; 5];
    if colors.len() != tints.len() {
        return Err(unusable("expected five VPOST bloom tints"));
    }
    for (tint, value) in tints.iter_mut().zip(colors) {
        *tint = value.vector()?;
    }
    let bloom = Bloom {
        add_strength: scalar("m_flBloomStrength")?,
        screen_strength: scalar("m_flScreenBloomStrength")?,
        blur_strength: scalar("m_flBlurBloomStrength")?,
        threshold: scalar("m_flBloomThreshold")?,
        threshold_width: scalar("m_flBloomThresholdWidth")?,
        skybox_strength: optional_scalar("m_flSkyboxBloomStrength")?,
        start_value: optional_scalar("m_flBloomStartValue")?,
        blend_mode,
        weights: params.field("m_flBlurWeight")?.vector()?,
        tints,
    };
    if !bloom.valid() {
        return Err(unusable("invalid VPOST bloom parameters"));
    }
    Ok(Some(bloom))
}
