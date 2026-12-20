//! CPU color and metalness bake for weapon finish materials.
//!
//! The texture channels, wear curves and layer order are based on Valve's
//! Workshop Finishes guide and inspection of the installed Vulkan variants
//! of `csgo_customweapon` in `game/csgo/shaders_vulkan_dir.vpk`. The replay
//! preserves the substrate's normal separately from the paint surface.

mod eval;
mod math;

pub(super) use math::{Inputs, byte, lerp, mip_chain, pick};

use super::{
    recipe::{BakeParams, Params, Value},
    texture::srgb_to_linear,
};
use crate::{Result, SourceAssetError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Solid,
    Hydrographic,
    Spray,
    Anodized,
    AnodizedMulticolour,
    AnodizedAirbrushed,
    Custom,
    Patina,
    Gunsmith,
}

/// Where a texture lands in texture space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placement {
    pub(super) scale: f32,
    pub(super) offset: [f32; 2],
    /// Degrees.
    pub(super) rotation: f32,
}

impl Placement {
    fn transform(self) -> Transform {
        let round = |value: f32| ((value + 0.005) * 100.0).floor() / 100.0;
        Self {
            scale: round(self.scale),
            rotation: round(self.rotation),
            offset: self.offset.map(round),
        }
        .exact_transform()
    }

    /// Glove shaders use the rolled values directly. Weapon shaders round them first.
    pub(super) fn exact_transform(self) -> Transform {
        let scale = self.scale;
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        // Source 2 constructs its transform around a pivot in unscaled
        // texture space before applying the authored offset.
        let pivot = 0.5
            / if scale.abs() < f32::EPSILON {
                1.0
            } else {
                scale
            };
        let pivot_u = pivot * (cos + sin);
        let pivot_v = pivot * cos - pivot_u * sin;
        let horizontal = scale * cos;
        let vertical = scale * sin;
        Transform {
            horizontal,
            vertical,
            offset: [
                horizontal * pivot_u - vertical * pivot_v + self.offset[0] - 0.5,
                vertical * pivot_u + horizontal * pivot_v + self.offset[1] - 0.5,
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Transform {
    horizontal: f32,
    vertical: f32,
    offset: [f32; 2],
}

impl Transform {
    pub(super) fn apply(self, u: f32, v: f32) -> (f32, f32) {
        (
            u * self.horizontal - v * self.vertical + self.offset[0],
            u * self.vertical + v * self.horizontal + self.offset[1],
        )
    }
}

/// How the paint's metalness is chosen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Metalness {
    Constant(f32),
    /// One value for each of the four colours, picked like them.
    PerColour([f32; 4]),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct CaseHardening {
    pub(super) ramp: String,
    pub(super) normal: Option<String>,
    geometry: f32,
    pattern: f32,
    offset: f32,
    colours: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Halftone {
    transforms: [Transform; 3],
    levels: [f32; 3],
    thresholds: [f32; 2],
    cavity: bool,
    cutoff: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Overlay {
    pub(super) texture: String,
    pub(super) mask: Option<String>,
    placement: Transform,
    blend: u8,
    mask_mode: u8,
    strength: f32,
    brightness: f32,
    durability: f32,
    metal: f32,
    material_strength: f32,
}

/// Everything a bake reads from the colour and surface texture parameters.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Recipe {
    pub(super) style: Style,
    pub(super) base: String,
    pub(super) base_metalness: Option<String>,
    pub(super) paint_roughness_texture: Option<String>,
    pub(super) roughness_pattern_uvs: bool,
    paint_roughness: Option<f32>,
    pub(super) pearlescence_mask: Option<String>,
    pub(super) pearlescence_pattern_uvs: bool,
    pub(super) masks: Option<String>,
    pub(super) position: Option<String>,
    pub(super) pattern: Option<String>,
    pub(super) paint_ao: Option<String>,
    pub(super) weapon_ao: Option<String>,
    pub(super) surface: Option<String>,
    pub(super) case_hardening: Option<CaseHardening>,
    pub(super) overlay: Option<Overlay>,
    halftone: Option<Halftone>,
    pub(super) wear: String,
    pub(super) grunge: String,
    pub(super) colours: [[f32; 3]; 4],
    pub(super) brightness: f32,
    pub(super) metalness: Metalness,
    durability: [f32; 4],
    wear_softness: f32,
    spray_bias: [f32; 2],
    spray_all_masks: bool,
    colour_adjustment: f32,
    pub(super) pattern_placement: Placement,
    pattern_transform: Transform,
    /// Whether the pattern's u and v are clamped rather than repeated.
    pub(super) clamp: [bool; 2],
    wear_transform: Transform,
    grunge_transform: Transform,
}

fn missing(name: &str) -> SourceAssetError {
    SourceAssetError::InvalidKv3(format!("the paint has no {name}"))
}

fn numbers<'a>(params: &'a Params, name: &str) -> Option<&'a [f32]> {
    params.get(name).and_then(Value::numbers)
}

fn scalar(params: &Params, name: &str, default: f32) -> f32 {
    numbers(params, name)
        .and_then(|values| values.first().copied())
        .unwrap_or(default)
}

pub(super) fn vector<const N: usize>(params: &Params, name: &str, defaults: [f32; N]) -> [f32; N] {
    let values = numbers(params, name).unwrap_or_default();
    std::array::from_fn(|index| values.get(index).copied().unwrap_or(defaults[index]))
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is a small authored enum switch"
)]
fn choice(params: &Params, name: &str, default: u8) -> u8 {
    scalar(params, name, f32::from(default)) as u8
}

fn switch(params: &Params, name: &str) -> bool {
    scalar(params, name, 0.0) != 0.0
}

fn texture(params: &Params, name: &str) -> Option<String> {
    params
        .get(name)
        .and_then(Value::text)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

fn required_texture(params: &Params, name: &str) -> Result<String> {
    texture(params, name).ok_or_else(|| missing(name))
}

fn placement(params: &Params, kind: &str) -> Placement {
    Placement {
        scale: scalar(params, &format!("g_fl{kind}TexCoordScale"), 1.0),
        offset: vector(params, &format!("g_v{kind}TexCoordOffset"), [0.0; 2]),
        rotation: scalar(params, &format!("g_fl{kind}TexCoordRotation"), 0.0),
    }
}

impl Recipe {
    /// Resolves the recipe and just the textures its selected features need.
    pub(super) fn read(generations: &BakeParams) -> Result<Option<Self>> {
        let params = &generations.colour;
        let surface = generations.surface.as_ref().unwrap_or(params);
        let style = match choice(params, "F_PAINT_STYLE", 0) {
            0 => Style::Solid,
            1 => Style::Hydrographic,
            2 => Style::Spray,
            3 => Style::Anodized,
            4 => Style::AnodizedMulticolour,
            5 => Style::AnodizedAirbrushed,
            6 => Style::Custom,
            7 => Style::Patina,
            8 => Style::Gunsmith,
            _ => return Ok(None),
        };
        let colour = |index: usize| {
            vector(params, &format!("g_vColor{index}"), [1.0; 3]).map(srgb_to_linear)
        };
        let projected = matches!(style, Style::Spray | Style::AnodizedAirbrushed)
            || switch(params, "F_CASE_HARDENING_TRILINEAR");
        // One scale applies to the pattern, supporting overlay, and the
        // scratch and grunge placements.
        let size_factor = if switch(params, "g_bIgnoreWeaponSizeScale") {
            1.0
        } else if projected {
            scalar(params, "g_flWeaponLength1", 32.0) / 36.0
        } else {
            scalar(params, "g_flUvScale1", 1.0)
        };
        let scaled_placement = |kind| {
            let mut value = placement(params, kind);
            value.scale *= size_factor;
            value
        };
        let case_hardening = switch(params, "F_CASE_HARDENING")
            .then(|| {
                Ok::<_, SourceAssetError>(CaseHardening {
                    ramp: required_texture(params, "g_tCaseHardeningColorRamp")?,
                    normal: texture(params, "g_tNormal"),
                    geometry: scalar(params, "g_flCaseHardeningGeometricInfluence", 1.0),
                    pattern: scalar(params, "g_flCaseHardeningPatternInfluence", 0.5),
                    offset: scalar(params, "g_flCaseHardeningRampOffset", 0.0),
                    colours: vector(params, "g_vCaseHardening", [0.0, 1.0, 0.0, 0.0]),
                })
            })
            .transpose()?;
        let overlay = switch(params, "F_OVERLAY_TEXTURE")
            .then(|| {
                Ok::<_, SourceAssetError>(Overlay {
                    texture: required_texture(params, "g_tOverlay")?,
                    mask: texture(params, "g_tOverlayMask"),
                    placement: scaled_placement("Overlay").transform(),
                    blend: choice(params, "F_OVERLAY_BLEND_MODE", 0),
                    mask_mode: choice(params, "F_OVERLAY_MASK", 0),
                    strength: scalar(params, "g_fOverlayStrength", 1.0),
                    brightness: scalar(params, "g_fOverlayBrightness", 1.0),
                    durability: 1.0 - scalar(params, "g_fOverlayDurability", 0.0),
                    metal: scalar(params, "g_fOverlayMetalness", 0.0),
                    material_strength: scalar(params, "g_fOverlayMaterialStrength", 1.0),
                })
            })
            .transpose()?;
        let pattern_placement = scaled_placement("Pattern");
        let halftone = switch(params, "F_SPRAYPAINT_HALFTONE").then(|| Halftone {
            transforms: ["A", "B", "C"].map(|layer| {
                let mut placement = pattern_placement;
                placement.rotation +=
                    scalar(params, &format!("g_flHalftoneRotationOffset{layer}"), 0.0);
                placement.transform()
            }),
            levels: vector(params, "g_vHalftonePatternLevels", [0.0, 0.5, 1.0]),
            thresholds: vector(params, "g_vHalftoneThresholds", [0.45, 0.55]),
            cavity: scalar(params, "g_bHalftoneInCavity", 1.0) != 0.0,
            cutoff: scalar(params, "g_fHalftoneCavityCutoff", 1.0),
        });
        let metalness = match numbers(surface, "g_vPaintMetalness") {
            Some(&[base, red, green, blue, ..]) if !switch(surface, "F_METALNESS_TEXTURE") => {
                Metalness::PerColour([base, red, green, blue])
            }
            _ => Metalness::Constant(scalar(surface, "g_flPaintMetalness", 0.0)),
        };
        // Only the textures the style samples.
        let when_needed =
            |name: &str, needed: bool| needed.then(|| required_texture(params, name)).transpose();
        Ok(Some(Self {
            style,
            base: required_texture(params, "g_tColor")?,
            base_metalness: texture(surface, "g_tMetalness"),
            paint_roughness_texture: switch(surface, "F_ROUGHNESS_TEXTURE")
                .then(|| texture(surface, "g_tPaintRoughness"))
                .flatten(),
            roughness_pattern_uvs: switch(surface, "g_bRoughnessUsesPatternUVs"),
            pearlescence_mask: switch(surface, "F_PEARLESCENCE_MASK")
                .then(|| required_texture(surface, "g_tPearlescenceMask"))
                .transpose()?,
            pearlescence_pattern_uvs: switch(surface, "g_bPearlescenceMaskUsesPatternUVs"),
            // Per-colour paints such as sp_tape_urban and sp_dapple author
            // only g_vPaintRoughness; it is approximated by its first entry.
            paint_roughness: numbers(surface, "g_flPaintRoughness")
                .or_else(|| {
                    numbers(surface, "g_vPaintRoughness")
                        .filter(|_| switch(surface, "F_ROUGHNESS_PER_COLOR"))
                })
                .and_then(|values| values.first().copied()),
            masks: texture(params, "g_tMasks"),
            position: when_needed("g_tPosition", projected)?,
            pattern: when_needed(
                "g_tPattern",
                case_hardening.is_some() || !matches!(style, Style::Solid | Style::Anodized),
            )?,
            // csgo_customweapon uses the composite input's sRGB cavity,
            // wear and no-paint channels. csgo_weapon samples a separate
            // linear AO texture on the final material (Vulkan PS :379-380).
            paint_ao: texture(params, "g_tAmbientOcclusion"),
            weapon_ao: texture(&generations.target, "g_tAmbientOcclusion"),
            surface: projected.then(|| texture(params, "g_tSurface")).flatten(),
            case_hardening,
            overlay,
            halftone,
            wear: required_texture(params, "g_tWear")?,
            grunge: required_texture(params, "g_tGrunge")?,
            colours: [colour(0), colour(1), colour(2), colour(3)],
            brightness: scalar(params, "g_flColorBrightness", 1.0),
            metalness,
            durability: vector(params, "g_vPaintDurability", [0.0; 4]).map(|value| 1.0 - value),
            wear_softness: scalar(params, "g_fWearSoftness", 0.0),
            spray_bias: vector(params, "g_vSprayBlend", [1.0; 2]),
            spray_all_masks: switch(params, "F_USE_ALL_MASKS"),
            colour_adjustment: scalar(params, "g_nColorAdjustmentMode", 0.0),
            pattern_placement,
            pattern_transform: pattern_placement.transform(),
            clamp: [
                switch(params, "g_nPatternTextureHorizontalSampling"),
                switch(params, "g_nPatternTextureVerticalSampling"),
            ],
            wear_transform: scaled_placement("Wear").transform(),
            grunge_transform: scaled_placement("Grunge").transform(),
        }))
    }
}
