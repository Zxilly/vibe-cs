//! What a browser renderer needs to draw a compiled CS2 material.
//!
//! Parameter meanings follow `ValveResourceFormat` (`Material.cs`,
//! `ShaderDataProvider.cs` and the `csgo_*` shaders), revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../licenses/ValveResourceFormat-MIT.txt. Which shaders and parameter
//! names occur was surveyed over the installed competitive maps.
//!
//! Modelled: base colour, blend layers and their decal textures, water, sprite
//! atlas animation and constant scrolling. The VMSC v12 effect parameters
//! cover self-illumination, foliage transmission and wind, and foam and caustics.
//! Not applied: detail textures, some edge effects of
//! environment layers, vertex colours outside environment blends, the colour
//! correction of single-layer environment and foliage materials, texture
//! coordinate rotation outside blends, address modes, scroll that a dynamic
//! expression computes, the masks of effect sheets, the light a glass pane
//! lets through, and the slight alpha fade of translucent overlays.

use std::ops::Range;

use crate::{
    Kv3Value, Result, SourceAssetError, VpkArchive,
    map_scene::{Animation, Blend, SurfaceLayer, Water},
    vtex::archive_texture_header,
};
use serde::{Deserialize, Serialize};

mod blend;
mod surface;
mod water;
mod wetness;

pub(crate) use blend::{ColorAdjust, LayerBorder, LayerOcclusion};
#[cfg(test)]
pub(crate) use water::fancy_params;
pub(crate) use water::{FlowWater, WaterShader};
pub(crate) use water::{WaterFoamCausticsParams, foam_caustics as water_foam_caustics};
pub(crate) use wetness::{WetWeather, Wetness};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SelfIllumParams<T> {
    pub(crate) mask_texture: Option<T>,
    pub(crate) tint: [f32; 3],
    pub(crate) brightness: f32,
    pub(crate) scale: f32,
    pub(crate) albedo_factor: f32,
    pub(crate) scroll_speed: [f32; 2],
    pub(crate) use_secondary_uv: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TransmissiveParams<T> {
    pub(crate) texture: Option<T>,
    pub(crate) use_albedo: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) disable_shadows: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FoliageParams<T> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) surface: Option<surface::FoliageSurface>,
    pub(crate) noise_map: Option<T>,
    pub(crate) wind: Option<FoliageWind>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum FoliageWind {
    Sway {
        sway: [f32; 4],
        flutter: [f32; 4],
    },
    Noise {
        layers: [FoliageNoise; 2],
        use_env_wind: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FoliageNoise {
    pub(crate) scale: [f32; 3],
    pub(crate) speed: [f32; 3],
    pub(crate) strength: f32,
    pub(crate) falloff: f32,
}

/// How a surface combines with what is behind it. The colour texture's alpha
/// is opacity for every mode but [`AlphaMode::Opaque`], where it holds other
/// data (metalness, occlusion) and must be ignored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum AlphaMode {
    Opaque,
    /// Texels with alpha below `reference` are not drawn.
    Cutout {
        reference: f32,
    },
    /// Ordinary `source alpha, one minus source alpha` translucency.
    Blend,
    /// `destination + source * alpha`.
    Additive,
    /// `destination * mix(1, colour, alpha)`.
    Multiply,
    /// `2 * destination * mix(0.5, colour, alpha)` with the colour left sRGB
    /// encoded, so that mid grey changes nothing.
    Mod2x,
}

/// Why a material's surfaces are left out of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Editor helpers such as nodraw, clip and light blockers.
    Tool,
    Sky,
    /// Soft particle-like sheets that only look right faded against depth.
    DepthFeather,
    /// Effect sheets of the 3D skybox, haze and glow that only look right with
    /// the masks and fades the game applies.
    SkyHaze,
    /// The colour texture is a sheet of animation frames that is stepped in a
    /// way that is not read. Drawing the whole sheet, or a plain colour in its
    /// place, would be wrong.
    Animated,
    /// None of the given packages holds the material.
    NotInstalled,
    /// The material resource cannot be read or decoded.
    Unreadable,
    /// Its shader or blend mode is not one that can be drawn.
    Unsupported,
    /// Its colour texture is missing or cannot be decoded.
    Texture,
}

impl SkipReason {
    /// Whether the surface belongs in the picture, so that leaving it out
    /// leaves a hole.
    pub(crate) const fn is_missing(self) -> bool {
        matches!(
            self,
            Self::NotInstalled | Self::Unreadable | Self::Unsupported | Self::Texture
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent material switches"
)]
pub(crate) struct SurfaceMaterial {
    /// Shader name without the `.vfx` suffix.
    pub(crate) shader: String,
    /// Source path of the sRGB base colour texture (`_c` not appended). Absent
    /// when the surface is `tint` alone.
    pub(crate) color_texture: Option<String>,
    /// Linear RGB multiplier of the base colour. A mask blend's layer tints are
    /// not included: they belong to the blend.
    pub(crate) tint: [f32; 3],
    /// Share of an instance's own tint that applies: multiply by
    /// `mix(1, linear(instance tint), model_tint_amount)`.
    pub(crate) model_tint_amount: f32,
    /// Source path of a single-channel texture (`_c` not appended, read with
    /// [`decode_vtex_mask_chain`](crate::decode_vtex_mask_chain)) that limits
    /// where the surface is tinted. With `total` being `tint` times the instance
    /// share above, the multiplier of the base colour is `mix(1, total, mask)`:
    /// where the mask is zero the colour stays as it is. That is how the
    /// vertex lit, complex, foliage, static overlay and parallax shaders use
    /// it. Sampled with the base coordinates; materials that move the mask to
    /// the second set are not told apart.
    pub(crate) tint_mask: Option<String>,
    pub(crate) surface_layers: Vec<SurfaceLayer<String>>,
    pub(crate) alpha: AlphaMode,
    /// Multiplier of the texture alpha in the blending modes.
    pub(crate) opacity: f32,
    pub(crate) two_sided: bool,
    pub(crate) dont_flip_backface_normals: bool,
    pub(crate) no_shadow_cast: bool,
    pub(crate) alpha_edge_strength: Option<f32>,
    pub(crate) uv_model_scale_axes: [Option<usize>; 2],
    pub(crate) two_texture: Option<crate::map_scene::TwoTexture<String>>,
    /// Lies on another surface, so it needs a depth bias.
    pub(crate) overlay: bool,
    /// The colour texture is laid out on the mesh's second coordinate set.
    /// The assembled batch's coordinates already hold that set.
    pub(crate) second_uv_set: bool,
    /// The colour texture is sampled at `uv * uv_scale + uv_offset`.
    pub(crate) uv_scale: [f32; 2],
    pub(crate) uv_offset: [f32; 2],
    /// No lighting applies: the surface shows its colour, or acts on pixels
    /// that are already lit.
    pub(crate) unlit: bool,
    /// The coordinates move this far per second.
    pub(crate) scroll: [f32; 2],
    pub(crate) animation: Option<Animation>,
    /// Further layers over the base colour, naming textures by source path.
    /// Blend materials keep the raw coordinate sets on the mesh and transform
    /// them per layer.
    pub(crate) blend: Option<Box<Blend<String>>>,
    /// One per layer of a height blend. Its colour matrices hold the identity
    /// until the layer textures, whose average colours they need, are read.
    pub(crate) color_adjust: Vec<ColorAdjust>,
    pub(crate) water: Option<Box<Water<String>>>,
    pub(crate) wetness: Option<Box<Wetness<String>>>,
    /// How far the surface is raised above its mesh, as water is.
    pub(crate) lift: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ResolvedMaterial {
    Surface(Box<SurfaceMaterial>),
    Skip(SkipReason),
}

/// The compiled form of a source resource name such as a material or texture
/// path, from the first package that holds it. Pass the map package before the
/// game package.
pub(crate) fn read_compiled_resource(packages: &[&VpkArchive], name: &str) -> Result<Vec<u8>> {
    let compiled = format!("{name}_c");
    for package in packages {
        if package.entry(&compiled)?.is_some() {
            return package.read(&compiled);
        }
    }
    Err(SourceAssetError::EntryNotFound(compiled))
}

/// `decode` run on the compiled form of the texture `name`, found as
/// [`read_compiled_resource`] finds it, and handed its start (at least its
/// resource blocks), its length and a reader, so that it is read only as far
/// as it is decoded. Only a texture read whole is checked against the
/// package's CRC, so one that fails to decode from a part is read whole after
/// all: damage then fails as a package fault rather than leaving a hole that
/// would be cached.
pub(crate) fn decode_compiled_texture<T>(
    packages: &[&VpkArchive],
    name: &str,
    decode: impl FnOnce(&[u8], usize, &mut dyn FnMut(Range<usize>) -> Result<Vec<u8>>) -> Result<T>,
) -> Result<T> {
    let compiled = format!("{name}_c");
    for package in packages {
        if package.entry(&compiled)?.is_some() {
            let mut checked = false;
            let decoded =
                archive_texture_header(package, &compiled).and_then(|(entry, head, length)| {
                    decode(&head, length, &mut |range: Range<usize>| {
                        checked |= range == (0..length);
                        package.read_range(entry, range)
                    })
                });
            return match decoded {
                Err(error) if !error.is_package_fault() && !checked => {
                    package.read(&compiled)?;
                    Err(error)
                }
                decoded => decoded,
            };
        }
    }
    Err(SourceAssetError::EntryNotFound(compiled))
}

/// How to draw a draw call's material, such as `materials/a/b.vmat`: `data` is
/// its `DATA` tree, `None` when it is not installed.
pub(crate) fn resolve(name: &str, data: Option<&Kv3Value>) -> Result<ResolvedMaterial> {
    match data {
        Some(data) => classify(data),
        // Maps name some editor-only materials that the game does not ship.
        None if name.starts_with("materials/tools/") => {
            Ok(ResolvedMaterial::Skip(SkipReason::Tool))
        }
        None => Ok(ResolvedMaterial::Skip(SkipReason::NotInstalled)),
    }
}

fn classify(data: &Kv3Value) -> Result<ResolvedMaterial> {
    let name = data.field("m_shaderName")?.string()?;
    let shader = name.strip_suffix(".vfx").unwrap_or(name);
    let params = Params(data);
    if let Some(reason) = skip_reason(shader, &params)? {
        return Ok(ResolvedMaterial::Skip(reason));
    }
    if shader == "csgo_water_fancy" || (shader == "csgo_water" && params.flag("F_FLOW_NORMALS")?) {
        return water_surface(shader, &params)
            .map(Box::new)
            .map(ResolvedMaterial::Surface);
    }

    let animation = if params.flag("F_TEXTURE_ANIMATION")? {
        match animation(&params)? {
            Some(animation) => Some(animation),
            None => return Ok(ResolvedMaterial::Skip(SkipReason::Animated)),
        }
    } else {
        None
    };
    // An atlas cell cannot be laid out like a blend layer.
    let (blend, color_adjust) = match animation {
        None => blend::blend(shader, &params)?.unzip(),
        Some(_) => (None, None),
    };
    // These carry their own complete transforms of the raw coordinate set.
    let layered = matches!(blend, Some(Blend::Height { .. } | Blend::Mask { .. }));

    let alpha = alpha_mode(shader, &params)?;
    let alpha_edge_strength = if matches!(alpha, AlphaMode::Cutout { .. }) {
        params
            .float("g_flAntiAliasedEdgeStrength1")?
            .or(params.float("g_flAntiAliasedEdgeStrength")?)
    } else {
        None
    };
    let axis = |name| -> Result<Option<usize>> {
        Ok(match params.integer_or(name, 0)? {
            1 => Some(0),
            2 => Some(1),
            3 => Some(2),
            _ => None,
        })
    };
    let uv_model_scale_axes = if shader == "csgo_environment" {
        [
            axis("g_nScaleTexCoordUByModelScaleAxis")?,
            axis("g_nScaleTexCoordVByModelScaleAxis")?,
        ]
    } else {
        [None; 2]
    };
    let opacity = match alpha {
        AlphaMode::Opaque | AlphaMode::Cutout { .. } => 1.0,
        _ => params.float("g_flOpacityScale")?.unwrap_or(1.0),
    };
    let color_texture = match &blend {
        Some(Blend::Height { layers, .. }) => layers.first().map(|layer| layer.texture.clone()),
        _ => color_texture(shader, &params)?,
    };
    let (uv_scale, uv_offset) = if layered {
        ([1.0; 2], [0.0; 2])
    } else {
        uv_transform(shader, &params)?
    };
    let environment_model_tint =
        shader != "csgo_environment" || params.integer_or("g_bModelTint1", 1)? != 0;
    let model_tint_amount =
        if params.flag("F_NOTINT")? || shader == "csgo_glass" || !environment_model_tint {
            0.0
        } else {
            params.float("g_flModelTintAmount")?.unwrap_or(1.0)
        };
    let scroll = match shader {
        "csgo_complex"
        | "csgo_vertexlitgeneric"
        | "csgo_static_overlay"
        | "csgo_unlitgeneric"
        | "csgo_foliage"
            if blend.is_none() =>
        {
            params.pair("g_vTexCoordScrollSpeed", 0.0)?
        }
        _ => [0.0; 2],
    };
    let tint_mask = match blend {
        Some(Blend::Height { .. }) => None,
        _ => tint_mask(shader, &params)?,
    };

    // An overlay is lit only with F_LIT, whatever its blend mode (VRF
    // csgo_static_overlay: RenderUnlitSurface otherwise).
    let unlit = matches!(
        shader,
        "csgo_unlitgeneric" | "csgo_effects" | "csgo_black_unlit"
    ) || (shader == "csgo_static_overlay" && !params.flag("F_LIT")?)
        || matches!(
            alpha,
            AlphaMode::Additive | AlphaMode::Multiply | AlphaMode::Mod2x
        );
    let surface_layers = if unlit {
        Vec::new()
    } else {
        surface::layers(shader, &params, blend.as_ref(), uv_scale, uv_offset)?
    };
    let two_sided = params.flag("F_RENDER_BACKFACES")?;
    Ok(ResolvedMaterial::Surface(Box::new(SurfaceMaterial {
        surface_layers,
        tint: tint(shader, &params, layered)?,
        shader: shader.to_owned(),
        color_texture,
        model_tint_amount,
        tint_mask,
        second_uv_set: blend.is_none()
            && matches!(shader, "csgo_environment" | "csgo_environment_blend")
            && params.integer("m_intParams", "g_nUVSet1")? == 2,
        alpha,
        opacity,
        two_sided,
        dont_flip_backface_normals: two_sided && params.flag("F_DONT_FLIP_BACKFACE_NORMALS")?,
        no_shadow_cast: params.flag("F_DO_NOT_CAST_SHADOWS")?,
        alpha_edge_strength,
        uv_model_scale_axes,
        two_texture: if shader == "csgo_unlitgeneric" && params.flag("F_TWOTEXTURE")? {
            blend::two_texture(&params)?
        } else {
            None
        },
        overlay: matches!(shader, "csgo_static_overlay" | "csgo_decalmodulate")
            || params.flag("F_OVERLAY")?
            || params.flag("F_DEPTH_BIAS")?
            || params.flag("F_DEPTHBIAS")?,
        uv_scale,
        uv_offset,
        // These shaders include no lighting; the other modes act on pixels that
        // are lit already.
        unlit,
        scroll,
        animation,
        wetness: wetness::decode(shader, &params, blend.as_ref())?,
        blend: blend.map(Box::new),
        color_adjust: color_adjust.unwrap_or_default(),
        water: None,
        lift: 0.0,
    })))
}

/// Water has no base colour: its shading computes the colour.
fn water_surface(shader: &str, params: &Params<'_>) -> Result<SurfaceMaterial> {
    let (water, lift) = water::water(params)?;
    Ok(SurfaceMaterial {
        shader: shader.to_owned(),
        color_texture: None,
        surface_layers: Vec::new(),
        tint: [1.0; 3],
        model_tint_amount: 0.0,
        tint_mask: None,
        alpha: AlphaMode::Blend,
        opacity: 1.0,
        two_sided: false,
        dont_flip_backface_normals: false,
        no_shadow_cast: false,
        alpha_edge_strength: None,
        uv_model_scale_axes: [None; 2],
        two_texture: None,
        overlay: false,
        second_uv_set: false,
        uv_scale: [1.0; 2],
        uv_offset: [0.0; 2],
        unlit: false,
        scroll: [0.0; 2],
        animation: None,
        blend: None,
        color_adjust: Vec::new(),
        water: Some(Box::new(water)),
        wetness: None,
        lift,
    })
}

/// The atlas a material steps through, `None` when it is stepped in a way that
/// is not read or its numbers make no sense.
fn animation(params: &Params<'_>) -> Result<Option<Animation>> {
    if params.integer("m_intParams", "F_TEXTURE_ANIMATION_MODE")? != 0 {
        return Ok(None);
    }
    let size = params.pair("g_vAnimationGrid", 1.0)?;
    if !size
        .iter()
        .all(|&edge| (1.0..=4096.0).contains(&edge) && edge.fract() == 0.0)
    {
        return Ok(None);
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be small whole numbers"
    )]
    let grid = size.map(|edge| edge as u32);
    let frames = u32::try_from(params.integer_or("g_nNumAnimationCells", 1)?)
        .ok()
        .filter(|&frames| frames >= 1 && frames <= grid[0] * grid[1]);
    let frame_seconds = params.float("g_flAnimationTimePerFrame")?.unwrap_or(0.1);
    let offset_seconds = params.float("g_flAnimationTimeOffset")?.unwrap_or(0.0);
    Ok(frames
        .filter(|_| frame_seconds > 0.0)
        .map(|frames| Animation {
            grid,
            frames,
            frame_seconds,
            offset_seconds,
        }))
}

fn skip_reason(shader: &str, params: &Params<'_>) -> Result<Option<SkipReason>> {
    Ok(if matches!(shader, "sky" | "sky_occluder") {
        Some(SkipReason::Sky)
    } else if params.attribute("tools.toolsmaterial")? {
        Some(SkipReason::Tool)
    } else if params.flag("F_DEPTH_FEATHER")? {
        Some(SkipReason::DepthFeather)
    } else {
        None
    })
}

/// Only the shader switches decide: an alpha test reference is also stored on
/// materials that do not test, and opaque colour textures carry other data in
/// their alpha.
fn alpha_mode(shader: &str, params: &Params<'_>) -> Result<AlphaMode> {
    if shader == "csgo_decalmodulate" {
        return Ok(AlphaMode::Mod2x);
    }
    let cutout = || -> Result<AlphaMode> {
        let reference = match params.float("g_flAlphaTestReference")? {
            Some(reference) => reference,
            None => params.float("g_flAlphaTestReference1")?.unwrap_or(0.5),
        };
        Ok(AlphaMode::Cutout { reference })
    };
    if matches!(shader, "csgo_static_overlay" | "csgo_unlitgeneric") {
        match params.integer("m_intParams", "F_BLEND_MODE")? {
            0 => {}
            1 => return Ok(AlphaMode::Blend),
            2 => return cutout(),
            3 => return Ok(AlphaMode::Mod2x),
            4 => return Ok(AlphaMode::Additive),
            5 => return Ok(AlphaMode::Multiply),
            // The overlay shader's mode 6 fades towards black and blends to
            // the same result as multiplying.
            6 if shader == "csgo_static_overlay" => return Ok(AlphaMode::Multiply),
            mode => {
                return Err(SourceAssetError::InvalidKv3(format!(
                    "unsupported blend mode {mode} of shader {shader}"
                )));
            }
        }
    }
    Ok(if params.flag("F_ADDITIVE_BLEND")? {
        AlphaMode::Additive
    } else if matches!(shader, "csgo_glass" | "csgo_effects") || params.flag("F_TRANSLUCENT")? {
        AlphaMode::Blend
    } else if params.flag("F_ALPHA_TEST")? {
        cutout()?
    } else {
        AlphaMode::Opaque
    })
}

fn color_texture(shader: &str, params: &Params<'_>) -> Result<Option<String>> {
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return Ok(None),
        // The pane itself is the dust layer; its tint texture only colours the
        // light passing through.
        "csgo_glass" => &["g_tGlassDust"],
        // Blend shaders number or letter their layers.
        _ => &["g_tColor", "g_tColor1", "g_tColorA"],
    };
    for name in names {
        if let Some(path) = params.texture(name)? {
            return Ok(Some(path.to_owned()));
        }
    }
    Err(SourceAssetError::InvalidKv3(format!(
        "shader {shader} material names no known base colour texture"
    )))
}

fn tint_mask(shader: &str, params: &Params<'_>) -> Result<Option<String>> {
    // On overlays, vertex paint takes the place of the masked tint.
    let painted = shader == "csgo_static_overlay" && params.flag("F_PAINT_VERTEX_COLORS")?;
    if painted || !params.flag("F_TINT_MASK")? {
        return Ok(None);
    }
    Ok(params.texture("g_tTintMask")?.map(str::to_owned))
}

/// `layered` blends carry their layer tints themselves.
fn tint(shader: &str, params: &Params<'_>, layered: bool) -> Result<[f32; 3]> {
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return Ok([0.0; 3]),
        // Vertex tint applies to transmitted light, not to the dust.
        "csgo_glass" => &[],
        "csgo_lightmappedgeneric" if !layered => &["g_vColorTint", "g_vLayer1Tint"],
        _ => &["g_vColorTint"],
    };
    let mut tint = [1.0_f32; 3];
    for name in names {
        if let Some(value) = params.vector(name)? {
            for (channel, encoded) in tint.iter_mut().zip(value) {
                *channel *= srgb_to_linear(encoded.max(0.0));
            }
        }
    }
    Ok(tint)
}

/// The linear multiplier of a model material's colour on an instance that is
/// not tinted itself: `g_vColorTint`, unless `F_NOTINT` turns tinting off
/// altogether. With an untinted (white) instance `g_flModelTintAmount` changes
/// nothing (`mix(1, instance, amount) = 1`). Follows VRF `GetTintColorLinear`
/// of `surface_base_vs.slang`.
pub(crate) fn model_tint(data: &Kv3Value) -> Result<[f32; 3]> {
    let params = Params(data);
    if params.flag("F_NOTINT")? {
        return Ok([1.0; 3]);
    }
    let name = data.field("m_shaderName")?.string()?;
    tint(name.strip_suffix(".vfx").unwrap_or(name), &params, false)
}

pub(crate) fn srgb_to_linear(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

fn uv_transform(shader: &str, params: &Params<'_>) -> Result<([f32; 2], [f32; 2])> {
    let pair = |name: &str, default: f32| params.pair(name, default);
    Ok(match shader {
        "csgo_environment" | "csgo_environment_blend" => (
            pair("g_vTexCoordScale1", 1.0)?,
            pair("g_vTexCoordOffset1", 0.0)?,
        ),
        "csgo_lightmappedgeneric" => {
            if params.flag("F_TEXTURETRANSFORMS")? {
                let scale = pair("g_vLayer1TexCoordScale", 1.0)?;
                let offset = pair("g_vLayer1TexCoordOffset", 0.0)?;
                // This shader scales about a centre point.
                let center = pair("g_vLayer1TexCoordCenter", 0.5)?;
                (
                    scale,
                    std::array::from_fn(|axis| offset[axis] + center[axis] * (1.0 - scale[axis])),
                )
            } else {
                ([1.0; 2], [0.0; 2])
            }
        }
        _ => (
            pair("g_vTexCoordScale", 1.0)?,
            pair("g_vTexCoordOffset", 0.0)?,
        ),
    })
}

/// The `{ m_name, value }` lists of a material.
pub(crate) struct Params<'a>(pub(crate) &'a Kv3Value);

/// `csgo_weapon.frag.slang` samples its roughness from the red channel of the
/// metalness texture, and remaps its green channel to the authored range.
pub(crate) fn weapon_roughness_metalness(data: &Kv3Value) -> Result<(Option<&str>, [f32; 2], f32)> {
    let params = Params(data);
    Ok((
        params.texture("g_tMetalness")?,
        params.pair("g_vMetalnessRemapRange", 0.0)?,
        params.float("g_flMetalnessTransitionBias")?.unwrap_or(2.0),
    ))
}

/// The glass shader reads the normal from RG and its surface roughness from B.
pub(crate) fn glass_normal_roughness(data: &Kv3Value) -> Result<Option<&str>> {
    Params(data).texture("g_tNormalA")
}

impl<'a> Params<'a> {
    pub(crate) fn self_illum(&self, shader: &str) -> Result<Option<SelfIllumParams<String>>> {
        if !matches!(shader, "csgo_complex" | "csgo_vertexlitgeneric")
            || self.integer("m_intParams", "F_SELF_ILLUM")? != 1
        {
            return Ok(None);
        }
        Ok(Some(SelfIllumParams {
            mask_texture: self.texture_path("g_tSelfIllumMask")?,
            tint: self.rgb("g_vSelfIllumTint", 1.0)?.map(srgb_to_linear),
            brightness: self.number("g_flSelfIllumBrightness", 0.0)?,
            scale: self.number("g_flSelfIllumScale", 1.0)?,
            albedo_factor: self.number("g_flSelfIllumAlbedoFactor", 1.0)?,
            scroll_speed: self.pair("g_vSelfIllumScrollSpeed", 0.0)?,
            use_secondary_uv: self.flag("g_bUseSecondaryUvForSelfIllum")?
                || (shader == "csgo_vertexlitgeneric" && self.flag("F_FORCE_UV2")?),
        }))
    }

    pub(crate) fn transmissive(&self, shader: &str) -> Result<Option<TransmissiveParams<String>>> {
        if !matches!(shader, "csgo_foliage" | "csgo_complex")
            || !self.flag("F_TRANSMISSIVE_BACKFACE_NDOTL")?
        {
            return Ok(None);
        }
        let use_albedo = self.flag("F_USE_ALBEDO_FOR_TRANSMISSIVE")?;
        let texture = self.texture_path("g_tTransmissiveColor")?;
        if !use_albedo && texture.is_none() {
            return Ok(None);
        }
        Ok(Some(TransmissiveParams {
            texture,
            use_albedo,
            disable_shadows: self.flag("F_DISABLE_TRANSMISSIVE_SHADOWS")?,
        }))
    }

    pub(crate) fn foliage(&self) -> Result<FoliageParams<String>> {
        let animation = self.integer("m_intParams", "F_VERTEX_ANIMATION")?;
        let wind = if self.flag("F_FOLIAGE_ANIMATION")? {
            // Deflection has a separate vertex layout from sway and noise.
            None
        } else {
            match animation {
                1 => Some(FoliageWind::Sway {
                    sway: self.foliage_motion("Sway")?,
                    flutter: self.foliage_motion("Flutter")?,
                }),
                2 => Some(FoliageWind::Noise {
                    layers: [self.foliage_noise(1)?, self.foliage_noise(2)?],
                    use_env_wind: self.flag("g_bUseEnvWind")?,
                }),
                _ => None,
            }
        };
        Ok(FoliageParams {
            surface: surface::foliage(self)?,
            noise_map: self.texture_path("g_tNoiseMap")?,
            wind,
        })
    }

    fn foliage_motion(&self, name: &str) -> Result<[f32; 4]> {
        Ok([
            self.number(&format!("g_fl{name}Amount"), 0.25)?,
            self.number(&format!("g_fl{name}Speed"), 1.0)?,
            self.number(&format!("g_fl{name}NoiseScale"), 1.0)?,
            self.number(&format!("g_fl{name}Falloff"), 1.0)?,
        ])
    }

    fn foliage_noise(&self, layer: u8) -> Result<FoliageNoise> {
        Ok(FoliageNoise {
            scale: self.rgb(&format!("g_vNoise{layer}Scale"), 0.0)?,
            speed: self.rgb(&format!("g_vNoise{layer}Speed"), 0.0)?,
            strength: self.number(&format!("g_flNoise{layer}Strength"), 0.0)?,
            falloff: self.number(&format!("g_flNoise{layer}MaskFalloff"), 1.0)?,
        })
    }

    fn number(&self, name: &str, default: f32) -> Result<f32> {
        Ok(self.float(name)?.unwrap_or(default))
    }

    fn rgb(&self, name: &str, default: f32) -> Result<[f32; 3]> {
        Ok(self
            .vector(name)?
            .map_or([default; 3], |[r, g, b, _]| [r, g, b]))
    }

    fn texture_path(&self, name: &str) -> Result<Option<String>> {
        Ok(self.texture(name)?.map(|path| path.replace('\\', "/")))
    }

    fn find(&self, list: &str, name: &str, value: &str) -> Result<Option<&'a Kv3Value>> {
        let Some(items) = self.0.get(list) else {
            return Ok(None);
        };
        for item in items.array()? {
            if item.field("m_name")?.string()? == name {
                return item.field(value).map(Some);
            }
        }
        Ok(None)
    }

    /// Zero when absent, which is the default of every switch read here.
    fn integer(&self, list: &str, name: &str) -> Result<i64> {
        match self.find(list, name, "m_nValue")? {
            None => Ok(0),
            Some(Kv3Value::Bool(value)) => Ok(i64::from(*value)),
            Some(value) => value.integer(),
        }
    }

    /// For integers whose default is not zero.
    fn integer_or(&self, name: &str, default: i64) -> Result<i64> {
        match self.find("m_intParams", name, "m_nValue")? {
            None => Ok(default),
            Some(_) => self.integer("m_intParams", name),
        }
    }

    fn flag(&self, name: &str) -> Result<bool> {
        Ok(self.integer("m_intParams", name)? != 0)
    }

    fn attribute(&self, name: &str) -> Result<bool> {
        Ok(self.integer("m_intAttributes", name)? != 0)
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "shader parameters are stored at single precision"
    )]
    fn float(&self, name: &str) -> Result<Option<f32>> {
        let Some(value) = self.find("m_floatParams", name, "m_flValue")? else {
            return Ok(None);
        };
        finite(name, [value.float()? as f32]).map(|[value]| Some(value))
    }

    /// The first two components of a vector.
    fn pair(&self, name: &str, default: f32) -> Result<[f32; 2]> {
        Ok(self
            .vector(name)?
            .map_or([default; 2], |value| [value[0], value[1]]))
    }

    fn vector(&self, name: &str) -> Result<Option<[f32; 4]>> {
        let Some(value) = self.find("m_vectorParams", name, "m_value")? else {
            return Ok(None);
        };
        finite(name, value.vector::<4>()?).map(Some)
    }

    fn texture(&self, name: &str) -> Result<Option<&'a str>> {
        let Some(value) = self.find("m_textureParams", name, "m_pValue")? else {
            return Ok(None);
        };
        Ok(Some(value.string()?).filter(|path| !path.is_empty()))
    }
}

fn finite<const N: usize>(name: &str, values: [f32; N]) -> Result<[f32; N]> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(values)
    } else {
        Err(SourceAssetError::InvalidKv3(format!(
            "material parameter {name} is not finite"
        )))
    }
}

#[cfg(test)]
mod tests {
    mod real_map;

    use super::*;
    use crate::map_scene::{Channel, Softness};

    fn object(members: Vec<(&str, Kv3Value)>) -> Kv3Value {
        Kv3Value::Object(
            members
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    #[derive(Default)]
    struct Fixture {
        ints: Vec<(&'static str, i64)>,
        attributes: Vec<(&'static str, i64)>,
        floats: Vec<(&'static str, f64)>,
        vectors: Vec<(&'static str, [f64; 4])>,
        textures: Vec<(&'static str, &'static str)>,
    }

    impl Fixture {
        fn classify(self, shader: &str) -> Result<ResolvedMaterial> {
            fn list<T>(
                items: Vec<(&str, T)>,
                key: &str,
                value: impl Fn(T) -> Kv3Value,
            ) -> Kv3Value {
                Kv3Value::Array(
                    items
                        .into_iter()
                        .map(|(name, item)| {
                            object(vec![
                                ("m_name", Kv3Value::String(name.to_owned())),
                                (key, value(item)),
                            ])
                        })
                        .collect(),
                )
            }
            classify(&object(vec![
                ("m_shaderName", Kv3Value::String(format!("{shader}.vfx"))),
                (
                    "m_intParams",
                    list(self.ints, "m_nValue", Kv3Value::Integer),
                ),
                (
                    "m_intAttributes",
                    list(self.attributes, "m_nValue", Kv3Value::Integer),
                ),
                (
                    "m_floatParams",
                    list(self.floats, "m_flValue", Kv3Value::Float),
                ),
                (
                    "m_vectorParams",
                    list(self.vectors, "m_value", |value| {
                        Kv3Value::Array(value.into_iter().map(Kv3Value::Float).collect())
                    }),
                ),
                (
                    "m_textureParams",
                    list(self.textures, "m_pValue", |path: &str| {
                        Kv3Value::String(path.to_owned())
                    }),
                ),
            ]))
        }

        fn surface(self, shader: &str) -> SurfaceMaterial {
            match self.classify(shader).expect("classify") {
                ResolvedMaterial::Surface(surface) => *surface,
                ResolvedMaterial::Skip(reason) => panic!("skipped: {reason:?}"),
            }
        }
    }

    fn colored(ints: &[(&'static str, i64)]) -> Fixture {
        Fixture {
            ints: ints.to_vec(),
            textures: vec![("g_tColor", "materials/a.vtex")],
            ..Fixture::default()
        }
    }

    #[test]
    fn normal_roughness_and_material_ao_follow_the_shader_inputs() {
        let coords = Fixture {
            ints: vec![("F_TEXTURETRANSFORMS", 1)],
            vectors: vec![
                ("g_vLayer1TexCoordScale", [2.0, 3.0, 0.0, 0.0]),
                ("g_vLayer1NormalTexCoordScale", [4.0, 5.0, 0.0, 0.0]),
            ],
            textures: vec![
                ("g_tColor", "c"),
                ("g_tLayer1NormalRoughness", "n"),
                ("g_tLayer1AmbientOcclusion", "a"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_lightmappedgeneric");
        let [input] = coords.surface_layers.as_slice() else {
            panic!("one surface layer")
        };
        assert_eq!(input.normal_roughness.as_deref(), Some("n"));
        assert_eq!(input.occlusion.as_deref(), Some("a"));
        assert_eq!(input.normal_uv, [8.0, 0.0, -3.5, 0.0, 15.0, -7.0]);
        assert_eq!(input.occlusion_uv, [2.0, 0.0, -0.5, 0.0, 3.0, -1.0]);

        for (alpha, expected, channel) in [
            (0, "c", super::super::map_scene::OcclusionChannel::A),
            (1, "h", super::super::map_scene::OcclusionChannel::B),
        ] {
            let env = Fixture {
                ints: vec![("F_ALPHA_TEST", alpha)],
                textures: vec![("g_tColor1", "c"), ("g_tHeight1", "h"), ("g_tNormal1", "n")],
                ..Fixture::default()
            }
            .surface("csgo_environment");
            assert_eq!(env.surface_layers[0].occlusion.as_deref(), Some(expected));
            assert_eq!(env.surface_layers[0].occlusion_channel, channel);
        }
        for (forced, expected_set) in [(0, 1), (1, 2)] {
            let prop = Fixture {
                ints: vec![("F_FORCE_UV2", forced)],
                textures: vec![("g_tColor", "c"), ("g_tAmbientOcclusion", "ao")],
                ..Fixture::default()
            }
            .surface("csgo_vertexlitgeneric");
            assert_eq!(prop.surface_layers[0].occlusion_uv_set, expected_set);
        }
    }

    #[test]
    fn opaque_material_ignores_a_stored_alpha_reference() {
        let surface = Fixture {
            floats: vec![("g_flAlphaTestReference", 0.25), ("g_flOpacityScale", 0.5)],
            ..colored(&[])
        }
        .surface("csgo_vertexlitgeneric");
        assert_eq!(
            surface,
            SurfaceMaterial {
                wetness: None,
                shader: "csgo_vertexlitgeneric".to_owned(),
                color_texture: Some("materials/a.vtex".to_owned()),
                tint: [1.0; 3],
                model_tint_amount: 1.0,
                tint_mask: None,
                alpha: AlphaMode::Opaque,
                opacity: 1.0,
                two_sided: false,
                dont_flip_backface_normals: false,
                no_shadow_cast: false,
                alpha_edge_strength: None,
                uv_model_scale_axes: [None; 2],
                two_texture: None,
                overlay: false,
                second_uv_set: false,
                surface_layers: Vec::new(),
                uv_scale: [1.0; 2],
                uv_offset: [0.0; 2],
                unlit: false,
                scroll: [0.0; 2],
                animation: None,
                blend: None,
                color_adjust: Vec::new(),
                water: None,
                lift: 0.0,
            }
        );
    }

    #[test]
    fn switches_select_cutout_translucency_and_blend_modes() {
        let cutout = Fixture {
            floats: vec![("g_flAlphaTestReference", 0.25)],
            ..colored(&[("F_ALPHA_TEST", 1), ("F_RENDER_BACKFACES", 1)])
        }
        .surface("csgo_foliage");
        assert_eq!(cutout.alpha, AlphaMode::Cutout { reference: 0.25 });
        assert!(cutout.two_sided);
        assert_eq!(
            colored(&[("F_ALPHA_TEST", 1)])
                .surface("csgo_complex")
                .alpha,
            AlphaMode::Cutout { reference: 0.5 }
        );

        let overlay = Fixture {
            floats: vec![("g_flAlphaTestReference", 0.01), ("g_flOpacityScale", 0.5)],
            ..colored(&[("F_TRANSLUCENT", 1), ("F_OVERLAY", 1)])
        }
        .surface("csgo_lightmappedgeneric");
        assert_eq!(
            (overlay.alpha, overlay.opacity, overlay.overlay),
            (AlphaMode::Blend, 0.5, true)
        );
        assert_eq!(
            colored(&[("F_ADDITIVE_BLEND", 1), ("F_TRANSLUCENT", 1)])
                .surface("csgo_complex")
                .alpha,
            AlphaMode::Additive
        );

        for (mode, expected) in [
            (0, AlphaMode::Opaque),
            (1, AlphaMode::Blend),
            (2, AlphaMode::Cutout { reference: 0.5 }),
            (3, AlphaMode::Mod2x),
            (4, AlphaMode::Additive),
            (5, AlphaMode::Multiply),
            (6, AlphaMode::Multiply),
        ] {
            let surface = colored(&[("F_BLEND_MODE", mode)]).surface("csgo_static_overlay");
            assert_eq!(surface.alpha, expected, "mode {mode}");
            assert!(surface.overlay);
        }
        assert!(
            colored(&[("F_BLEND_MODE", 7)])
                .classify("csgo_static_overlay")
                .is_err()
        );
    }

    #[test]
    fn tints_multiply_in_linear_space() {
        let surface = Fixture {
            vectors: vec![
                ("g_vColorTint", [0.5, 1.0, 0.0, 0.0]),
                ("g_vLayer1Tint", [0.5, 0.5, 1.0, 0.0]),
            ],
            floats: vec![("g_flModelTintAmount", 0.25)],
            ..colored(&[])
        }
        .surface("csgo_lightmappedgeneric");
        let half = srgb_to_linear(0.5);
        assert!((half - 0.214).abs() < 0.001);
        for (actual, expected) in surface.tint.into_iter().zip([half * half, half, 0.0]) {
            assert!((actual - expected).abs() < 1e-6);
        }
        assert!((surface.model_tint_amount - 0.25).abs() < f32::EPSILON);
        assert!(
            colored(&[("F_NOTINT", 1)])
                .surface("csgo_vertexlitgeneric")
                .model_tint_amount
                .abs()
                < f32::EPSILON
        );
    }

    #[test]
    fn layered_shaders_use_their_first_layer_and_its_transform() {
        let environment = Fixture {
            textures: vec![("g_tColor1", "one.vtex"), ("g_tColor2", "two.vtex")],
            vectors: vec![("g_vTexCoordScale1", [2.0, 3.0, 0.0, 0.0])],
            ..Fixture::default()
        }
        .surface("csgo_environment_blend");
        assert_eq!(environment.color_texture.as_deref(), Some("one.vtex"));
        assert_eq!(
            environment.uv_scale.map(f32::to_bits),
            [2.0_f32, 3.0].map(f32::to_bits)
        );

        let transformed = Fixture {
            vectors: vec![("g_vLayer1TexCoordScale", [2.0, 4.0, 0.0, 0.0])],
            ..colored(&[("F_TEXTURETRANSFORMS", 1)])
        }
        .surface("csgo_lightmappedgeneric");
        assert_eq!(
            transformed.uv_offset.map(f32::to_bits),
            [-0.5_f32, -1.5].map(f32::to_bits)
        );
    }

    #[test]
    fn glass_draws_its_dust_and_black_surfaces_need_no_texture() {
        let glass = Fixture {
            textures: vec![
                ("g_tGlassTintColor", "tint.vtex"),
                ("g_tGlassDust", "dust.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_glass");
        assert_eq!(glass.color_texture.as_deref(), Some("dust.vtex"));
        assert_eq!(glass.alpha, AlphaMode::Blend);

        let black = Fixture::default().surface("csgo_black_unlit");
        assert_eq!(black.color_texture, None);
        assert_eq!(black.tint.map(f32::to_bits), [0; 3]);

        assert!(Fixture::default().classify("csgo_unknown").is_err());
    }

    #[test]
    fn skips_surfaces_that_are_not_drawn() {
        let tool = Fixture {
            attributes: vec![("tools.toolsmaterial", 1)],
            ..Fixture::default()
        };
        for (fixture, shader, reason) in [
            (tool, "csgo_unlitgeneric", SkipReason::Tool),
            (Fixture::default(), "sky", SkipReason::Sky),
            (
                colored(&[("F_DEPTH_FEATHER", 1)]),
                "csgo_effects",
                SkipReason::DepthFeather,
            ),
            // A mode that does not step through the material's own grid.
            (
                colored(&[("F_TEXTURE_ANIMATION", 1), ("F_TEXTURE_ANIMATION_MODE", 1)]),
                "csgo_static_overlay",
                SkipReason::Animated,
            ),
        ] {
            assert_eq!(
                fixture.classify(shader).expect("classify"),
                ResolvedMaterial::Skip(reason)
            );
        }
    }

    #[test]
    fn missing_materials_are_skips_and_tools_need_not_ship() {
        for (name, reason) in [
            ("materials/tools/toolsclip.vmat", SkipReason::Tool),
            ("materials/de_x/wall.vmat", SkipReason::NotInstalled),
        ] {
            assert_eq!(
                resolve(name, None).expect("resolve"),
                ResolvedMaterial::Skip(reason)
            );
        }
    }

    #[test]
    fn unlit_shaders_and_modes_that_act_on_lit_pixels_take_no_light() {
        for shader in ["csgo_unlitgeneric", "csgo_effects"] {
            assert!(colored(&[]).surface(shader).unlit, "{shader}");
        }
        assert!(Fixture::default().surface("csgo_black_unlit").unlit);
        assert!(!colored(&[]).surface("csgo_complex").unlit);
        assert!(
            !colored(&[("F_TRANSLUCENT", 1)])
                .surface("csgo_complex")
                .unlit
        );
        for switch in [("F_ADDITIVE_BLEND", 1), ("F_BLEND_MODE", 3)] {
            let shader = if switch.0 == "F_BLEND_MODE" {
                "csgo_static_overlay"
            } else {
                "csgo_complex"
            };
            assert!(colored(&[switch]).surface(shader).unlit, "{switch:?}");
        }
        // An overlay takes light only when it asks for it, in any blend mode.
        let overlay =
            |lit| colored(&[("F_LIT", lit), ("F_BLEND_MODE", 1)]).surface("csgo_static_overlay");
        assert!(overlay(0).unlit);
        assert!(!overlay(1).unlit);
    }

    #[test]
    fn effect_sheets_blend_without_a_translucency_switch() {
        assert_eq!(colored(&[]).surface("csgo_effects").alpha, AlphaMode::Blend);
        assert_eq!(
            colored(&[("F_ADDITIVE_BLEND", 1)])
                .surface("csgo_effects")
                .alpha,
            AlphaMode::Additive
        );
    }

    #[test]
    fn names_the_tint_mask_only_when_its_switch_is_on() {
        let mask = |shader: &str, ints: &[(&'static str, i64)]| {
            Fixture {
                textures: vec![("g_tColor", "a.vtex"), ("g_tTintMask", "mask.vtex")],
                ..colored(ints)
            }
            .surface(shader)
            .tint_mask
        };
        let on = [("F_TINT_MASK", 1)];
        assert_eq!(
            mask("csgo_vertexlitgeneric", &on).as_deref(),
            Some("mask.vtex")
        );
        assert_eq!(mask("csgo_vertexlitgeneric", &[]), None);
        let painted = [("F_TINT_MASK", 1), ("F_PAINT_VERTEX_COLORS", 1)];
        assert_eq!(mask("csgo_static_overlay", &painted), None);
    }

    fn near<const N: usize>(actual: [f32; N], expected: [f32; N]) {
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-5, "{actual:?} {expected:?}");
        }
    }

    #[test]
    fn water_takes_its_parameters_and_the_shader_defaults() {
        let water = Fixture {
            ints: vec![("g_nWaveIterations", 7)],
            floats: vec![
                ("g_flWaterFogStrength", 2.0),
                ("g_flWaterPlaneOffset", 2.5),
                ("g_flDebrisMin", 0.25),
            ],
            vectors: vec![
                ("g_vWaterFogColor", [0.5, 1.0, 0.0, 1.0]),
                ("g_vWaterDecayColor", [0.5, 0.25, 1.0, 1.0]),
                ("g_vWaveScale", [20.0, 15.0, 0.0, 0.0]),
            ],
            textures: vec![("g_tWavesNormalHeight", "waves.vtex")],
            ..Fixture::default()
        }
        .surface("csgo_water_fancy");
        assert_eq!(
            (water.color_texture.as_deref(), water.alpha, water.unlit),
            (None, AlphaMode::Blend, false)
        );
        assert_eq!((water.two_sided, water.overlay), (false, false));
        assert_eq!(water.lift.to_bits(), 2.5_f32.to_bits());
        let water = water.water.expect("water");
        assert_eq!(
            (water.waves.as_str(), water.debris.as_deref()),
            ("waves.vtex", None)
        );
        let params = water.params;
        near([params.plane_offset, params.glossiness], [2.5, 0.75]);
        near(params.fog_color, [srgb_to_linear(0.5), 1.0, 0.0]);
        // The decay colour is used as stored.
        near(params.decay_color, [0.5, 0.25, 1.0]);
        near(params.wave_scale, [20.0, 15.0]);
        near(params.debris_range, [0.25, 1.0]);
        near(params.debris_tint, [srgb_to_linear(0.7); 3]);
        near(
            [
                params.fog_strength,
                params.max_depth,
                params.decay_strength,
                params.phase_offset,
                params.specular_power,
                params.depth,
            ],
            [2.0, 100.0, 8.0, 0.4, 300.0, 0.0],
        );
        assert_eq!(params.iterations, 4);
        // Without a wave texture there is nothing to shade it with.
        assert!(Fixture::default().classify("csgo_water_fancy").is_err());
    }

    #[test]
    fn atlases_step_through_their_own_grid_and_scroll_moves_plain_surfaces() {
        let atlas = |cells: i64, seconds: f64| {
            Fixture {
                ints: vec![("F_TEXTURE_ANIMATION", 1), ("g_nNumAnimationCells", cells)],
                floats: vec![("g_flAnimationTimePerFrame", seconds)],
                vectors: vec![("g_vAnimationGrid", [8.0, 4.0, 0.0, 0.0])],
                textures: vec![("g_tColor", "flame.vtex")],
                ..Fixture::default()
            }
            .classify("csgo_complex")
            .expect("classify")
        };
        let ResolvedMaterial::Surface(surface) = atlas(25, 0.05) else {
            panic!("skipped");
        };
        assert_eq!(
            surface.animation,
            Some(Animation {
                grid: [8, 4],
                frames: 25,
                frame_seconds: 0.05,
                offset_seconds: 0.0,
            })
        );
        for (cells, seconds) in [(0, 0.05), (33, 0.05), (25, 0.0)] {
            assert_eq!(
                atlas(cells, seconds),
                ResolvedMaterial::Skip(SkipReason::Animated),
                "{cells} {seconds}"
            );
        }

        let scrolling = |shader: &str| {
            Fixture {
                vectors: vec![("g_vTexCoordScrollSpeed", [0.5, -0.25, 0.0, 0.0])],
                ..colored(&[])
            }
            .surface(shader)
            .scroll
        };
        near(scrolling("csgo_vertexlitgeneric"), [0.5, -0.25]);
        near(scrolling("csgo_effects"), [0.0; 2]);
    }

    #[test]
    fn layered_lightmapped_materials_compose_their_transforms_on_the_first() {
        let surface = Fixture {
            ints: vec![
                ("F_LAYERS", 1),
                ("F_FANCY_BLENDING", 2),
                ("F_TEXTURETRANSFORMS", 1),
            ],
            floats: vec![("g_flLayerBorderOffset", 0.125)],
            vectors: vec![
                ("g_vColorTint", [0.5, 1.0, 1.0, 0.0]),
                ("g_vLayer1Tint", [1.0, 0.5, 1.0, 0.0]),
                ("g_vLayer1TexCoordScale", [2.0, 2.0, 0.0, 0.0]),
                ("g_vLayer2TexCoordScale", [3.0, 1.0, 0.0, 0.0]),
                ("g_vLayer2TexCoordOffset", [0.25, 0.0, 0.0, 0.0]),
            ],
            textures: vec![
                ("g_tColor", "one.vtex"),
                ("g_tLayer2Color", "two.vtex"),
                ("g_tBlendModulation", "mask.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_lightmappedgeneric");
        // The first layer's tint is the blend's, not the surface's.
        near(surface.tint, [srgb_to_linear(0.5), 1.0, 1.0]);
        near(surface.uv_scale, [1.0; 2]);
        near(surface.uv_offset, [0.0; 2]);
        let Some(Blend::Mask {
            layer2,
            layer1_uv,
            layer2_uv,
            tint1,
            tint2,
            mask: Some(mask),
        }) = surface.blend.as_deref()
        else {
            panic!("{:?}", surface.blend);
        };
        assert_eq!(layer2, "two.vtex");
        near(*tint1, [1.0, srgb_to_linear(0.5), 1.0]);
        near(*tint2, [1.0; 3]);
        // Each scales about the centre; the second applies after the first.
        near(*layer1_uv, [2.0, 0.0, -0.5, 0.0, 2.0, -0.5]);
        near(*layer2_uv, [6.0, 0.0, -2.25, 0.0, 2.0, -0.5]);
        near(mask.params.uv, *layer1_uv);
        assert_eq!(mask.params.channel, Channel::G);
        assert_eq!(mask.params.softness, Softness::Constant { value: 0.5 });
        let border = mask.params.border.expect("border");
        near(
            [border.offset, border.softness, border.strength],
            [0.125, 0.5, 0.5],
        );

        let mode = |fancy: i64| {
            let surface = Fixture {
                ints: vec![("F_LAYERS", 1), ("F_FANCY_BLENDING", fancy)],
                textures: vec![
                    ("g_tColor", "one.vtex"),
                    ("g_tLayer2Color", "two.vtex"),
                    ("g_tBlendModulation", "mask.vtex"),
                ],
                ..Fixture::default()
            }
            .surface("csgo_lightmappedgeneric");
            let Some(Blend::Mask { mask, .. }) = surface.blend.as_deref() else {
                panic!("{:?}", surface.blend);
            };
            mask.as_ref().map(|mask| {
                (
                    mask.params.channel,
                    mask.params.softness,
                    mask.params.border.is_some(),
                )
            })
        };
        assert_eq!(mode(0), None);
        assert_eq!(mode(1), Some((Channel::G, Softness::MaskRed, false)));
        assert_eq!(
            mode(3),
            Some((Channel::A, Softness::Constant { value: 0.5 }, true))
        );
    }

    #[test]
    fn two_way_blends_scale_the_second_layer_and_soften_by_paint() {
        let surface = Fixture {
            vectors: vec![
                ("g_vTexCoordScale", [2.0, 2.0, 0.0, 0.0]),
                ("g_vTexCoordScale2", [0.5, 4.0, 0.0, 0.0]),
            ],
            textures: vec![
                ("g_tColorA", "a.vtex"),
                ("g_tColorB", "b.vtex"),
                ("g_tMask", "mask.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_simple_2way_blend");
        assert_eq!(surface.color_texture.as_deref(), Some("a.vtex"));
        let Some(Blend::Mask {
            layer1_uv,
            layer2_uv,
            mask: Some(mask),
            ..
        }) = surface.blend.as_deref()
        else {
            panic!("{:?}", surface.blend);
        };
        near(*layer1_uv, [2.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
        near(*layer2_uv, [1.0, 0.0, 0.0, 0.0, 8.0, 0.0]);
        near(mask.params.uv, *layer2_uv);
        assert_eq!(
            (mask.params.channel, mask.params.softness),
            (Channel::R, Softness::PaintAlpha)
        );
    }

    #[test]
    fn decal_textures_lie_over_an_ordinary_base_on_the_second_set() {
        let decal = |ints: &[(&'static str, i64)]| {
            Fixture {
                ints: ints.to_vec(),
                vectors: vec![("g_vTexCoordScale", [2.0, 2.0, 0.0, 0.0])],
                textures: vec![("g_tColor", "a.vtex"), ("g_tDecal", "decal.vtex")],
                ..Fixture::default()
            }
            .surface("csgo_vertexlitgeneric")
        };
        let surface = decal(&[("F_DECAL_TEXTURE", 1), ("F_DECAL_BLEND_MODE", 1)]);
        assert_eq!(
            surface.blend.as_deref(),
            Some(&Blend::Decal {
                texture: "decal.vtex".to_owned(),
                multiply: true,
            })
        );
        near(surface.uv_scale, [2.0; 2]);
        assert!(decal(&[]).blend.is_none());
        let first_set = [("F_DECAL_TEXTURE", 1), ("g_bUseSecondaryUvForDecal", 0)];
        assert!(decal(&first_set).blend.is_none());
    }

    #[test]
    fn single_layer_environment_can_disable_instance_tint() {
        let surface = colored(&[("g_bModelTint1", 0)]).surface("csgo_environment");
        assert_eq!(surface.model_tint_amount.to_bits(), 0.0_f32.to_bits());
    }

    #[test]
    fn environment_border_uses_the_authored_feature_and_color_space() {
        for (feature, mode, amount) in [
            (
                "F_BLEND_EFFECTS",
                "F_BORDER_BLEND_MODE",
                "g_vBorderLayerAmount",
            ),
            (
                "F_BLEND_EFFECTS_2",
                "F_BORDER_BLEND_MODE_2",
                "g_vBorderLayerAmount2",
            ),
        ] {
            let surface = Fixture {
                ints: vec![(feature, 1), (mode, 3), ("g_bBorderTintMask2", 1)],
                vectors: vec![
                    (amount, [0.75, 0.25, 0.0, 0.0]),
                    ("g_vBorderTint2", [0.5, 0.0, 1.0, 0.0]),
                ],
                textures: vec![
                    ("g_tColor1", "c1.vtex"),
                    ("g_tHeight1", "h1.vtex"),
                    ("g_tColor2", "c2.vtex"),
                    ("g_tHeight2", "h2.vtex"),
                ],
                ..Fixture::default()
            }
            .surface("csgo_environment_blend");
            let manifest = serde_json::to_value(surface.blend).unwrap();
            let border = &manifest["layers"][1]["borderRoughness"];
            assert!(border.get("roughness").is_none());
            assert_eq!(border["color"]["mode"], 3);
            assert_eq!(
                border["color"]["tint"][0],
                serde_json::json!(srgb_to_linear(0.5))
            );
            assert_eq!(border["layerAmount"], serde_json::json!([0.75, 0.25]));
            assert_eq!(border["tintMask"], true);
        }
    }

    #[test]
    fn environment_blends_read_layers_with_the_shader_defaults() {
        let surface = Fixture {
            ints: vec![
                ("F_ENABLE_LAYER_3", 1),
                ("F_SHARED_COLOR_OVERLAY", 1),
                ("F_BLEND_BY_FACING_DIRECTION_3", 2),
                ("g_nUVSet2", 2),
                ("g_nUVSet3", 0),
                ("g_bModelTint2", 0),
                ("g_nVertexColorMode3", 2),
                ("g_nColorOverlayMode", 2),
                ("g_nColorOverlayTintMask", 4),
            ],
            floats: vec![
                ("g_flTexCoordRotation2", 90.0),
                ("g_flBlendSoftness2", 0.25),
            ],
            vectors: vec![
                ("g_vTexCoordScale1", [2.0, 3.0, 0.0, 0.0]),
                ("g_vTexCoordOffset1", [0.5, 0.0, 0.0, 0.0]),
                ("g_vTexCoordScale2", [1.25, 1.25, 0.0, 0.0]),
                ("g_vTexCoordScale3", [0.5, 0.5, 0.0, 0.0]),
                ("g_vColorTint", [0.5, 1.0, 1.0, 0.0]),
            ],
            textures: vec![
                ("g_tColor1", "c1.vtex"),
                ("g_tColor2", "c2.vtex"),
                ("g_tColor3", "c3.vtex"),
                ("g_tHeight1", "h1.vtex"),
                ("g_tHeight2", "h2.vtex"),
                ("g_tHeight3", "h3.vtex"),
                ("g_tSharedColorOverlay", "overlay.vtex"),
                ("g_tTintMask", "mask.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_environment_blend");
        assert_eq!(surface.color_texture.as_deref(), Some("c1.vtex"));
        assert_eq!(
            (surface.tint_mask.as_deref(), surface.second_uv_set),
            (None, false)
        );
        near(surface.uv_scale, [1.0; 2]);
        assert_eq!(surface.color_adjust.len(), 3);
        let Some(Blend::Height {
            new_blending,
            color_tint,
            model_tint_amount,
            layers,
            overlay: Some(overlay),
        }) = surface.blend.as_deref()
        else {
            panic!("{:?}", surface.blend);
        };
        assert!(!new_blending);
        near(*color_tint, [srgb_to_linear(0.5), 1.0, 1.0]);
        near([*model_tint_amount], [1.0]);
        let [first, second, third] = layers.as_slice() else {
            panic!("{layers:?}");
        };
        // The layers turn about their centre but scale about the origin.
        near(first.params.uv, [2.0, 0.0, 0.5, 0.0, 3.0, 0.0]);
        near(second.params.uv, [0.0, -1.25, 1.0, 1.25, 0.0, 0.0]);
        // A projected layer only scales.
        near(third.params.uv, [0.5, 0.0, 0.0, 0.0, 0.5, 0.0]);
        assert_eq!(
            [first, second, third].map(|layer| (
                layer.params.uv_set,
                layer.params.model_tint,
                layer.params.vertex_color_mode
            )),
            [(1, true, 0), (2, false, 0), (0, true, 2)]
        );
        near(
            [
                second.params.softness,
                third.params.softness,
                second.params.height_scale,
                second.params.height_zero,
                second.params.underlying,
                second.params.color_replace,
            ],
            [0.25, 0.01, 1.0, 0.5, 1.0, 1.0],
        );
        assert!(second.params.facing.is_none());
        let facing = third.params.facing.expect("facing");
        near(facing.direction, [0.0, 0.0, 1.0]);
        near([facing.spread, facing.softness], [0.5, 0.1]);
        // The older blend's overlay names one layer and one masked layer.
        assert_eq!(overlay.params.uv_set, 2);
        near(overlay.params.layer_strength, [0.0, 1.0, 0.0]);
        near(overlay.params.mask_strength, [0.0; 3]);
    }

    #[test]
    fn environment_layers_may_use_the_second_coordinate_set() {
        let second = |shader: &str, set: i64| {
            Fixture {
                ints: vec![("g_nUVSet1", set)],
                textures: vec![("g_tColor", "a.vtex"), ("g_tColor1", "b.vtex")],
                ..Fixture::default()
            }
            .surface(shader)
            .second_uv_set
        };
        assert!(second("csgo_environment_blend", 2));
        assert!(!second("csgo_environment_blend", 1));
        assert!(!second("csgo_complex", 2));
    }
}
