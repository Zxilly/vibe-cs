//! The `csgo_effects.vfx` draws of a 3D skybox. Geometry stays in prefab
//! coordinates for the same camera as the opaque sky. Texture names use the
//! prefab's package search order, with sRGB colour and linear red masks.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::super::{
    Assembler, AssetSource, MapRenderBatch, MapRenderReport, Model, Packages, entities, invalid,
    items, probes, text,
};
use crate::{
    Kv3Value, Result, SourceAssetError, VpkArchive,
    material::{linear_to_srgb, srgb_to_linear},
};

use super::parameter;

/// Authored sky material parameters. The sky shader receives linear gains.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code, reason = "used by the backdrop extraction wiring")]
pub(super) struct BackdropMaterial {
    pub(super) brightness: f32,
    pub(super) render_gain: f32,
    pub(super) rotation: f32,
    pub(super) horizon_offset: f32,
    pub(super) tint: [f32; 3],
}

#[allow(dead_code, reason = "used by the backdrop extraction wiring")]
impl BackdropMaterial {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "sky shader parameters are f32"
    )]
    pub(super) fn read(material: &Kv3Value) -> Result<Self> {
        let scalar = |name| -> Result<f32> {
            Ok(parameter(material, "m_floatParams", "m_flValue", name)?
                .map(Kv3Value::float)
                .transpose()?
                .unwrap_or(0.0) as f32)
        };
        let tint = parameter(material, "m_vectorParams", "m_value", "g_vTint")?
            .map(Kv3Value::vector::<4>)
            .transpose()?
            .map_or([1.0; 3], |[r, g, b, _]| [r, g, b]);
        let params = Self {
            brightness: scalar("g_flBrightnessExposureBias")?.exp2(),
            render_gain: scalar("g_flRenderOnlyExposureBias")?.exp2(),
            rotation: scalar("g_flRotation")?,
            horizon_offset: scalar("g_flHorizonOffset")?,
            tint,
        };
        if [
            params.brightness,
            params.render_gain,
            params.rotation,
            params.horizon_offset,
        ]
        .into_iter()
        .chain(params.tint)
        .any(|value| !value.is_finite())
        {
            return Err(invalid("sky material has a nonfinite shader parameter"));
        }
        Ok(params)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct SkyEffectsBundle {
    pub(crate) layers: Vec<SkyEffectLayer>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkyEffectLayer {
    pub(crate) material: String,
    pub(crate) positions: Vec<[f32; 3]>,
    pub(crate) normals: Vec<[f32; 3]>,
    pub(crate) uvs: Vec<[f32; 2]>,
    /// RGB is sRGB, alpha is linear.
    pub(crate) tints: Vec<[u8; 4]>,
    pub(crate) triangles: Vec<[u32; 3]>,
    pub(crate) render_order: i32,
    pub(crate) params: SkyEffectParams,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent VMAT shader switches"
)]
pub(crate) struct SkyEffectParams {
    pub(crate) color_texture: String,
    pub(crate) masks: [SkyEffectMask; 3],
    pub(crate) tint_mask: Option<String>,
    pub(crate) address: [SkyEffectAddress; 2],
    pub(crate) color_scroll: [f32; 2],
    pub(crate) color_boost: f32,
    /// The authored sRGB tint. The material's fourth component is unused.
    pub(crate) color_tint: [f32; 3],
    pub(crate) opacity_scale: f32,
    pub(crate) fresnel: SkyEffectFade,
    pub(crate) fresnel_exponent: f32,
    pub(crate) fade: SkyEffectFade,
    pub(crate) fade_distance: f32,
    pub(crate) fog_enabled: bool,
    pub(crate) blend: SkyEffectBlend,
    pub(crate) two_sided: bool,
    pub(crate) flip_backface_normals: bool,
    pub(crate) depth_test: bool,
    pub(crate) depth_feather: Option<SkyEffectFeather>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkyEffectMask {
    pub(crate) texture: Option<String>,
    pub(crate) pan_speed: [f32; 2],
    pub(crate) scale: [f32; 2],
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SkyEffectFade {
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) falloff: f32,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SkyEffectFeather {
    pub(crate) distance: f32,
    pub(crate) falloff: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SkyEffectAddress {
    Repeat,
    Mirror,
    Clamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SkyEffectBlend {
    Translucent,
    Additive,
}

impl SkyEffectParams {
    fn read(data: &Kv3Value) -> Result<Self> {
        let texture = |name| {
            parameter(data, "m_textureParams", "m_pValue", name)?
                .map(Kv3Value::string)
                .transpose()
                .map(|path| path.filter(|path| !path.is_empty()).map(str::to_owned))
        };
        let integer = |name, default| match parameter(data, "m_intParams", "m_nValue", name)? {
            Some(Kv3Value::Bool(value)) => Ok(i64::from(*value)),
            Some(value) => value.integer(),
            None => Ok(default),
        };
        let flag = |name| Ok::<_, SourceAssetError>(integer(name, 0)? != 0);
        let scalar = |name, default| {
            let Some(value) = parameter(data, "m_floatParams", "m_flValue", name)? else {
                return Ok(default);
            };
            #[allow(
                clippy::cast_possible_truncation,
                reason = "single-precision shader uniforms"
            )]
            let value = value.float()? as f32;
            if !value.is_finite() {
                return Err(invalid(format!("non-finite sky effect parameter {name}")));
            }
            Ok(value)
        };
        let vector = |name, default| {
            let value = parameter(data, "m_vectorParams", "m_value", name)?
                .map_or(Ok([default; 4]), Kv3Value::vector::<4>)?;
            if value.iter().any(|value| !value.is_finite()) {
                return Err(invalid(format!("non-finite sky effect parameter {name}")));
            }
            Ok(value)
        };
        let pair = |name, default| vector(name, default).map(|[x, y, ..]| [x, y]);
        let mask = |texture_name, pan, scale| {
            Ok::<_, SourceAssetError>(SkyEffectMask {
                texture: texture(texture_name)?,
                pan_speed: pair(pan, 0.0)?,
                scale: pair(scale, 1.0)?,
            })
        };
        let fade = |min, max, falloff| {
            Ok::<_, SourceAssetError>(SkyEffectFade {
                min: scalar(min, 0.0)?,
                max: scalar(max, 1.0)?,
                falloff: scalar(falloff, 1.0)?,
            })
        };
        let address = |name| match integer(name, 0)? {
            0 => Ok(SkyEffectAddress::Repeat),
            1 => Ok(SkyEffectAddress::Mirror),
            2 => Ok(SkyEffectAddress::Clamp),
            mode => Err(invalid(format!("sky effect texture address mode {mode}"))),
        };
        let [red, green, blue, _] = vector("g_vColorTint", 1.0)?;
        let two_sided = flag("F_RENDER_BACKFACES")?;
        Ok(Self {
            color_texture: texture("g_tColor")?
                .ok_or_else(|| invalid("sky effect has no g_tColor"))?,
            masks: [
                mask("g_tMask1", "g_vMask1PanSpeed", "g_vMask1Scale")?,
                mask("g_tMask2", "g_vMask2PanSpeed", "g_vMask2Scale")?,
                mask("g_tMask3", "g_vMask3PanSpeed", "g_vMask3Scale")?,
            ],
            tint_mask: if flag("F_TINT_MASK")? {
                texture("g_tTintMask")?
            } else {
                None
            },
            address: [
                address("g_nTextureAddressModeU")?,
                address("g_nTextureAddressModeV")?,
            ],
            color_scroll: pair("g_vTexCoordScrollSpeed", 0.0)?,
            color_boost: scalar("g_flColorBoost", 1.0)?,
            color_tint: [red, green, blue],
            opacity_scale: scalar("g_flOpacityScale", 1.0)?,
            fresnel: fade("g_flFresnelMin", "g_flFresnelMax", "g_flFresnelFalloff")?,
            fresnel_exponent: scalar("g_flFresnelExponent", 0.001)?,
            fade: fade("g_flFadeMin", "g_flFadeMax", "g_flFadeFalloff")?,
            fade_distance: scalar("g_flFadeDistance", 1.0)?,
            fog_enabled: integer("g_bFogEnabled", 1)? != 0,
            blend: if flag("F_ADDITIVE_BLEND")? {
                SkyEffectBlend::Additive
            } else {
                SkyEffectBlend::Translucent
            },
            two_sided,
            flip_backface_normals: two_sided && !flag("F_DONT_FLIP_BACKFACE_NORMALS")?,
            depth_test: !flag("F_DISABLE_Z_BUFFERING")?,
            depth_feather: if flag("F_DEPTH_FEATHER")? {
                Some(SkyEffectFeather {
                    distance: scalar("g_flFeatherDistance", 0.0)?,
                    falloff: scalar("g_flFeatherFalloff", 1.0)?,
                })
            } else {
                None
            },
        })
    }
}

/// `map_name` is the target from the main map's skybox reference (without
/// `maps/` or the extension). Search the prefab VPK before shared game VPKs.
pub(crate) fn extract(packages: &[&VpkArchive], map_name: &str) -> Result<SkyEffectsBundle> {
    let mut assets = Packages(packages);
    let world = required(&mut assets, &format!("maps/{map_name}/world.vwrld"))?;
    let mut source = EffectsSource {
        assets,
        materials: HashMap::new(),
    };
    let mut report = MapRenderReport::default();
    let entities = entities::read(&mut source, &world, &mut report)?;
    let mut assembler = Assembler {
        source: &mut source,
        models: HashMap::new(),
        materials: HashMap::new(),
        batches: BTreeMap::new(),
        triangles: 0,
        lightmapped: false,
        sky: false,
        report,
    };
    for node in items(&world, "m_worldNodes")? {
        let path = text(node, "m_worldNodePrefix")?.replace('\\', "/");
        let node = required(assembler.source, &format!("{path}.vwnod"))?;
        assembler.node(&node)?;
    }
    assembler.entities(&entities)?;
    let batches = assembler.batches.into_values();
    let layers = batches
        .map(|batch| layer(batch, &source.materials))
        .collect::<Result<_>>()?;
    Ok(SkyEffectsBundle { layers })
}

fn required(source: &mut impl AssetSource, name: &str) -> Result<Kv3Value> {
    source
        .data(name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
}

/// COLOR0 modulates the effect's radiance and opacity in linear space.
/// The GPU decodes the packed sRGB tint before interpolating the triangle.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "product of two normalized byte values"
)]
fn painted_tint(tint: [u8; 4], color: [u8; 4]) -> [u8; 4] {
    std::array::from_fn(|channel| {
        let value = f32::from(tint[channel]) / 255.0;
        let paint = f32::from(color[channel]) / 255.0;
        let encoded = if channel == 3 {
            value * paint
        } else {
            linear_to_srgb(srgb_to_linear(value) * paint)
        };
        (encoded * 255.0).round() as u8
    })
}

fn layer(
    mut batch: MapRenderBatch,
    materials: &HashMap<String, Kv3Value>,
) -> Result<SkyEffectLayer> {
    let params = SkyEffectParams::read(&materials[&batch.material])
        .map_err(|error| invalid(format!("{}: {error}", batch.material)))?;
    for (tint, color) in batch.tints.iter_mut().zip(batch.colors) {
        *tint = painted_tint(*tint, color);
    }
    Ok(SkyEffectLayer {
        material: batch.material,
        normals: probes::normals(&batch.positions, &batch.triangles),
        positions: batch.positions,
        uvs: batch.uvs,
        tints: batch.tints,
        triangles: batch.triangles,
        render_order: batch.overlay_order,
        params,
    })
}

/// Use the same placement, material override, LOD and winding code as the
/// opaque sky. The placement assembler needs only base streams and has no
/// depth feather pass. Keep the original material for the effect renderer.
struct EffectsSource<'a> {
    assets: Packages<'a>,
    materials: HashMap<String, Kv3Value>,
}

impl AssetSource for EffectsSource<'_> {
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        let data = self.assets.data(name)?;
        if !Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("vmat"))
        {
            return Ok(data);
        }
        let Some(Kv3Value::Object(mut data)) = data else {
            return Ok(None);
        };
        if !matches!(
            data.get("m_shaderName")
                .and_then(|value| value.string().ok()),
            Some("csgo_effects" | "csgo_effects.vfx")
        ) {
            return Ok(None);
        }
        self.materials
            .insert(name.to_owned(), Kv3Value::Object(data.clone()));
        if let Some(Kv3Value::Array(flags)) = data.get_mut("m_intParams") {
            flags.retain(|flag| text(flag, "m_name").ok() != Some("F_DEPTH_FEATHER"));
        }
        Ok(Some(Kv3Value::Object(data)))
    }

    fn model(&mut self, name: &str) -> Result<Option<Model>> {
        self.assets.model(name)
    }

    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        self.assets.compiled(name)
    }
}

impl SkyEffectParams {
    pub(crate) fn texture_paths(&self) -> impl Iterator<Item = (&str, bool)> {
        std::iter::once((self.color_texture.as_str(), true))
            .chain(
                self.masks
                    .iter()
                    .filter_map(|mask| mask.texture.as_deref())
                    .map(|name| (name, false)),
            )
            .chain(self.tint_mask.as_deref().map(|name| (name, false)))
    }
}

#[cfg(test)]
#[path = "sky_effects/tests.rs"]
mod tests;
