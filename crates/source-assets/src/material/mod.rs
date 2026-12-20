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
    Result, SourceAssetError, VpkArchive,
    map_scene::{Animation, Blend, SurfaceLayer, Water},
    vtex::archive_texture_header,
};
use serde::{Deserialize, Serialize};

mod blend;
mod classify;
mod params;
mod surface;
mod water;
mod wetness;

#[cfg(test)]
mod tests;

pub(crate) use blend::{ColorAdjust, LayerBorder, LayerOcclusion};
pub(crate) use classify::resolve;
pub(crate) use params::{Params, linear_to_srgb, srgb_to_linear};
pub(crate) use water::WATER_BLUE_NOISE;
pub(crate) use water::WaterShader;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
