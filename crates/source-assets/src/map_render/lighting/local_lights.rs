use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{AssetSource, Entity, basis, compiled, unusable};
use crate::{Result, SourceAssetError, material::srgb_to_linear, read_vtex_level};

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
    /// `castshadows == 1`: renders a runtime dynamic shadow map. Shipped CS2 lights author
    /// `castshadows` as `0` (none), `1` (dynamic) or `2` (baked-only, lightmap visibility only),
    /// as text or integer: `de_overpass`/`de_train` stationary (`directlight 3`) barns and omni2s
    /// with `2` carry only a baked shadow index, while every `1` light is a runtime caster.
    #[serde(default)]
    pub(crate) dynamic_shadows: bool,
    /// Authored `shadowmapsize` in texels. Shipped lights default to `-1` (engine default,
    /// `None`); `de_train`/`de_nuke`/`de_dust2`/`de_anubis` barns author 1024, 1536, 2048 and 2560.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) shadow_map_size: Option<u32>,
    pub(crate) render_diffuse: bool,
    pub(crate) render_specular: bool,
    /// Rows of the world-to-illumination-box transform, with translation in W.
    pub(crate) illumination: Option<[[f32; 4]; 3]>,
    pub(crate) cookie: Option<String>,
}

pub(in super::super) fn baked_local_lights(entities: &[Entity]) -> Vec<BakedLocalLight> {
    entities.iter().filter_map(baked_local_light).collect()
}

const COOKIE_EDGE: usize = 32;

pub(super) fn resolve_light_cookies(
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

pub(super) fn baked_local_light(entity: &Entity) -> Option<BakedLocalLight> {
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
    let dynamic_shadows = entity.number("castshadows") == Some(1.0);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "shadowmapsize is an authored positive texel count; -1 means engine default"
    )]
    let shadow_map_size = entity
        .number("shadowmapsize")
        .filter(|&size| size > 0.0)
        .map(|size| size as u32);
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
        dynamic_shadows,
        shadow_map_size,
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
