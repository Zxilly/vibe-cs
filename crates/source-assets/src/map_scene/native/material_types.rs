use serde::{Deserialize, Serialize};

use super::super::shading::{ColorMatrix, OcclusionChannel};
use crate::{AlphaMode, VtexEncoding};
/// GPU texture block/pixel encoding preserved verbatim from Source 2 `.vtex_c` files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoding {
    Bc1,
    Bc3,
    Bc7,
    Rgba8,
    R8,
    Bc4,
    Bc5,
    Bc6h,
}

impl Encoding {
    #[must_use]
    pub const fn of_vtex(encoding: VtexEncoding) -> Self {
        match encoding {
            VtexEncoding::Bc1 => Self::Bc1,
            VtexEncoding::Bc3 => Self::Bc3,
            VtexEncoding::Bc5 => Self::Bc5,
            VtexEncoding::Bc7 => Self::Bc7,
            VtexEncoding::Rgba8 => Self::Rgba8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeAlphaMode {
    Opaque,
    Cutout,
    Blend,
    Additive,
    Multiply,
    Mod2x,
}

impl From<AlphaMode> for NativeAlphaMode {
    fn from(mode: AlphaMode) -> Self {
        match mode {
            AlphaMode::Opaque => Self::Opaque,
            AlphaMode::Cutout { .. } => Self::Cutout,
            AlphaMode::Blend => Self::Blend,
            AlphaMode::Additive => Self::Additive,
            AlphaMode::Multiply => Self::Multiply,
            AlphaMode::Mod2x => Self::Mod2x,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeMip {
    pub width: u32,
    pub height: u32,
    #[serde(with = "crate::fast_serde::bytes")]
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeTexture {
    pub encoding: Encoding,
    /// Colour flagged `CREATE_LINEAR_API_TEXTURE`: never sampled through an sRGB view.
    pub linear: bool,
    pub mips: Vec<NativeMip>,
}

// ── Material & shader types ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeOcclusionChannel {
    R,
    B,
    A,
}

impl NativeOcclusionChannel {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::R => 0,
            Self::B => 2,
            Self::A => 3,
        }
    }
}

impl From<OcclusionChannel> for NativeOcclusionChannel {
    fn from(channel: OcclusionChannel) -> Self {
        match channel {
            OcclusionChannel::R => Self::R,
            OcclusionChannel::B => Self::B,
            OcclusionChannel::A => Self::A,
        }
    }
}

/// Linear shading inputs for one material layer (0..=2).
/// Normal RG is a hemi-octahedral tangent normal; B is roughness.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeSurfaceLayer {
    pub normal_roughness: Option<usize>,
    pub normal_uv: [f32; 6],
    pub normal_uv_set: u8,
    pub occlusion: Option<usize>,
    pub occlusion_channel: NativeOcclusionChannel,
    pub occlusion_uv: [f32; 6],
    pub occlusion_uv_set: u8,
}

/// Direction mask limiting a height blend layer to surfaces facing a direction (Source space).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeFacing {
    pub direction: [f32; 3],
    pub spread: f32,
    pub softness: f32,
}

/// Border color tint and blend mode along a height-layer transition.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeBorderColor {
    pub tint: [f32; 3],
    pub mode: u8,
}

/// Roughness and color effects along a height-layer boundary.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeLayerBorder {
    pub spread: f32,
    pub softness: f32,
    pub offset: f32,
    pub layer_amount: [f32; 2],
    pub tint_mask: bool,
    #[serde(default)]
    pub roughness: Option<f32>,
    #[serde(default)]
    pub color: Option<NativeBorderColor>,
}

/// Bevel normal/height effect on a height-layer transition.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeLayerBevel {
    pub spread: f32,
    pub softness: f32,
    pub offset: f32,
    pub strength: f32,
    pub curve: f32,
    pub layer_amount: [f32; 2],
}

/// Normal/roughness composition and optional bevel evaluated alongside layer AO.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeLayerSurface {
    /// Normal combine/replace, then roughness combine/replace.
    pub composition: [f32; 4],
    #[serde(default)]
    pub bevel: Option<NativeLayerBevel>,
}

/// Per-layer environment AO levels, combine/replace weights, and surface/bevel settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeLayerOcclusion {
    pub levels: [f32; 3],
    pub combine: f32,
    pub replace: f32,
    #[serde(default)]
    pub surface: Option<NativeLayerSurface>,
}

/// Shared color variation overlay across height-blend layers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeColorOverlay {
    pub texture: usize,
    pub uv_set: u8,
    pub uv: [f32; 6],
    pub layer_strength: [f32; 3],
    pub mask_strength: [f32; 3],
    pub darkness: f32,
    pub brightness: f32,
}

/// How wide the transition between two mask-blended layers is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum NativeSoftness {
    Constant { value: f32 },
    MaskRed,
    PaintAlpha,
}

/// Linear border tint along a mask-blend transition (layer 1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeBorder {
    pub offset: f32,
    pub softness: f32,
    pub strength: f32,
    pub tint: [f32; 3],
}

/// Complete mask modulation parameters for [`NativeBlend::Mask`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeBlendMask {
    pub texture: usize,
    /// `0 = R`, `1 = G`, `3 = A`.
    pub channel: u8,
    pub uv: [f32; 6],
    pub softness: NativeSoftness,
    pub border: Option<NativeBorder>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeHeightLayer {
    pub texture: usize,
    pub height: usize,
    pub uv_set: u8,
    pub uv: [f32; 6],
    pub height_scale: f32,
    pub height_zero: f32,
    pub softness: f32,
    pub mask_with_height: f32,
    pub distance_softness: Option<f32>,
    /// 3x4 color correction matrix where the tint mask is zero; absent is identity.
    pub correct: Option<ColorMatrix>,
    /// 3x4 color correction + tint matrix where the tint mask is one.
    pub tinted: ColorMatrix,
    /// Contrast and brightness of the height texture's tint mask.
    pub tint_mask: [f32; 2],
    pub model_tint: bool,
    pub vertex_color_mode: u8,
    pub underlying: f32,
    pub color_overlay: f32,
    pub color_replace: f32,
    pub facing: Option<NativeFacing>,
    pub border_roughness: Option<NativeLayerBorder>,
    pub occlusion: Option<NativeLayerOcclusion>,
}

/// Blend description of a layered material.
///
/// Note: full [`NativeBlendMask`] parameters (`uv`, `softness`, `border`) and
/// height-blend shared [`NativeColorOverlay`] are carried on
/// [`NativeMaterial::blend_mask`] and [`NativeMaterial::blend_color_overlay`]
/// so existing exhaustive matches on `NativeBlend` remain intact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NativeBlend {
    Height {
        new_blending: bool,
        color_tint: [f32; 3],
        model_tint_amount: f32,
        layers: Vec<NativeHeightLayer>,
    },
    Mask {
        layer2: usize,
        layer1_uv: [f32; 6],
        layer2_uv: [f32; 6],
        tint1: [f32; 3],
        tint2: [f32; 3],
        mask_texture: Option<usize>,
        mask_channel: u8,
    },
    Decal {
        texture: usize,
        multiply: bool,
    },
}

/// Secondary scrolling texture for `csgo_unlitgeneric` `F_TWOTEXTURE`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeTwoTexture {
    pub texture: usize,
    pub primary_uv: [f32; 6],
    pub secondary_uv: [f32; 6],
    pub offset_rate: Option<[f32; 2]>,
}

/// Sprite atlas animation parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeAnimation {
    pub grid: [u32; 2],
    pub frames: u32,
    pub frame_seconds: f32,
    pub offset_seconds: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeWaterSsr {
    pub blue_noise: usize,
    pub steps: u16,
    pub step_size: f32,
    pub jitter: f32,
    pub thickness: f32,
    pub brightness: f32,
    pub boost_threshold: f32,
    pub boost: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeFancyWater {
    pub waves_height_offset: f32,
    pub waves_normal_jitter: f32,
    pub reflection_distance_effect: f32,
    pub edge_shape_effect: f32,
    pub edge_hardness: f32,
    pub debris_wobble: f32,
    pub debris_oilyness: f32,
    pub cube_intensity: f32,
    pub environment_brightness: f32,
    pub cube_roughness: [f32; 2],
    pub triplanar_caustics: bool,
    pub specular_normal_multiple: f32,
    pub specular_bloom_threshold: f32,
    pub specular_bloom_strength: f32,
    pub ssr: Option<NativeWaterSsr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeFlowWater {
    pub flow_map: usize,
    pub noise_map: usize,
    pub world_position_scale: f32,
    pub world_uv_scale: f32,
    pub normal_uv_scale: f32,
    pub noise_uv_scale: f32,
    pub time_scale: f32,
    pub phase_interval: f32,
    pub scroll_distance: f32,
    pub lerp_exponent: f32,
    pub noise_strength: f32,
    pub bump_strength: f32,
    pub refraction_amount: f32,
    pub clip_adjustment: f32,
    pub depth_start: f32,
    pub depth_end: f32,
    pub refraction_tint: [f32; 3],
    pub reflection_direction: [f32; 3],
    pub reflection_color: [f32; 3],
    pub reflection_power: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum NativeWaterShader {
    Fancy(NativeFancyWater),
    Flow(NativeFlowWater),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeWaterSkyboxFade {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub range: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeWaterFoamCaustics {
    pub foam_texture: Option<usize>,
    pub debris_normal_texture: Option<usize>,
    pub caustics_enabled: bool,
    pub caustics_strength: f32,
    pub foam_scale: f32,
    pub foam_depth: f32,
    pub foam_range: [f32; 2],
    pub foam_wobble: f32,
    pub foam_color: [f32; 3],
    pub debris_normal_strength: f32,
    pub caustic_uv_scale: f32,
    pub caustic_distortion: f32,
    pub caustic_sharpness: f32,
    pub caustic_depth_falloff: f32,
    pub caustic_shadow_cutoff: f32,
    pub caustics_tint: [f32; 3],
}

/// Complete Source 2 water surface shading parameters (`csgo_water_fancy` / `csgo_water`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeWater {
    pub waves: usize,
    pub shader: NativeWaterShader,
    pub debris: Option<usize>,
    pub foam_caustics: Option<NativeWaterFoamCaustics>,
    pub refraction_limit: Option<f32>,
    pub depth: f32,
    pub plane_offset: f32,
    pub glossiness: f32,
    pub max_depth: f32,
    pub fog_color: [f32; 3],
    pub fog_strength: f32,
    pub decay_color: [f32; 3],
    pub decay_strength: f32,
    pub fog_shadow_strength: f32,
    pub darkening: f32,
    pub wave_scale: [f32; 2],
    pub direction: f32,
    pub speed: f32,
    pub iterations: u8,
    pub frequency_weights: [f32; 3],
    pub phase_offset: f32,
    pub sharpness: f32,
    pub normal_strength: f32,
    pub roughness: [f32; 2],
    pub debris_range: [f32; 2],
    pub debris_scale: f32,
    pub debris_sharpness: f32,
    pub debris_reflectance: f32,
    pub debris_tint: [f32; 3],
    pub reflectance: f32,
    pub fresnel_exponent: f32,
    pub specular_power: f32,
    pub skybox_fade: Option<NativeWaterSkyboxFade>,
}
