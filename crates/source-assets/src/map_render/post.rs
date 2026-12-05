//! How the map's light is shown: the eye adaptation, tone curve, bloom,
//! vignette and colour correction of its master post processing volume.
//!
//! Follows `ValveResourceFormat` `ScenePostProcessVolume.cs`,
//! `PostProcessing.cs`, `PostProcessingVolume.cs`, `WorldPostProcessInfo.cs`,
//! `PostProcessRenderer.cs`, `BloomRenderer.cs` and
//! `post_processing.frag.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Not applied: `env_tonemap_controller`, volumes other than the master, and
//! the `m_flComputeBloom*` and `m_flSkyboxBloomStrength` parameters, which
//! VRF reads but does not draw.
use std::collections::BTreeMap;

use super::{
    AssetSource,
    entities::Entity,
    invalid,
    lighting::{LightingFallback, recover},
};
use crate::{
    Kv3Value, Result, SourceAssetError,
    map_scene::{Bloom, ColorLut, Exposure, Post, Tonemap, Vignette},
};

/// The post processing of the map's master volume. The parts it lacks are left
/// out; VRF's default curve stands in for a missing one, and what cannot be
/// read is noted in `fallbacks`. Only a package fault fails.
pub(super) fn post(
    source: &mut impl AssetSource,
    entities: &[Entity],
    fallbacks: &mut BTreeMap<LightingFallback, String>,
) -> Result<Post<ColorLut>> {
    let Some(volume) = entities.iter().find(|entity| {
        entity.class() == "post_processing_volume"
            && entity.flag("master")
            && !entity.flag("startdisabled")
    }) else {
        fallbacks.insert(
            LightingFallback::Tonemap,
            "no master post_processing_volume".to_owned(),
        );
        return Ok(Post::default());
    };
    let exposed = Post {
        exposure: exposure(volume),
        ..Post::default()
    };
    let name = volume.path("postprocessing");
    let data = source
        .data(&name)
        .and_then(|data| data.ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c"))));
    let Some(data) = recover(data, LightingFallback::Tonemap, fallbacks)? else {
        return Ok(exposed);
    };
    let curve = flag(&data, "m_bHasTonemapParams", false).and_then(|has| {
        has.then(|| data.field("m_toneMapParams").and_then(curve))
            .transpose()
    });
    let tonemap = match recover(curve, LightingFallback::Tonemap, fallbacks)? {
        Some(Some(curve)) => Some(curve),
        Some(None) => {
            fallbacks.insert(
                LightingFallback::Tonemap,
                format!("{name} has no tone mapping"),
            );
            None
        }
        None => None,
    };
    let bloom = recover(bloom(&data), LightingFallback::Bloom, fallbacks)?.flatten();
    let vignette = recover(vignette(&data), LightingFallback::Vignette, fallbacks)?.flatten();
    let color_correction = recover(
        color_correction(&data),
        LightingFallback::ColorCorrection,
        fallbacks,
    )?
    .flatten();
    Ok(Post {
        tonemap: tonemap.unwrap_or(exposed.tonemap),
        bloom,
        vignette,
        color_correction,
        ..exposed
    })
}

/// A boolean member, `absent` when it is left out.
fn flag(data: &Kv3Value, name: &str, absent: bool) -> Result<bool> {
    data.get(name).map_or(Ok(absent), Kv3Value::boolean)
}

/// The volume's eye adaptation, `None` unless it enables exposure
/// (`ExposureSettings.LoadFromEntity`) or where its numbers multiply out of
/// single precision.
fn exposure(volume: &Entity) -> Option<Exposure> {
    if !volume.flag("enableexposure") {
        return None;
    }
    // A positive linear bound wins, else the log2 one, else VRF's
    // `ExposureSettings` default.
    let bound = |linear: &str, log: &str, default: f64| {
        volume
            .number(linear)
            .filter(|&bound| bound > 0.0)
            .or_else(|| volume.number(log).map(f64::exp2))
            .unwrap_or(default)
    };
    let positive = |value: f64| {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "the exposure is applied in single precision"
        )]
        let narrowed = value as f32;
        (narrowed > 0.0 && narrowed.is_finite()).then_some(narrowed)
    };
    let exposure = Exposure {
        min: positive(bound("minexposure", "minlogexposure", 0.25))?,
        max: positive(bound("maxexposure", "maxlogexposure", 8.0))?,
        compensation: positive(volume.number("exposurecompensation").unwrap_or(0.0).exp2())?,
    };
    // Numbers that each fit can still multiply out of range.
    let brightest = exposure.min.max(exposure.max) * exposure.compensation;
    (brightest * Tonemap::PRE_SCALE)
        .is_finite()
        .then_some(exposure)
}

/// A finite number member.
fn number(params: &Kv3Value, name: &str) -> Result<f64> {
    let value = params.field(name)?.float()?;
    value
        .is_finite()
        .then_some(value)
        .ok_or_else(|| invalid(format!("{name} is not finite")))
}

/// `value` in the single precision the renderer works in.
fn single(value: f64, what: &str) -> Result<f32> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "the post pass works in single precision"
    )]
    let narrowed = value as f32;
    narrowed
        .is_finite()
        .then_some(narrowed)
        .ok_or_else(|| invalid(format!("{what} out of range")))
}

pub(super) fn curve(params: &Kv3Value) -> Result<Tonemap> {
    let stored = |name: &str| single(number(params, name)?, "tone mapping");
    Ok(Tonemap {
        scale: single(
            f64::from(Tonemap::PRE_SCALE) * number(params, "m_flExposureBias")?.exp2(),
            "tone mapping",
        )?,
        shoulder: stored("m_flShoulderStrength")?,
        linear_strength: stored("m_flLinearStrength")?,
        linear_angle: stored("m_flLinearAngle")?,
        toe_strength: stored("m_flToeStrength")?,
        toe_num: stored("m_flToeNum")?,
        toe_den: stored("m_flToeDenom")?,
        white: single(number(params, "m_flWhitePoint")?.exp2(), "tone mapping")?,
    })
}

/// The volume's bloom, `None` where it has none or none that shows.
///
/// CS2 thresholds the exposed scene by `clamp((exposure * luminance -
/// threshold) / width)` (`downsample_bloomthreshold.frag.slang`, mode 1), with
/// the width at least 1e-4 as `BloomRenderer.cs` keeps it. `m_blendMode` is not
/// read: CS2 composites all three strengths at once.
fn bloom(data: &Kv3Value) -> Result<Option<Bloom>> {
    if !flag(data, "m_bHasBloomParams", false)? {
        return Ok(None);
    }
    let params = data.field("m_bloomParams")?;
    let stored = |name: &str| single(number(params, name)?, "bloom");
    let strengths = [
        stored("m_flBloomStrength")?,
        stored("m_flScreenBloomStrength")?,
        stored("m_flBlurBloomStrength")?,
    ];
    if strengths
        .iter()
        .all(|&strength| strength < Bloom::MIN_STRENGTH)
    {
        return Ok(None);
    }
    let weights = params.field("m_flBlurWeight")?.vector::<5>()?;
    let tints = params.field("m_vBlurTint")?.array()?;
    if tints.len() != weights.len() {
        return Err(invalid("m_vBlurTint is not five tints"));
    }
    let mut blur_tints = [[0.0; 3]; 5];
    for ((blur, tint), weight) in blur_tints.iter_mut().zip(tints).zip(weights) {
        *blur = tint.vector::<3>()?.map(|channel| channel * weight);
        if !blur.iter().all(|channel| channel.is_finite()) {
            return Err(invalid("bloom blur weight out of range"));
        }
    }
    Ok(Some(Bloom {
        strengths,
        threshold: stored("m_flBloomThreshold")?,
        threshold_width: single(
            number(params, "m_flBloomThresholdWidth")?.max(1e-4),
            "bloom",
        )?,
        blur_tints,
    }))
}

/// The volume's vignette, `None` where it has none or one that does not
/// darken: VRF draws only a negative strength. The feather is doubled and the
/// roundness turned into the norm's exponent as `PostProcessRenderer.cs` and
/// `VignetteSettings` do.
fn vignette(data: &Kv3Value) -> Result<Option<Vignette>> {
    if !flag(data, "m_bHasVignetteParams", false)? {
        return Ok(None);
    }
    let params = data.field("m_vignetteParams")?;
    let stored = |name: &str| single(number(params, name)?, "vignette");
    let strength = stored("m_flVignetteStrength")?;
    if strength >= 0.0 {
        return Ok(None);
    }
    let center = params.field("m_vCenter")?.vector::<2>()?;
    let tint = params.field("m_vColorTint")?.vector::<3>()?;
    let vignette = Vignette {
        center,
        radius: stored("m_flRadius")?,
        feather: stored("m_flFeather")? * 2.0,
        exponent: 1.0 / (0.125 + 0.375 * stored("m_flRoundness")?),
        scale: 1.0 + strength,
        tint,
    };
    let finite = center.iter().chain(&tint).all(|value| value.is_finite());
    if !(finite
        && vignette.radius > 0.0
        && vignette.feather > 0.0
        && vignette.exponent > 0.0
        && vignette.exponent.is_finite())
    {
        return Err(invalid("vignette shape"));
    }
    Ok(Some(vignette))
}

/// The volume's colour correction table, `None` where it has none. VRF takes a
/// resource that does not say as having one.
fn color_correction(data: &Kv3Value) -> Result<Option<ColorLut>> {
    if !flag(data, "m_bHasColorCorrection", true)? {
        return Ok(None);
    }
    let size = u32::try_from(data.field("m_nColorCorrectionVolumeDim")?.integer()?)
        .ok()
        .filter(|size| (2..=ColorLut::MAX_SIZE).contains(size))
        .ok_or_else(|| invalid("colour correction size"))?;
    let texels = data.field("m_colorCorrectionVolumeData")?.blob()?;
    if texels.len() != ColorLut::bytes(size) {
        return Err(invalid(format!(
            "colour correction of {} bytes for {size} a side",
            texels.len()
        )));
    }
    Ok(Some(ColorLut {
        size,
        texels: texels.to_vec(),
    }))
}

#[cfg(test)]
mod real_install;
#[cfg(test)]
mod tests;
