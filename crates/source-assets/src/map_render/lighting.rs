//! The baked lighting of a map: its sun, its tone mapping and its lightmap
//! textures. [`probes`](super::probes) lights whatever has no lightmap.
//!
//! Follows `ValveResourceFormat` `World.cs`, `WorldLightingInfo.cs`,
//! `SceneLight.cs`, `ScenePostProcessVolume.cs` and
//! `post_processing.frag.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Stationary local lights follow VRF `SceneLight.cs` and
//! `lighting_barn.slang`, revision 6cb4c32582ba9726d1c1ed9ae554b45001312064 (MIT).
use std::collections::BTreeMap;

use super::{
    AssetSource, LightingFallback, LightingReport, baked_texture,
    entities::Entity,
    items,
    probes::Probes,
    reflections,
};
use crate::{
    Kv3Value, Result, SourceAssetError,
    map_scene::{Atmosphere, Exposure, FogLayer, Lighting, LightmapImage, Tonemap},
    material::srgb_to_linear,
};

mod lightmap;
mod local_lights;
mod post_process;
mod post_volumes;

#[cfg(test)]
mod baked_local_light_tests;
#[cfg(test)]
pub(super) mod tests;

pub(crate) use local_lights::{BakedLocalLight, BakedLocalLightKind, BakedLocalLightShape};

#[cfg(test)]
use lightmap::{MAX_LIGHTMAP_EDGE, read_direct_shadow_atlas};
use lightmap::{directional, lightmap};
#[cfg(test)]
use local_lights::baked_local_light;
pub(super) use local_lights::baked_local_lights;
use local_lights::resolve_light_cookies;
#[cfg(test)]
use post_process::{BASE_POSTPROCESS, curve, exposure};
use post_process::{bloom, color_correction, master_post, tonemap};
#[cfg(test)]
use post_volumes::{effects, volume};

/// A map's lighting and the probes to bake the rest of its light from.
pub(super) struct MapLight {
    pub(super) lighting: Lighting<LightmapImage, Vec<u8>>,
    pub(super) probes: Probes,
    pub(super) baked_local_lights: Vec<BakedLocalLight>,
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
            tonemap(&data, f64::from(exposure.fixed())),
            LightingFallback::Tonemap,
            fallbacks,
        )?
        .unwrap_or_else(|| (Tonemap::linear(exposure.fixed()), 1.0));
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
        wet_weather: entities
            .iter()
            .find(|entity| entity.class() == "info_map_parameters")
            .map(|entity| crate::material::WetWeather {
                coverage: entity.scalar("envwetnesscoverage", 1.0),
                drying: entity.scalar("envwetnessdryingamount", 0.0),
                rain: entity.scalar("envrainstrength", 1.0),
                ripples: entity.scalar("envpuddleripplestrength", 1.0),
                direction: entity.scalar("envpuddlerippledirection", 0.0),
            }),
        lightmap,
        post_volumes: post_volumes::post_volumes(source, entities),
        ..Lighting::default()
    };
    if let Some(sun) = sun {
        lighting.sun_direction = sun.direction;
        lighting.sun_color = sun.color;
        lighting.sun_shadow = Some(sun.shadow);
    }
    let mut baked_local_lights = baked_local_lights(entities);
    resolve_light_cookies(source, &mut baked_local_lights)?;
    Ok(MapLight {
        lighting,
        probes,
        baked_local_lights,
    })
}

fn atmosphere(entities: &[Entity]) -> Atmosphere {
    Atmosphere {
        gradient: fog_entity(entities, "env_gradient_fog", false).map(|(_, layer)| layer),
        cubemap: fog_entity(entities, "env_cubemap_fog", true).map(|(_, layer)| layer),
    }
}

pub(super) fn fog_entity<'a>(
    entities: &'a [Entity],
    class: &str,
    cube: bool,
) -> Option<(&'a Entity, FogLayer)> {
    let mut layers = entities
        .iter()
        .filter(|entity| entity.class() == class)
        .filter_map(|entity| fog(entity, cube).map(|layer| (entity, layer)));
    let last = layers.next_back()?;
    if last.1.enabled {
        Some(last)
    } else {
        layers.rfind(|(_, layer)| layer.enabled).or(Some(last))
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "entity fog values are authored in single precision"
)]
#[expect(
    clippy::float_cmp,
    reason = "only coincident heights make this fog interval degenerate"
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
        // This coefficient acts on the distance/height amount before opacity.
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
    shadow: crate::map_scene::SunShadow,
}

pub(super) fn probe_sun_channel(entities: &[Entity]) -> Option<usize> {
    sun(entities).and_then(|sun| sun.channel)
}

fn sun(entities: &[Entity]) -> Option<Sun> {
    let light = entities.iter().find(|entity| {
        entity.class() == "light_environment" && (!entity.has("enabled") || entity.flag("enabled"))
    })?;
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
    let cast_shadows = !light.has("castshadows") || light.flag("castshadows");
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be one of four channels"
    )]
    let channel = channel
        .filter(|channel| cast_shadows && (0.0..4.0).contains(channel))
        .map(|channel| channel as usize);
    Some(Sun {
        direction: forward.map(|axis| -axis),
        color,
        channel,
        shadow: crate::map_scene::SunShadow {
            cast_shadows,
            angular_diameter: light.scalar("angulardiameter", 0.53).clamp(0.0, 179.0),
            // scenesystem.dll RVA 0x1afadc floors the light's minroughness at the
            // value from 0x5ffecc before writing the per-view sun direction's W lane.
            min_roughness: light.scalar("minroughness", 0.0).max(0.04),
        },
    })
}
