//! The baked lighting of a map: its sun, its tone mapping and its lightmap
//! textures. [`probes`](super::probes) lights whatever has no lightmap.
//!
//! Follows `ValveResourceFormat` `World.cs`, `WorldLightingInfo.cs`,
//! `SceneLight.cs`, `ScenePostProcessVolume.cs` and
//! `post_processing.frag.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Runtime lights are outside the static scene.
use std::collections::BTreeMap;

use super::{
    AssetSource, LightingFallback, LightingReport,
    baked_texture::{BakedTexture, Shape},
    entities::Entity,
    items,
    probes::Probes,
    reflections,
};
use crate::{
    Kv3Value, Result, SourceAssetError, VtexBlockFormat, VtexBlocks,
    map_scene::{
        Atmosphere, Bloom, ColorCorrection, Encoding, Exposure, FogLayer, Lighting, Lightmap,
        LightmapImage, Tonemap,
    },
    material::srgb_to_linear,
    read_vtex_lightmap,
};

/// Larger lightmap levels are not shipped.
const MAX_LIGHTMAP_EDGE: u32 = 4096;
/// The only lightmap layout that is read: version, then game version.
const LIGHTMAP_VERSION: (i64, i64) = (8, 2);

/// A map's lighting and the probes to bake the rest of its light from.
pub(super) struct MapLight {
    pub(super) lighting: Lighting<LightmapImage, Vec<u8>>,
    pub(super) probes: Probes,
}

/// Read the lighting of a map. What is missing or unreadable is noted in
/// `report` and stood in for; only a package fault fails.
pub(super) fn load(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    entities: &[Entity],
    report: &mut LightingReport,
) -> Result<MapLight> {
    let fallbacks = &mut report.fallbacks;
    let sun = sun(entities);
    if sun.is_none() {
        fallbacks.insert(
            LightingFallback::Sun,
            "no usable light_environment".to_owned(),
        );
    }
    let channel = sun.as_ref().and_then(|sun| sun.channel);

    let (tonemap, exposure, bloom, color_correction) = if let Some((data, mut exposure)) = recover(
        master_post(source, entities),
        LightingFallback::Tonemap,
        fallbacks,
    )? {
        let (tonemap, bias_scale) = recover(
            tonemap(&data, f64::from(exposure.min)),
            LightingFallback::Tonemap,
            fallbacks,
        )?
        .unwrap_or_else(|| (Tonemap::linear(exposure.min), 1.0));
        exposure.bias_scale = bias_scale;
        let bloom = recover(bloom(&data), LightingFallback::Bloom, fallbacks)?.flatten();
        let color_correction = recover(
            color_correction(&data),
            LightingFallback::ColorCorrection,
            fallbacks,
        )?
        .flatten();
        (tonemap, exposure, bloom, color_correction)
    } else {
        (Tonemap::linear(1.0), Exposure::default(), None, None)
    };

    let mut lightmap = recover(
        lightmap(source, world, channel),
        LightingFallback::Lightmap,
        fallbacks,
    )?;
    if let Some(lightmap) = &mut lightmap {
        lightmap.directional = recover(
            directional(source, world, &lightmap.irradiance.level),
            LightingFallback::DirectionalLightmap,
            fallbacks,
        )?
        .flatten();
    }
    let local_ibl = recover(
        reflections::load(source, entities),
        LightingFallback::LocalIbl,
        fallbacks,
    )?
    .flatten();

    let probes = Probes::load(source, entities, channel, report)?;

    let mut lighting = Lighting {
        tonemap,
        exposure,
        bloom,
        color_correction,
        local_ibl,
        fog: atmosphere(entities),
        lightmap,
        ..Lighting::default()
    };
    if let Some(sun) = sun {
        lighting.sun_direction = sun.direction;
        lighting.sun_color = sun.color;
    }
    Ok(MapLight { lighting, probes })
}

fn atmosphere(entities: &[Entity]) -> Atmosphere {
    let layer = |class, cube| {
        let mut layers = entities
            .iter()
            .filter(|entity| entity.class() == class)
            .filter_map(|entity| fog(entity, cube));
        let last = layers.next_back()?;
        if last.enabled {
            Some(last)
        } else {
            layers.rfind(|layer| layer.enabled).or(Some(last))
        }
    };
    Atmosphere {
        gradient: layer("env_gradient_fog", false),
        cubemap: layer("env_cubemap_fog", true),
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "entity fog values are authored in single precision"
)]
fn fog(entity: &Entity, cube: bool) -> Option<FogLayer> {
    let scalar = |name| entity.number(name).map(|value| value as f32);
    let (start, end, opacity, exponent, use_height, height_start, height_end, height_exponent) =
        if cube {
            (
                "cubemapfogstartdistance",
                "cubemapfogenddistance",
                "cubemapfogmaxopacity",
                "cubemapfogfalloffexponent",
                "cubemapheightfog",
                "cubemapfogheightstart",
                "cubemapfogheightend",
                "cubemapfogheightexponent",
            )
        } else {
            (
                "fogstart",
                "fogend",
                "fogmaxopacity",
                "fogfalloffexponent",
                "heightfog",
                "fogstartheight",
                "fogendheight",
                "fogverticalexponent",
            )
        };
    let height = (entity.flag(use_height)
        || !entity.has(use_height) && entity.has(height_exponent))
    .then(|| {
        let first = scalar(height_start)?;
        let last = scalar(height_end)
            .or_else(|| cube.then(|| first + scalar("cubemapfogheightwidth").unwrap_or(0.0)))?;
        (last.is_finite() && last != first).then(|| {
            [
                first,
                last,
                scalar(height_exponent).unwrap_or(1.0).max(0.01),
            ]
        })
    })
    .flatten();
    let start = scalar(start).unwrap_or(0.0).max(0.0);
    let end = scalar(end)?.max(start);
    let max_opacity = scalar(opacity).unwrap_or(1.0).clamp(0.0, 1.0);
    let color = entity.vector::<3>("fogcolor").unwrap_or([255.0; 3]);
    let strength = scalar("fogstrength").unwrap_or(1.0);
    Some(FogLayer {
        enabled: !entity.flag("startdisabled")
            && (!entity.has("enabled") || entity.flag("enabled")),
        start,
        end,
        max_opacity,
        color: color.map(|byte| srgb_to_linear((byte / 255.0).clamp(0.0, 1.0)) * strength.max(0.0)),
        height,
        exponent: scalar(exponent).unwrap_or(1.0).max(0.01),
        lod: scalar("cubemapfoglodbiase").unwrap_or(0.0),
    })
}

/// `None`, with the reason noted, for anything but a package fault.
fn recover<T>(
    result: Result<T>,
    what: LightingFallback,
    fallbacks: &mut BTreeMap<LightingFallback, String>,
) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_package_fault() => Err(error),
        Err(error) => {
            fallbacks.insert(what, error.to_string());
            Ok(None)
        }
    }
}

pub(super) fn unusable(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: message.into(),
    }
}

pub(super) fn compiled(source: &mut impl AssetSource, name: &str) -> Result<Vec<u8>> {
    source
        .compiled(name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
}

/// Rows forward, left and up of a Source angle `(pitch, yaw, roll)` in degrees.
pub(super) fn basis([pitch, yaw, roll]: [f32; 3]) -> [[f32; 3]; 3] {
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    [
        [cp * cy, cp * sy, -sp],
        [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, sr * cp],
        [cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp],
    ]
}

#[derive(Debug, PartialEq)]
struct Sun {
    /// Unit, toward the sun.
    direction: [f32; 3],
    /// Linear with the brightness applied.
    color: [f32; 3],
    /// The channel of the shadow textures that holds the sun's shadows.
    channel: Option<usize>,
}

pub(super) fn probe_sun_channel(entities: &[Entity]) -> Option<usize> {
    sun(entities).and_then(|sun| sun.channel)
}

fn sun(entities: &[Entity]) -> Option<Sun> {
    let light = entities
        .iter()
        .find(|entity| entity.class() == "light_environment")?;
    let forward = basis(light.vector("angles")?)[0];
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a light's brightness is authored in single precision"
    )]
    let brightness = (light.number("brightness").unwrap_or(1.0)
        * light.number("brightnessscale").unwrap_or(1.0)) as f32;
    let color = light
        .vector::<3>("color")?
        .map(|byte| srgb_to_linear((byte / 255.0).max(0.0)) * brightness);
    // Numbers that can each be held can still multiply out of range.
    if color.iter().any(|channel| !channel.is_finite()) {
        return None;
    }
    let channel = light
        .number("bakedshadowindex")
        .or_else(|| light.number("bakelightindex"));
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be one of four channels"
    )]
    let channel = channel
        .filter(|channel| (0.0..4.0).contains(channel))
        .map(|channel| channel as usize);
    Some(Sun {
        direction: forward.map(|axis| -axis),
        color,
        channel,
    })
}

/// The curve and adaptation settings of the enabled master post volume.
fn master_post(source: &mut impl AssetSource, entities: &[Entity]) -> Result<(Kv3Value, Exposure)> {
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
    Ok((data, exposure(volume)))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "entity exposure values are authored as f32"
)]
fn exposure(volume: &Entity) -> Exposure {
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
    let min = low.or(high).unwrap_or(if enabled { 0.25 } else { 1.0 });
    let max = high.or(low).unwrap_or(if enabled { 8.0 } else { 1.0 });
    let rate = |key, default| {
        volume
            .number(key)
            .filter(|&value| value >= 0.0)
            .map_or(default, |value| value as f32)
    };
    Exposure {
        enabled,
        min: min.min(max),
        max: min.max(max),
        speed_up: rate("exposurespeedup", 1.0),
        speed_down: rate("exposurespeeddown", 2.0),
        bias_scale: 1.0,
    }
}

fn tonemap(data: &Kv3Value, exposure: f64) -> Result<(Tonemap, f32)> {
    if !data
        .get("m_bHasTonemapParams")
        .map_or(Ok(false), Kv3Value::boolean)?
    {
        return Err(unusable("master VPOST has no tone mapping"));
    }
    curve(data.field("m_toneMapParams")?, exposure)
}

fn curve(params: &Kv3Value, exposure: f64) -> Result<(Tonemap, f32)> {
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
fn color_correction(data: &Kv3Value) -> Result<Option<ColorCorrection<Vec<u8>>>> {
    if !data
        .get("m_bHasColorCorrection")
        .map_or(Ok(true), Kv3Value::boolean)?
    {
        return Ok(None);
    }
    let size = usize::try_from(data.field("m_nColorCorrectionVolumeDim")?.integer()?)
        .map_err(|_| unusable("invalid VPOST color correction dimension"))?;
    let expected = crate::map_scene::lut_bytes(size)
        .filter(|&len| len <= crate::map_scene::MAP_SCENE_MAX_BYTES)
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
fn bloom(data: &Kv3Value) -> Result<Option<Bloom>> {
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
        weights: params.field("m_flBlurWeight")?.vector()?,
        tints,
    };
    if !bloom.valid() {
        return Err(unusable("invalid VPOST bloom parameters"));
    }
    Ok(Some(bloom))
}

/// The world's irradiance and sun shadow lightmaps, their blocks as stored.
fn lightmap(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    channel: Option<usize>,
) -> Result<Lightmap<LightmapImage>> {
    let info = world.field("m_worldLightingInfo")?;
    let version = (
        info.field("m_nLightmapVersionNumber")?.integer()?,
        info.field("m_nLightmapGameVersionNumber")?.integer()?,
    );
    if version != LIGHTMAP_VERSION {
        return Err(unusable(format!(
            "lightmap version {}.{} is not read",
            version.0, version.1
        )));
    }
    let names = items(info, "m_lightMaps")?;
    let mut read = |file: &str| -> Result<VtexBlocks> {
        let name = names
            .iter()
            .filter_map(|name| name.string().ok())
            .find(|name| name.rsplit(['/', '\\']).next() == Some(file))
            .ok_or_else(|| unusable(format!("the world names no {file}")))?;
        read_vtex_lightmap(
            &compiled(source, &name.replace('\\', "/"))?,
            MAX_LIGHTMAP_EDGE,
        )
    };
    let irradiance = read("irradiance.vtex")?;
    if irradiance.format != VtexBlockFormat::Bc6h {
        return Err(unusable("irradiance lightmap is not BC6H"));
    }
    let (shadow, shadow_mask) = shadows(read("direct_light_shadows.vtex")?, channel)?;
    let uv_scale = info.field("m_vLightmapUvScale")?.vector::<2>()?;
    Ok(Lightmap {
        irradiance: image(Encoding::Bc6h, irradiance),
        directional: None,
        shadow,
        shadow_mask,
        // As `World.cs` reads it, a component that is not positive means one.
        uv_scale: uv_scale.map(|scale| if scale > 0.0 { scale } else { 1.0 }),
    })
}

fn directional(
    source: &mut impl AssetSource,
    world: &Kv3Value,
    irradiance: &crate::VtexMip,
) -> Result<Option<LightmapImage>> {
    let maps = items(world.field("m_worldLightingInfo")?, "m_lightMaps")?;
    let Some(name) = maps
        .iter()
        .filter_map(|name| name.string().ok())
        .find(|name| name.rsplit(['/', '\\']).next() == Some("directional_irradiance.vtex"))
    else {
        return Ok(None);
    };
    let bytes = compiled(source, &name.replace('\\', "/"))?;
    let texture = BakedTexture::read(&bytes, Shape::Directional)?;
    let level = (0..texture.levels)
        .find(|&level| {
            u32::from((texture.width >> level).max(1)) == irradiance.width
                && u32::from((texture.height >> level).max(1)) == irradiance.height
        })
        .ok_or_else(|| unusable("directional and irradiance lightmap atlas dimensions differ"))?;
    Ok(Some(LightmapImage {
        encoding: Encoding::Bc1,
        level: crate::VtexMip {
            width: irradiance.width,
            height: irradiance.height,
            data: texture.level(level)?,
        },
    }))
}

fn image(encoding: Encoding, blocks: VtexBlocks) -> LightmapImage {
    LightmapImage {
        encoding,
        level: crate::VtexMip {
            width: blocks.width,
            height: blocks.height,
            data: blocks.data,
        },
    }
}

/// The shadow texture to ship and the weights that pick the sun's channel of
/// it, all zero when the sun has no baked shadows. A two-channel texture ships
/// only the sun's half of each block, which is a one-channel block as it is.
fn shadows(mut blocks: VtexBlocks, channel: Option<usize>) -> Result<(LightmapImage, [f32; 4])> {
    let stored = match blocks.format {
        VtexBlockFormat::Bc4 => 1,
        VtexBlockFormat::Bc5 => 2,
        VtexBlockFormat::Bc7 => 4,
        VtexBlockFormat::Bc6h => return Err(unusable("shadow lightmap holds colour")),
    };
    if let Some(channel) = channel.filter(|&channel| channel >= stored) {
        return Err(unusable(format!(
            "shadow lightmap lacks the sun's channel {channel}"
        )));
    }
    let (encoding, shipped) = match blocks.format {
        VtexBlockFormat::Bc7 => (Encoding::Bc7, channel),
        VtexBlockFormat::Bc5 => {
            let half = channel.unwrap_or(0) * 8;
            blocks.data = blocks
                .data
                .as_chunks::<16>()
                .0
                .iter()
                .flat_map(|block| block[half..half + 8].iter().copied())
                .collect();
            (Encoding::Bc4, channel.map(|_| 0))
        }
        _ => (Encoding::Bc4, channel),
    };
    let mut mask = [0.0; 4];
    if let Some(channel) = shipped {
        mask[channel] = 1.0;
    }
    Ok((image(encoding, blocks), mask))
}

#[cfg(test)]
pub(super) mod tests;
