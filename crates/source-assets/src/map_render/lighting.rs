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
use std::fmt::Write as _;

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
    read_vtex_level,
};

/// Larger lightmap levels are not shipped.
const MAX_LIGHTMAP_EDGE: u32 = 4096;
/// The only lightmap layout that is read: version, then game version.
const LIGHTMAP_VERSION: (i64, i64) = (8, 2);
const BASE_POSTPROCESS: &str = "lighting/postprocessing/basepostprocess.vpost";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum BakedLocalLightKind {
    Barn,
    Omni,
    Rect,
    Spot,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BakedLocalLightShape {
    /// Full dimensions at the luminaire, in Source units.
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// Reciprocal near-plane distance. Zero gives parallel projection.
    pub(crate) inverse_near: f32,
    pub(crate) shear: [f32; 2],
    pub(crate) soft_x: f32,
    pub(crate) soft_y: f32,
    pub(crate) skirt: f32,
    pub(crate) skirt_near: f32,
    pub(crate) roundness: f32,
    /// Cone half-angles in degrees.
    pub(crate) inner_angle: f32,
    pub(crate) outer_angle: f32,
    pub(crate) angle_segment_half_length: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BakedLocalLight {
    pub(crate) kind: BakedLocalLightKind,
    pub(crate) position: [f32; 3],
    pub(crate) direction: [f32; 3],
    /// The projection's horizontal axis, i.e. up × forward as in VRF.
    pub(crate) right: [f32; 3],
    pub(crate) up: [f32; 3],
    /// Linear Source 2 colour with intensity and brightness scale applied.
    /// Modern light intensities are specified 100 Source units from the luminaire.
    pub(crate) color: [f32; 3],
    pub(crate) lumens: Option<f32>,
    pub(crate) range: f32,
    /// Constant, linear and quadratic terms for legacy spots.
    pub(crate) falloff: [f32; 3],
    pub(crate) shape_size: BakedLocalLightShape,
    pub(crate) baked_shadow_index: Option<u8>,
    pub(crate) min_roughness: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) distance_fade: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) priority: Option<i32>,
    pub(crate) render_diffuse: bool,
    pub(crate) render_specular: bool,
    /// Rows of the world-to-illumination-box transform, with translation in W.
    pub(crate) illumination: Option<[[f32; 4]; 3]>,
    pub(crate) cookie: Option<String>,
}

pub(super) fn baked_local_lights(entities: &[Entity]) -> Vec<BakedLocalLight> {
    entities.iter().filter_map(baked_local_light).collect()
}

const COOKIE_EDGE: usize = 32;

fn resolve_light_cookies(
    source: &mut impl AssetSource,
    lights: &mut [BakedLocalLight],
) -> Result<()> {
    let mut cookies = BTreeMap::new();
    for light in lights {
        let Some(path) = &mut light.cookie else {
            continue;
        };
        if !matches!(
            light.kind,
            BakedLocalLightKind::Barn | BakedLocalLightKind::Rect
        ) {
            continue;
        }
        let cookie = match cookies.entry(path.clone()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let cookie =
                    match compiled(source, path).and_then(|bytes| cookie_texels(path, &bytes)) {
                        Ok(cookie) => Some(cookie),
                        Err(error) if error.is_package_fault() => return Err(error),
                        Err(_) => None,
                    };
                entry.insert(cookie)
            }
        };
        if let Some(cookie) = cookie {
            path.clone_from(cookie);
        }
    }
    Ok(())
}

fn cookie_texels(path: &str, bytes: &[u8]) -> Result<String> {
    let level = read_vtex_level(
        bytes,
        u32::try_from(COOKIE_EDGE).expect("cookie edge fits u32"),
    )?;
    let (width, height) = (level.width as usize, level.height as usize);
    if width.max(height) > 1024 {
        return Err(unusable("light cookie has no usable mip"));
    }
    let mut pixels = Vec::new();
    match level.format {
        1 | 2 | 20 => {
            pixels.resize(width * height, 0);
            let decoded = match level.format {
                1 => texture2ddecoder::decode_bc1(&level.data, width, height, &mut pixels),
                2 => texture2ddecoder::decode_bc3(&level.data, width, height, &mut pixels),
                _ => texture2ddecoder::decode_bc7(&level.data, width, height, &mut pixels),
            };
            decoded.map_err(|message| SourceAssetError::TextureDecompression(message.into()))?;
        }
        3 | 4 | 28 => {}
        format => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(format)),
    }

    // Preserve the resource path in the existing v12 string, with bounded
    // inline RGB texels so the replay never needs access to the game install.
    let mut cookie = format!("{path}#rgb32=");
    for y in 0..COOKIE_EDGE {
        let top = y * height / COOKIE_EDGE;
        let bottom = ((y + 1) * height / COOKIE_EDGE).max(top + 1);
        for x in 0..COOKIE_EDGE {
            let left = x * width / COOKIE_EDGE;
            let right = ((x + 1) * width / COOKIE_EDGE).max(left + 1);
            let mut sum = [0; 3];
            for row in top..bottom {
                for column in left..right {
                    let at = row * width + column;
                    let rgb = match level.format {
                        3 => [level.data[at]; 3],
                        4 => [
                            level.data[at * 4],
                            level.data[at * 4 + 1],
                            level.data[at * 4 + 2],
                        ],
                        28 => [
                            level.data[at * 4 + 2],
                            level.data[at * 4 + 1],
                            level.data[at * 4],
                        ],
                        _ => {
                            let [b, g, r, _] = pixels[at].to_le_bytes();
                            [r, g, b]
                        }
                    };
                    for (total, value) in sum.iter_mut().zip(rgb) {
                        *total += usize::from(value);
                    }
                }
            }
            let count = (bottom - top) * (right - left);
            let [r, g, b] = sum.map(|value| (value + count / 2) / count);
            write!(cookie, "{r:02x}{g:02x}{b:02x}").expect("writing to a string succeeds");
        }
    }
    Ok(cookie)
}

fn baked_local_light(entity: &Entity) -> Option<BakedLocalLight> {
    use BakedLocalLightKind::{Barn, Omni, Rect, Spot};
    let kind = match entity.class() {
        "light_barn" => Barn,
        "light_omni2" => Omni,
        "light_rect" => Rect,
        "light_spot" => Spot,
        _ => return None,
    };
    let baked_shadow_index = match entity.number("directlight") {
        // Dynamic lights have no baked visibility channel. This pass uses the
        // unshadowed path when no dynamic local shadow map is available.
        Some(2.0) => None,
        Some(3.0) => entity.local_shadow_index(),
        None => Some(entity.local_shadow_index()?),
        _ => return None,
    };
    if entity.has("enabled") && !entity.flag("enabled") {
        return None;
    }
    let position = entity.vector("origin")?;
    let [direction, right, up] = basis(entity.vector("angles").unwrap_or([0.0; 3]));
    let range = entity.scalar("range", 512.0);
    let size = entity.vector::<3>("size_params").unwrap_or([0.0; 3]);
    if range <= 0.0 || (kind == Barn && (size[0] <= 0.0 || size[1] <= 0.0)) {
        return None;
    }
    let (inner_angle, outer_angle) = match kind {
        Omni => (
            entity.scalar("inner_angle", 0.0),
            entity.scalar("outer_angle", 180.0),
        ),
        Rect => (0.0, 90.0),
        _ => (
            entity.scalar("innerconeangle", 0.0),
            entity.scalar("outerconeangle", 45.0),
        ),
    };
    let authored_color = if kind != Spot && entity.flag("colormode") {
        temperature_rgb(entity.scalar("colortemperature", 6600.0))
    } else {
        entity
            .vector::<3>("color")
            .unwrap_or([255.0; 3])
            .map(|channel| (channel / 255.0).clamp(0.0, 1.0))
    };
    let mut falloff = [0.0; 3];
    let brightness = if kind == Spot {
        falloff = ["attenuation0", "attenuation1", "attenuation2"].map(|key| {
            let value = entity.scalar(key, 0.0);
            if value < 0.001 { 0.0 } else { value }
        });
        if falloff.iter().all(|&term| term <= 0.0) {
            falloff[0] = 1.0;
        }
        let [constant, linear, quadratic] = falloff;
        entity.scalar("brightness", 1.0) * (constant + 100.0 * linear + 10_000.0 * quadratic)
    } else {
        // The exported lumens/candelas are editor metadata. Engine brightness
        // is the exposure value, including values below zero stops.
        entity.scalar("brightness", 0.0).exp2()
    } * entity.scalar("brightnessscale", 1.0);
    let color = authored_color.map(|channel| srgb_to_linear(channel) * brightness);
    if brightness <= 0.0 || !color.iter().all(|value| value.is_finite()) {
        return None;
    }
    let shape = entity.scalar("shape", 0.0);
    let shape_size = BakedLocalLightShape {
        width: 2.0 * size[0].max(0.0),
        height: 2.0 * size[1].max(0.0),
        inverse_near: size[2].max(0.0),
        shear: entity.vector("shear").unwrap_or([0.0; 2]),
        soft_x: entity.scalar("soft_x", 0.25).clamp(0.0, 1.0),
        soft_y: entity.scalar("soft_y", 0.25).clamp(0.0, 1.0),
        skirt: entity.scalar("skirt", 0.1).clamp(0.0, 1.0),
        skirt_near: entity.scalar("skirt_near", 0.05).clamp(0.0, 1.0),
        roundness: if shape > 0.0 {
            shape.min(1.0) * 0.875 + 0.125
        } else {
            0.0
        },
        inner_angle: inner_angle.clamp(0.0, 180.0),
        outer_angle: outer_angle.clamp(0.0, 180.0),
        angle_segment_half_length: if kind == Omni {
            match shape {
                1.0 | 2.0 => size[1].max(0.0),
                0.0 => entity.scalar("luminaire_size", 0.0).max(0.0),
                _ => 0.0,
            }
        } else {
            0.0
        },
    };
    let cookie = entity.path("lightcookie");
    let fade_end = entity.scalar("fademaxdist", 0.0);
    let fade_start = entity.scalar("fademindist", 0.0);
    let distance_fade = (fade_end > 0.0).then(|| {
        let start = if fade_start < 0.0 {
            fade_end + fade_start
        } else {
            fade_start
        };
        [start.clamp(0.0, fade_end), fade_end]
    });
    #[allow(
        clippy::cast_possible_truncation,
        reason = "priority is an authored integer"
    )]
    let priority = entity.number("priority").map(|value| value as i32);
    Some(BakedLocalLight {
        kind,
        position,
        direction,
        right,
        up,
        color,
        lumens: entity
            .has("brightness_lumens")
            .then(|| entity.scalar("brightness_lumens", 0.0)),
        range,
        falloff,
        shape_size,
        baked_shadow_index,
        min_roughness: entity.scalar("minroughness", 0.0).clamp(0.0, 1.0),
        distance_fade,
        priority,
        render_diffuse: !entity.has("renderdiffuse") || entity.flag("renderdiffuse"),
        render_specular: matches!(entity.number("renderspecular"), None | Some(1.0)),
        illumination: illumination_box(entity),
        cookie: (!cookie.is_empty()).then_some(cookie),
    })
}

fn illumination_box(entity: &Entity) -> Option<[[f32; 4]; 3]> {
    if !entity.flag("precomputedfieldsvalid") {
        return None;
    }
    let center = entity.vector::<3>("precomputedobborigin")?;
    let extent = entity.vector::<3>("precomputedobbextent")?;
    if extent.iter().any(|&value| value <= 0.0) {
        return None;
    }
    let axes = basis(entity.vector("precomputedobbangles")?);
    Some(std::array::from_fn(|index| {
        let [x, y, z] = axes[index].map(|axis| axis * 0.999 / extent[index]);
        [x, y, z, -(center[0] * x + center[1] * y + center[2] * z)]
    }))
}

fn temperature_rgb(kelvin: f32) -> [f32; 3] {
    let t = kelvin / 100.0;
    let [r, g, b] = if t > 66.0 {
        [
            329.698_73 * (t - 60.0).powf(-0.133_204_76),
            288.122_16 * (t - 60.0).powf(-0.075_514_846),
            255.0,
        ]
    } else {
        [
            255.0,
            99.470_8 * t.max(f32::MIN_POSITIVE).ln() - 161.119_57,
            138.517_73 * (t - 10.0).max(f32::MIN_POSITIVE).ln() - 305.044_8,
        ]
    };
    [r, g, b].map(|channel| channel.clamp(0.0, 255.0) / 255.0)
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
        },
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
    // Scales the clamped target, as VRF's PostProcessRenderer does.
    let compensation = volume
        .number("exposurecompensation")
        .map(|value| value.exp2() as f32)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0);
    Exposure {
        enabled,
        min: min.min(max),
        max: min.max(max),
        speed_up: rate("exposurespeedup", 1.0),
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
fn exposure_metering(params: &Kv3Value) -> Option<crate::map_scene::ExposureMetering> {
    use crate::map_scene::ExposureMetering;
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

/// The sun-only projection used by the current scene format.
/// The world's irradiance and native per-light shadow channels.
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
    let irradiance = lightmap_texture(source, names, "irradiance.vtex")?;
    if irradiance.format != VtexBlockFormat::Bc6h {
        return Err(unusable("irradiance lightmap is not BC6H"));
    }
    let direct_shadows = read_direct_shadow_atlas(lightmap_texture(
        source,
        names,
        "direct_light_shadows.vtex",
    )?)?;
    let (shadow, shadow_mask) = shadows(direct_shadows, channel)?;
    let uv_scale = info.field("m_vLightmapUvScale")?.vector::<2>()?;
    Ok(Lightmap {
        irradiance: image(Encoding::Bc6h, irradiance),
        directional: None,
        shadow,
        shadow_mask,
        uv_scale: uv_scale.map(|scale| if scale > 0.0 { scale } else { 1.0 }),
    })
}

fn lightmap_texture(
    source: &mut impl AssetSource,
    names: &[Kv3Value],
    file: &str,
) -> Result<VtexBlocks> {
    let name = names
        .iter()
        .filter_map(|name| name.string().ok())
        .find(|name| name.rsplit(['/', '\\']).next() == Some(file))
        .ok_or_else(|| unusable(format!("the world names no {file}")))?
        .replace('\\', "/");
    source
        .lightmap(&name, MAX_LIGHTMAP_EDGE)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
}

/// The scene-resolution mip, in native compressed blocks. The channel order
/// stays R for BC4, RG for BC5, and RGBA for BC7. Each channel stores occlusion.
pub(super) fn read_direct_shadow_atlas(blocks: VtexBlocks) -> Result<VtexBlocks> {
    if blocks.format == VtexBlockFormat::Bc6h {
        return Err(unusable("shadow lightmap holds colour"));
    }
    Ok(blocks)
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

/// Keep the native occlusion atlas and select the sun's authored component.
fn shadows(blocks: VtexBlocks, channel: Option<usize>) -> Result<(LightmapImage, [f32; 4])> {
    let (encoding, stored) = match blocks.format {
        VtexBlockFormat::Bc4 => (Encoding::Bc4, 1),
        VtexBlockFormat::Bc5 => (Encoding::Bc5, 2),
        VtexBlockFormat::Bc7 => (Encoding::Bc7, 4),
        VtexBlockFormat::Bc6h => return Err(unusable("shadow lightmap holds colour")),
    };
    let mut mask = [0.0; 4];
    if let Some(channel) = channel {
        if channel >= stored {
            return Err(unusable(format!(
                "shadow lightmap lacks the sun's channel {channel}"
            )));
        }
        mask[channel] = 1.0;
    }
    Ok((image(encoding, blocks), mask))
}

#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
mod baked_local_light_tests {
    use super::*;
    use crate::{Cs2AssetStore, VpkArchive, map_render::MapRenderReport};

    fn light_with(kind: &str, fields: &[(&str, Kv3Value)]) -> Entity {
        let mut values = BTreeMap::from([
            ("classname".to_owned(), Kv3Value::String(kind.to_owned())),
            ("origin".to_owned(), Kv3Value::String("0 0 0".to_owned())),
            (
                "size_params".to_owned(),
                Kv3Value::String("4 8 0.5".to_owned()),
            ),
        ]);
        values.extend(
            fields
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone())),
        );
        Entity::new(&values)
    }

    #[test]
    fn only_dynamic_and_stationary_lights_add_a_direct_term() {
        use Kv3Value::{Bool, Float, Integer, String as Text};
        let entities = [
            light_with("light_barn", &[("directlight", Integer(1))]),
            light_with(
                "light_barn",
                &[
                    ("directlight", Integer(1)),
                    ("bakedshadowindex", Integer(1)),
                ],
            ),
            light_with(
                "light_barn",
                &[
                    ("directlight", Integer(2)),
                    ("bakedshadowindex", Integer(1)),
                    ("fademindist", Integer(-250)),
                    ("fademaxdist", Integer(1250)),
                    ("priority", Integer(-1)),
                ],
            ),
            light_with("light_barn", &[("bakedshadowindex", Float(1.25))]),
            light_with("light_barn", &[("bakedshadowindex", Integer(0))]),
            light_with(
                "light_barn",
                &[
                    ("directlight", Integer(0)),
                    ("bakedshadowindex", Integer(1)),
                ],
            ),
            light_with(
                "light_barn",
                &[("directlight", Integer(3)), ("enabled", Bool(false))],
            ),
            light_with("light_barn", &[("BakedShadowIndex", Text("2".to_owned()))]),
            light_with(
                "light_omni2",
                &[
                    ("directlight", Integer(3)),
                    ("bakedshadowindex", Integer(1)),
                ],
            ),
            light_with("light_rect", &[("directlight", Integer(3))]),
            light_with("light_spot", &[("bakelightindex", Integer(3))]),
        ];
        let extracted = baked_local_lights(&entities);
        assert_eq!(
            extracted
                .iter()
                .map(|light| (light.kind, light.baked_shadow_index))
                .collect::<Vec<_>>(),
            [
                (BakedLocalLightKind::Barn, None),
                (BakedLocalLightKind::Barn, Some(2)),
                (BakedLocalLightKind::Omni, Some(1)),
                (BakedLocalLightKind::Rect, None),
                (BakedLocalLightKind::Spot, Some(3)),
            ]
        );
        assert_eq!(extracted[0].distance_fade, Some([1000.0, 1250.0]));
        assert_eq!(extracted[0].priority, Some(-1));
    }

    #[test]
    fn extracts_hdr_exposure_geometry_and_kelvin_mode() {
        use Kv3Value::{Float, Integer, String as Text};
        let entity = light_with(
            "light_barn",
            &[
                ("directlight", Integer(3)),
                ("brightness", Float(-1.0)),
                ("brightnessscale", Float(0.5)),
                ("brightness_lumens", Integer(1875)),
                ("color", Text("255 0 0".to_owned())),
                ("colormode", Integer(1)),
                ("colortemperature", Integer(25000)),
                ("angles", Text("0 90 0".to_owned())),
                ("shear", Text("3 -4".to_owned())),
            ],
        );
        let light = baked_local_light(&entity).unwrap();
        assert!((light.color[2] - 0.25).abs() < 1e-6);
        assert!(light.color[0] < light.color[1] && light.color[1] < light.color[2]);
        assert_eq!(light.lumens, Some(1875.0));
        assert_eq!(light.shape_size.width, 8.0);
        assert_eq!(light.shape_size.height, 16.0);
        assert_eq!(light.shape_size.inverse_near, 0.5);
        assert_eq!(light.shape_size.shear, [3.0, -4.0]);
        assert!((light.direction[1] - 1.0).abs() < 1e-6);
        assert!((light.right[0] + 1.0).abs() < 1e-6);
        assert_eq!(light.up, [0.0, 0.0, 1.0]);
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn installed_baked_local_lights_and_shadow_channels() {
        use VtexBlockFormat::{Bc4, Bc5, Bc7};
        use texture2ddecoder::{decode_bc4_block, decode_bc5_block, decode_bc7_block};

        type DecodeBlock = fn(&[u8], &mut [u32]);
        let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
        for (map, format, expected_barn, expected_omni, expected_unshadowed_barn) in [
            ("de_train", Bc7, [16, 14, 4], [0; 3], 0),
            ("de_nuke", Bc7, [7, 4, 3], [0; 3], 1),
            ("de_overpass", Bc7, [6, 4, 2], [5, 3, 0], 0),
            ("de_inferno", Bc5, [5, 0, 0], [1, 0, 0], 0),
            ("de_ancient", Bc7, [5, 1, 0], [0; 3], 0),
            ("de_anubis", Bc5, [1, 0, 0], [0; 3], 0),
            ("de_mirage", Bc4, [0; 3], [0; 3], 0),
            ("de_dust2", Bc7, [1, 1, 0], [0; 3], 0),
        ] {
            let package = VpkArchive::open(store.map_package_path(map).unwrap()).unwrap();
            let mut source = super::super::Packages(&[&package]);
            let world = source
                .data(&format!("maps/{map}/world.vwrld"))
                .unwrap()
                .unwrap();
            let mut report = MapRenderReport::default();
            let entities = super::super::entities::read(&mut source, &world, &mut report).unwrap();
            let lights = baked_local_lights(&entities);
            let mut barn = [0; 3];
            let mut omni = [0; 3];
            let mut unshadowed_barn = 0;
            for light in &lights {
                match light.baked_shadow_index {
                    Some(index) => {
                        let slot = usize::from(index - 1);
                        match light.kind {
                            BakedLocalLightKind::Barn => barn[slot] += 1,
                            BakedLocalLightKind::Omni => omni[slot] += 1,
                            other => panic!("{map}: unexpected {other:?}"),
                        }
                    }
                    None => match light.kind {
                        BakedLocalLightKind::Barn => unshadowed_barn += 1,
                        other => panic!("{map}: unexpected unshadowed {other:?}"),
                    },
                }
                assert!(light.illumination.is_some(), "{map}: missing baked bounds");
            }
            assert_eq!(
                (barn, omni, unshadowed_barn),
                (expected_barn, expected_omni, expected_unshadowed_barn),
                "{map}"
            );
            assert_eq!(probe_sun_channel(&entities), Some(0), "{map}");

            let atlas = read_direct_shadow_atlas(
                source
                    .lightmap(
                        &format!("maps/{map}/lightmaps/direct_light_shadows.vtex"),
                        MAX_LIGHTMAP_EDGE,
                    )
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(atlas.format, format, "{map}");
            assert_eq!(
                (atlas.width, atlas.height, atlas.depth),
                (4096, 4096, 1),
                "{map}"
            );
            let (channels, stride, decode): (_, _, DecodeBlock) = match format {
                Bc4 => (1, 8, decode_bc4_block),
                Bc5 => (2, 16, decode_bc5_block),
                Bc7 => (4, 16, decode_bc7_block),
                VtexBlockFormat::Bc6h => unreachable!(),
            };
            let mut texels = [0; 16];
            let mut ranges = [(u8::MAX, 0); 4];
            for block in atlas.data.chunks_exact(stride) {
                decode(block, &mut texels);
                for pixel in texels {
                    let [b, g, r, a] = pixel.to_le_bytes();
                    for ((min, max), value) in ranges[..channels].iter_mut().zip([r, g, b, a]) {
                        *min = (*min).min(value);
                        *max = (*max).max(value);
                    }
                }
            }
            for slot in 1..4 {
                if barn[slot - 1] + omni[slot - 1] > 0 {
                    assert!(
                        slot < channels && ranges[slot].0 < ranges[slot].1,
                        "{map} slot {slot}"
                    );
                }
            }
            if map == "de_train" {
                assert!(ranges[0].0 > 230, "{ranges:?}");
            }
            eprintln!(
                "{map}: {} local lights, G/B/A barn {barn:?}, omni {omni:?}, {format:?} {:?}",
                lights.len(),
                &ranges[..channels]
            );
        }
    }
}
