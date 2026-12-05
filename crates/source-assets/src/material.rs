//! What a browser renderer needs to draw a compiled CS2 material.
//!
//! Parameter meanings follow `ValveResourceFormat` (`Material.cs`,
//! `ShaderDataProvider.cs` and the `csgo_*` shaders), revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../licenses/ValveResourceFormat-MIT.txt. Which shaders and parameter
//! names occur was surveyed over the installed competitive maps.
//!
//! Modelled: the base colour and its coordinate transform, the further layers
//! of the blend shaders and their decal textures, single-layer environment
//! materials as one height layer, water, sprite atlas animation and constant
//! scrolling, self illumination, the colour boost of effect sheets, the texture
//! colour adjustment of static overlays and foliage, the light foliage and
//! cloth let through from behind, the vertex fade of opaque surfaces and the
//! depth state. Not applied: detail textures, normal maps, wetness, vertex
//! colours outside environment materials, address modes, self illumination on
//! the second coordinate set,
//! scroll that a dynamic expression computes, the masks, fresnel and distance
//! fade of effect sheets, foliage sway, the light a glass pane lets through,
//! and the slight alpha fade of translucent overlays.

use serde::{Deserialize, Serialize};

use crate::{
    Kv3Value, Result, SourceAssetError,
    map_scene::{Affine, Animation, Blend, ColorMatrix, SelfIllum, Water},
};

mod blend;
mod compiled;
mod water;

pub(crate) use blend::ColorAdjust;
pub(crate) use compiled::{decode_compiled_texture, read_compiled_resource};

/// The shader of effect sheets, such as haze and glow cards.
const EFFECTS: &str = "csgo_effects";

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

/// How fog meets a surface: each shader picks it, whatever its blend
/// (VRF `common/surface_shading.slang` `FinishSurface`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FogMode {
    /// The colour takes the fog's colour, before the blend mode mixes it by
    /// alpha.
    Tint,
    /// The colour keeps; the alpha fades by what the fog lets through.
    Fade,
    /// A mod2x factor fades towards its neutral grey (`ApplyFogMod2x`).
    Mod2x,
    /// A mod2x factor is mixed towards its neutral grey by alpha first, then
    /// takes the fog's colour, and the blend mode mixes nothing more
    /// (`csgo_unlitgeneric` blend mode 3).
    Premixed,
    /// A glass pane: its colour is tinted and the light it lets through fades
    /// (`FogGlass`).
    Glass,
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
    /// The tint mask has a channel per layer of a mask blend: red tints layer
    /// 1 and green layer 2, each before the two are blended
    /// (`csgo_simple_2way_blend` with `F_ENABLE_TINT_MASKS`).
    pub(crate) layer_tint_mask: bool,
    /// The vertex alpha is raised to this power (`g_flFadeExponent`) before an
    /// opaque surface fades out by it.
    pub(crate) fade_exponent: f32,
    pub(crate) alpha: AlphaMode,
    pub(crate) fog: FogMode,
    /// Multiplier of the texture alpha in the blending modes.
    pub(crate) opacity: f32,
    pub(crate) two_sided: bool,
    /// A two-sided lit surface whose back faces keep the normal of the front
    /// (`F_DONT_FLIP_BACKFACE_NORMALS`); CS2 otherwise turns it towards the
    /// viewer.
    pub(crate) keep_back_normals: bool,
    /// The light behind a lit surface that passes through it, as through
    /// foliage cards and cloth.
    pub(crate) transmissive: Option<Transmissive>,
    /// Lies on another surface, so it needs a depth bias.
    pub(crate) overlay: bool,
    /// Where the colour texture is laid out: 1 and 2 are the mesh's
    /// coordinate sets, 0 a projection along the world axes. The assembled
    /// batch's coordinates hold set 2 in place of set 1. Blends lay out each
    /// layer themselves and keep 1.
    pub(crate) uv_set: u8,
    /// The colour texture's coordinates as an affine of the set's, the
    /// identity for blends. A projection only scales.
    pub(crate) uv: Affine,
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
    /// One per layer of a height blend, or the one of a static overlay. A
    /// layer's colour matrices hold the identity until the layer textures,
    /// whose average colours they need, are read.
    pub(crate) color_adjust: Vec<ColorAdjust>,
    /// The texture colour matrix of a static overlay or foliage
    /// (`g_mTextureColorAdjust`), made from its `color_adjust` once the colour
    /// texture is read. Applied before the tint when the surface is unlit,
    /// after it when lit.
    pub(crate) texture_adjust: Option<ColorMatrix>,
    /// Light the lit surface emits, its mask named by source path.
    pub(crate) self_illum: Option<SelfIllum<String>>,
    /// Multiplier of an effect sheet's colour (`g_flColorBoost`).
    pub(crate) color_boost: f32,
    /// Always for opaque and cut out surfaces; of the blended ones only
    /// translucent `csgo_complex` that lies on nothing.
    pub(crate) depth_write: bool,
    /// `F_DISABLE_Z_BUFFERING` draws the surface over everything.
    pub(crate) depth_test: bool,
    pub(crate) water: Option<Box<Water<String>>>,
    /// How far the surface is raised above its mesh, as water is.
    pub(crate) lift: f32,
}

/// Light from behind that passes through a lit surface in a colour of its own
/// (`F_TRANSMISSIVE_BACKFACE_NDOTL`; VRF `pbr.slang` `AddTransmissiveLight`,
/// `surface_material.slang` `ApplyTransmissiveColor`): the sun's and the
/// lights' share from behind the face, and the probes' light off its back,
/// times that colour, add to the front's light times the albedo.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Transmissive {
    /// Source path of the sRGB colour of the light let through
    /// (`g_tTransmissiveColor`), on the colour texture's coordinates and times
    /// the whole vertex tint; `None` where it is the albedo, tinted and colour
    /// adjusted (`F_USE_ALBEDO_FOR_TRANSMISSIVE`).
    pub(crate) texture: Option<String>,
    /// The texture takes the material's texture colour adjustment, made around
    /// its own average, before the tint
    /// (`g_bApplyColorCorrectionToTransmissiveColor`).
    pub(crate) corrected: bool,
    /// That adjustment, made from `color_adjust` once the texture is read.
    pub(crate) adjust: Option<ColorMatrix>,
}

/// A plain opaque lit surface: white, untinted by its material, on the first
/// coordinate set as stored, with no further layers or effects.
impl Default for SurfaceMaterial {
    fn default() -> Self {
        Self {
            shader: String::new(),
            color_texture: None,
            tint: [1.0; 3],
            model_tint_amount: 1.0,
            tint_mask: None,
            layer_tint_mask: false,
            fade_exponent: 1.0,
            alpha: AlphaMode::Opaque,
            fog: FogMode::Tint,
            opacity: 1.0,
            two_sided: false,
            keep_back_normals: false,
            transmissive: None,
            overlay: false,
            uv_set: 1,
            uv: blend::IDENTITY,
            unlit: false,
            scroll: [0.0; 2],
            animation: None,
            blend: None,
            color_adjust: Vec::new(),
            texture_adjust: None,
            self_illum: None,
            color_boost: 1.0,
            depth_write: true,
            depth_test: true,
            water: None,
            lift: 0.0,
        }
    }
}

impl SurfaceMaterial {
    pub(crate) fn is_effect_sheet(&self) -> bool {
        self.shader == EFFECTS
    }

    /// Takes the probes' light off its back where it is probe lit: through it,
    /// when transmissive, and on its back faces, which a two-sided surface
    /// shades with the reversed normal (VRF `texturing.slang` flips the
    /// geometric normal, which the probes are sampled along). Only a lit
    /// surface without a layer blend, water or projection.
    pub(crate) fn lit_from_behind(&self) -> bool {
        let plain = !matches!(
            self.blend.as_deref(),
            Some(Blend::Height { .. } | Blend::Mask { .. })
        ) && self.water.is_none()
            && self.uv_set != 0;
        !self.unlit
            && plain
            && (self.transmissive.is_some() || (self.two_sided && !self.keep_back_normals))
    }
}

#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "resolved once per material name and nearly always a surface"
)]
pub(crate) enum ResolvedMaterial {
    Surface(SurfaceMaterial),
    Skip(SkipReason),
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
    if shader == "csgo_water_fancy" {
        return water_surface(shader, &params).map(ResolvedMaterial::Surface);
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
    let fog = fog_mode(shader, &params, alpha)?;
    // A premixed mod2x sheet draws as an opaque one would, which the scale
    // does not reach (VRF `csgo_unlitgeneric`, `options.BlendMode` 0).
    let opacity = match (alpha, fog) {
        (AlphaMode::Opaque | AlphaMode::Cutout { .. }, _) | (_, FogMode::Premixed) => 1.0,
        _ => params.float("g_flOpacityScale")?.unwrap_or(1.0),
    };
    let color_texture = match &blend {
        Some(Blend::Height { layers, .. }) => layers.first().map(|layer| layer.texture.clone()),
        _ => color_texture(shader, &params)?,
    };
    let (uv_set, uv) = if layered {
        (1, blend::IDENTITY)
    } else {
        base_uv(shader, &params, animation.is_some())?
    };
    // surface_base_vs drops both tints under F_NOTINT; the effect and height
    // layer vertex shaders read neither switch.
    let notint = params.flag("F_NOTINT")?
        && !matches!(
            shader,
            EFFECTS | "csgo_environment" | "csgo_environment_blend"
        );
    let model_tint_amount = if notint || shader == "csgo_glass" {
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
    let (tint_mask, layer_tint_mask) = match blend {
        Some(Blend::Height { .. }) => (None, false),
        _ => match tint_mask(shader, &params)? {
            // The layers to tint apart are only there as a mask blend.
            Some((mask, layers)) => (
                Some(mask),
                layers && matches!(blend, Some(Blend::Mask { .. })),
            ),
            None => (None, false),
        },
    };

    // These shaders include no lighting, and neither does an overlay without
    // F_LIT. The blend mode does not decide it: a lit overlay shades its
    // multiply or mod2x factor before the fog and the mix by coverage, and an
    // additive csgo_complex adds its lit colour (VRF RenderSurface).
    let unlit = matches!(
        shader,
        "csgo_unlitgeneric" | EFFECTS | "csgo_black_unlit" | "csgo_decalmodulate"
    ) || (shader == "csgo_static_overlay" && !params.flag("F_LIT")?);
    let two_sided = params.flag("F_RENDER_BACKFACES")?;
    let overlay = matches!(shader, "csgo_static_overlay" | "csgo_decalmodulate")
        || params.flag("F_OVERLAY")?
        || params.flag("F_DEPTH_BIAS")?
        || params.flag("F_DEPTHBIAS")?;
    let depth_test = !params.flag("F_DISABLE_Z_BUFFERING")?;
    // VRF's guess from known shaders (ShaderDataProvider.cs
    // GetTranslucentDepthWrite, RenderMaterial.cs): a blended csgo_complex
    // writes depth unless it is an overlay or ignores depth.
    let depth_write = match alpha {
        AlphaMode::Opaque | AlphaMode::Cutout { .. } => true,
        AlphaMode::Blend | AlphaMode::Additive => {
            shader == "csgo_complex" && !overlay && depth_test
        }
        AlphaMode::Multiply | AlphaMode::Mod2x => false,
    };
    let color_adjust = match (color_adjust, texture_adjust(shader, &params)?) {
        (Some(layers), _) => layers,
        (None, Some(overlay)) => vec![overlay],
        (None, None) => Vec::new(),
    };
    let transmissive = if unlit {
        None
    } else {
        transmissive(shader, &params)?
    };

    Ok(ResolvedMaterial::Surface(SurfaceMaterial {
        tint: tint(shader, &params, layered, notint)?,
        shader: shader.to_owned(),
        color_texture,
        model_tint_amount,
        tint_mask,
        layer_tint_mask,
        fade_exponent: if shader == EFFECTS {
            1.0
        } else {
            params.float("g_flFadeExponent")?.unwrap_or(1.0)
        },
        uv_set,
        alpha,
        fog,
        opacity,
        two_sided,
        keep_back_normals: two_sided && !unlit && params.flag("F_DONT_FLIP_BACKFACE_NORMALS")?,
        transmissive,
        overlay,
        uv,
        unlit,
        scroll,
        animation,
        self_illum: if unlit || layered {
            None
        } else {
            self_illum(shader, &params)?
        },
        color_boost: if shader == EFFECTS {
            params.float("g_flColorBoost")?.unwrap_or(1.0).max(0.0)
        } else {
            1.0
        },
        depth_write,
        depth_test,
        blend: blend.map(Box::new),
        color_adjust,
        texture_adjust: None,
        water: None,
        lift: 0.0,
    }))
}

/// The light a lit foliage or `csgo_complex` surface lets through from behind.
/// The other shaders that read the switch do not have it
/// (`csgo_simple_3layer_parallax` masks its albedo instead, which is not read).
/// Only foliage colour-adjusts its texture (`csgo_foliage.frag.slang`).
fn transmissive(shader: &str, params: &Params<'_>) -> Result<Option<Transmissive>> {
    if !matches!(shader, "csgo_foliage" | "csgo_complex")
        || !params.flag("F_TRANSMISSIVE_BACKFACE_NDOTL")?
    {
        return Ok(None);
    }
    if params.flag("F_USE_ALBEDO_FOR_TRANSMISSIVE")? {
        return Ok(Some(Transmissive {
            texture: None,
            corrected: false,
            adjust: None,
        }));
    }
    let Some(texture) = params.texture("g_tTransmissiveColor")? else {
        return Ok(None);
    };
    Ok(Some(Transmissive {
        texture: Some(texture.to_owned()),
        corrected: shader == "csgo_foliage"
            && params.flag("g_bApplyColorCorrectionToTransmissiveColor")?,
        adjust: None,
    }))
}

/// Water has no base colour: its shading computes the colour.
fn water_surface(shader: &str, params: &Params<'_>) -> Result<SurfaceMaterial> {
    let (water, lift) = water::water(params)?;
    Ok(SurfaceMaterial {
        shader: shader.to_owned(),
        model_tint_amount: 0.0,
        alpha: AlphaMode::Blend,
        depth_write: false,
        water: Some(Box::new(water)),
        lift,
        ..SurfaceMaterial::default()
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
    } else if matches!(shader, "csgo_glass" | EFFECTS) || params.flag("F_TRANSLUCENT")? {
        AlphaMode::Blend
    } else if params.flag("F_ALPHA_TEST")? {
        cutout()?
    } else {
        AlphaMode::Opaque
    })
}

/// The shaders that set VRF's `FogMod2x` or `FogFadesAlpha`, or mix their
/// colour by alpha before the fog; every other one tints. A blend mode does not
/// decide it: the overlay's additive and multiply modes and the modulating
/// decals are tinted.
fn fog_mode(shader: &str, params: &Params<'_>, alpha: AlphaMode) -> Result<FogMode> {
    Ok(match shader {
        "csgo_static_overlay" if params.integer("m_intParams", "F_BLEND_MODE")? == 3 => {
            FogMode::Mod2x
        }
        "csgo_unlitgeneric" => match params.integer("m_intParams", "F_BLEND_MODE")? {
            1 | 4.. => FogMode::Fade,
            3 => FogMode::Premixed,
            _ => FogMode::Tint,
        },
        "csgo_complex" | EFFECTS if params.flag("F_ADDITIVE_BLEND")? => FogMode::Fade,
        "csgo_glass" if alpha == AlphaMode::Blend => FogMode::Glass,
        _ => FogMode::Tint,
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

/// The tint mask, and whether it tints the layers of a 2-way blend apart.
fn tint_mask(shader: &str, params: &Params<'_>) -> Result<Option<(String, bool)>> {
    let (switch, layers) = match shader {
        "csgo_simple_2way_blend" => ("F_ENABLE_TINT_MASKS", true),
        // On overlays, vertex paint takes the place of the masked tint.
        "csgo_static_overlay" if params.flag("F_PAINT_VERTEX_COLORS")? => return Ok(None),
        _ => ("F_TINT_MASK", false),
    };
    if !params.flag(switch)? {
        return Ok(None);
    }
    Ok(params
        .texture("g_tTintMask")?
        .map(|mask| (mask.to_owned(), layers)))
}

/// `layered` blends carry their layer tints themselves. `notint` drops
/// `g_vColorTint` but not the layer 1 tint, which the fragment shader applies.
fn tint(shader: &str, params: &Params<'_>, layered: bool, notint: bool) -> Result<[f32; 3]> {
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return Ok([0.0; 3]),
        // Vertex tint applies to transmitted light, not to the dust.
        "csgo_glass" => &[],
        "csgo_lightmappedgeneric" if !layered && notint => &["g_vLayer1Tint"],
        "csgo_lightmappedgeneric" if !layered => &["g_vColorTint", "g_vLayer1Tint"],
        _ if notint => &[],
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

/// The light a lit surface emits where its mask is set (VRF
/// `features/self_illum_ps.slang`, `GetSelfIllumination`). Both lit paths of
/// the overlay shader always have it, on the base coordinates, the others
/// behind `F_SELF_ILLUM`. Left out where the mask is on the second coordinate
/// set, which only blends ship, and where it is zero. The second set is read
/// only where the shader has it (`GetUvSet` under `F_SECONDARY_UV`, which
/// `csgo_vertexlitgeneric` derives from `F_FORCE_UV2 || F_DECAL_TEXTURE`).
fn self_illum(shader: &str, params: &Params<'_>) -> Result<Option<SelfIllum<String>>> {
    let second = params.flag("g_bUseSecondaryUvForSelfIllum")?;
    let enabled = match shader {
        "csgo_complex" => {
            params.flag("F_SELF_ILLUM")? && !(second && params.flag("F_SECONDARY_UV")?)
        }
        "csgo_vertexlitgeneric" => {
            params.flag("F_SELF_ILLUM")?
                && !params.flag("F_FORCE_UV2")?
                && !(second && params.flag("F_DECAL_TEXTURE")?)
        }
        "csgo_static_overlay" => true,
        _ => false,
    };
    if !enabled {
        return Ok(None);
    }
    let Some(mask) = params.texture("g_tSelfIllumMask")? else {
        return Ok(None);
    };
    let strength = params
        .float("g_flSelfIllumBrightness")?
        .unwrap_or(0.0)
        .exp2()
        * params.float("g_flSelfIllumScale")?.unwrap_or(1.0);
    let tint = params
        .vector("g_vSelfIllumTint")?
        .map_or([1.0; 3], |tint| [tint[0], tint[1], tint[2]]);
    let scale = tint.map(|encoded| (strength * srgb_to_linear(encoded.max(0.0))).max(0.0));
    if scale.iter().all(|&channel| channel <= 0.0) {
        return Ok(None);
    }
    Ok(Some(SelfIllum {
        mask: mask.to_owned(),
        scale,
        albedo_factor: params.float("g_flSelfIllumAlbedoFactor")?.unwrap_or(1.0),
        scroll: params.pair("g_vSelfIllumScrollSpeed", 0.0)?,
    }))
}

/// The texture colour adjustment of a static overlay or foliage (VRF
/// `csgo_static_overlay` and `csgo_foliage` `TextureColorAdjust`: contrast,
/// saturation and brightness around the texture's average, then the tint),
/// absent where it changes nothing. The lit path of an overlay's referenced
/// material's layer does not apply it.
fn texture_adjust(shader: &str, params: &Params<'_>) -> Result<Option<ColorAdjust>> {
    let applies = match shader {
        "csgo_static_overlay" => !(params.flag("F_LIT")? && params.flag("F_MATERIAL_REFERENCE")?),
        "csgo_foliage" => true,
        _ => false,
    };
    if !applies {
        return Ok(None);
    }
    let adjust = ColorAdjust {
        contrast: params.float("g_fTextureColorContrast")?.unwrap_or(1.0),
        saturation: params.float("g_fTextureColorSaturation")?.unwrap_or(1.0),
        brightness: params.float("g_fTextureColorBrightness")?.unwrap_or(1.0),
        tint: params
            .vector("g_vTextureColorCorrectionTint")?
            .map_or([1.0; 3], |tint| [tint[0], tint[1], tint[2]]),
        correct_untinted: false,
        tint_texture: true,
    };
    #[allow(clippy::float_cmp, reason = "the shader's defaults, as stored")]
    let unchanged = [adjust.contrast, adjust.saturation, adjust.brightness] == [1.0; 3]
        && adjust.tint == [1.0; 3];
    Ok((!unchanged).then_some(adjust))
}

pub(crate) fn srgb_to_linear(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn linear_to_srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// The coordinate set and transform of an unblended colour texture. An atlas
/// cell cannot be projected.
fn base_uv(shader: &str, params: &Params<'_>, animated: bool) -> Result<(u8, Affine)> {
    Ok(match shader {
        // An environment material whose layer could not be built: its one
        // layer as an ordinary surface.
        "csgo_environment" | "csgo_environment_blend" => {
            let set = match blend::uv_set(params.integer_or("g_nUVSet1", 1)?) {
                0 if animated => 1,
                set => set,
            };
            (set, blend::layer_transform(params, set, &blend::LAYER1)?)
        }
        "csgo_lightmappedgeneric" if params.flag("F_TEXTURETRANSFORMS")? => (
            1,
            blend::transform(params, &blend::LIGHTMAPPED_LAYER1, blend::Pivot::Secondary)?,
        ),
        "csgo_lightmappedgeneric" => (1, blend::IDENTITY),
        _ => (
            1,
            blend::transform(params, &blend::GENERIC, blend::Pivot::Primary)?,
        ),
    })
}

/// The `{ m_name, value }` lists of a material.
struct Params<'a>(&'a Kv3Value);

impl<'a> Params<'a> {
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
mod tests;
