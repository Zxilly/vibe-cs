//! What a scene says about shading beyond one base colour: blended layers,
//! water, atlas animation and baked lighting. Each type is written into the
//! manifest as it stands. `T` stands for a texture: what the encoder is given
//! (a source path, or the pixels of a lightmap) on the way in, an index into the
//! manifest's textures on the way out.
use serde::{Deserialize, Serialize};

use crate::{map_render::material::MapMaterialEffects, material::LayerOcclusion};

mod lighting;

pub(crate) use lighting::{
    ACTOR_GRID_MAX_CELLS, ACTOR_GRID_MAX_EDGE, ActorLighting, Atmosphere, Bloom, ColorCorrection,
    Exposure, ExposureMetering, FogLayer, Lighting, Lightmap, LocalIbl, REFLECTION_EDGE,
    REFLECTION_MAX_PROBES, REFLECTION_MAX_SLICES, REFLECTION_MIPS, ReflectionProbe, SunShadow,
    Tonemap, lut_bytes, reflection_columns,
};

/// `[a, b, tx, c, d, ty]`: `u' = a*u + b*v + tx`, `v' = c*u + d*v + ty`, applied
/// to the raw coordinate set.
pub(crate) type Affine = [f32; 6];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TwoTexture<T> {
    pub(crate) texture: T,
    pub(crate) primary_uv: Affine,
    pub(crate) secondary_uv: Affine,
    pub(crate) offset_rate: Option<[f32; 2]>,
}
/// Three rows of four: `out.r = m0*r + m1*g + m2*b + m3`, and so on.
pub(crate) type ColorMatrix = [f32; 12];

/// Linear shading inputs, ordered with the authored blend. Normal RG is a
/// hemi-octahedral tangent normal; B is the roughness of the same sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SurfaceLayer<T> {
    pub(crate) normal_roughness: Option<T>,
    pub(crate) normal_uv: Affine,
    pub(crate) normal_uv_set: u8,
    pub(crate) occlusion: Option<T>,
    pub(crate) occlusion_channel: OcclusionChannel,
    pub(crate) occlusion_uv: Affine,
    pub(crate) occlusion_uv_set: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OcclusionChannel {
    R,
    B,
    A,
}

impl<T> SurfaceLayer<T> {
    pub(crate) fn coordinates(&self) -> impl Iterator<Item = (u8, Affine)> {
        self.normal_roughness
            .iter()
            .map(|_| (self.normal_uv_set, self.normal_uv))
            .chain(
                self.occlusion
                    .iter()
                    .map(|_| (self.occlusion_uv_set, self.occlusion_uv)),
            )
    }
}

/// What a texture of a blend or water material may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// BC1, BC3, BC7 or RGBA.
    Colour,
    /// Also a single channel, which some blend masks are.
    ColourOrMask,
}

/// A second (and third) layer over the material's own colour, which is layer 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Blend<T> {
    /// Layers weighted by their height maps and the vertex paint.
    Height {
        new_blending: bool,
        /// Linear; what vertex paint colour is mixed into.
        color_tint: [f32; 3],
        model_tint_amount: f32,
        /// One to three, layer 1 first.
        layers: Vec<HeightLayer<T>>,
        overlay: Option<ColorOverlay<T>>,
    },
    /// Two layers weighted by the vertex paint and a blend modulation mask.
    Mask {
        layer2: T,
        layer1_uv: Affine,
        layer2_uv: Affine,
        /// Linear.
        tint1: [f32; 3],
        tint2: [f32; 3],
        /// Absent when the paint alone is the weight.
        mask: Option<BlendMask<T>>,
    },
    /// A texture on the second coordinate set, multiplied or laid over.
    Decal { texture: T, multiply: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HeightLayer<T> {
    pub(crate) texture: T,
    pub(crate) height: T,
    #[serde(flatten)]
    pub(crate) params: LayerParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LayerParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) distance_softness: Option<f32>,
    /// 0 biplanar, 1 the first coordinate set, 2 the second.
    pub(crate) uv_set: u8,
    pub(crate) uv: Affine,
    /// Colour correction where the tint mask is zero; absent is none.
    pub(crate) correct: Option<ColorMatrix>,
    /// Correction and tint where the tint mask is one.
    pub(crate) tinted: ColorMatrix,
    /// Contrast and brightness of the height texture's tint mask.
    pub(crate) tint_mask: [f32; 2],
    pub(crate) model_tint: bool,
    pub(crate) vertex_color_mode: u8,
    pub(crate) height_scale: f32,
    pub(crate) height_zero: f32,
    pub(crate) softness: f32,
    pub(crate) mask_with_height: f32,
    pub(crate) underlying: f32,
    pub(crate) color_overlay: f32,
    pub(crate) color_replace: f32,
    pub(crate) facing: Option<Facing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) border_roughness: Option<crate::material::LayerBorder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) occlusion: Option<LayerOcclusion>,
}

/// Limits a layer to surfaces that face a direction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Facing {
    /// Source space.
    pub(crate) direction: [f32; 3],
    pub(crate) spread: f32,
    pub(crate) softness: f32,
}

/// One colour variation texture shared by the layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ColorOverlay<T> {
    pub(crate) texture: T,
    #[serde(flatten)]
    pub(crate) params: OverlayParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverlayParams {
    pub(crate) uv_set: u8,
    pub(crate) uv: Affine,
    pub(crate) layer_strength: [f32; 3],
    pub(crate) mask_strength: [f32; 3],
    pub(crate) darkness: f32,
    pub(crate) brightness: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BlendMask<T> {
    pub(crate) texture: T,
    #[serde(flatten)]
    pub(crate) params: MaskParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct MaskParams {
    pub(crate) channel: Channel,
    pub(crate) uv: Affine,
    pub(crate) softness: Softness,
    pub(crate) border: Option<Border>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Channel {
    R,
    G,
    A,
}

/// How wide the transition between the two layers is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "camelCase")]
pub(crate) enum Softness {
    Constant { value: f32 },
    MaskRed,
    PaintAlpha,
}

/// A tint along the transition, on layer 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Border {
    pub(crate) offset: f32,
    pub(crate) softness: f32,
    pub(crate) strength: f32,
    /// Linear.
    pub(crate) tint: [f32; 3],
}

/// A water surface. Its colour comes from these, not from a base texture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Water<T> {
    /// Normal and height of the waves, linear.
    pub(crate) waves: T,
    pub(crate) shader: crate::material::WaterShader<T>,
    /// Floating debris, with its height in alpha.
    pub(crate) debris: Option<T>,
    #[serde(flatten)]
    pub(crate) params: WaterParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaterParams {
    /// Median measured depth, in Source units.
    pub(crate) depth: f32,
    /// Authored offset used for view-dependent displacement and refraction.
    pub(crate) plane_offset: f32,
    /// Cubemap glossiness, independent of the painted wave roughness.
    pub(crate) glossiness: f32,
    /// In hundreds of units.
    pub(crate) max_depth: f32,
    /// Linear.
    pub(crate) fog_color: [f32; 3],
    pub(crate) fog_strength: f32,
    /// As stored.
    pub(crate) decay_color: [f32; 3],
    pub(crate) decay_strength: f32,
    pub(crate) fog_shadow_strength: f32,
    pub(crate) darkening: f32,
    pub(crate) wave_scale: [f32; 2],
    pub(crate) direction: f32,
    pub(crate) speed: f32,
    /// 1 to 4 wave octaves.
    pub(crate) iterations: u8,
    pub(crate) frequency_weights: [f32; 3],
    pub(crate) phase_offset: f32,
    pub(crate) sharpness: f32,
    pub(crate) normal_strength: f32,
    pub(crate) roughness: [f32; 2],
    pub(crate) debris_range: [f32; 2],
    pub(crate) debris_scale: f32,
    pub(crate) debris_sharpness: f32,
    pub(crate) debris_reflectance: f32,
    /// Linear.
    pub(crate) debris_tint: [f32; 3],
    pub(crate) reflectance: f32,
    pub(crate) fresnel_exponent: f32,
    pub(crate) specular_power: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skybox_fade: Option<WaterSkyboxFade>,
}

/// The full-size water's transition into the 3D skybox copy, in Source XY.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct WaterSkyboxFade {
    pub(crate) min: [f32; 2],
    pub(crate) max: [f32; 2],
    pub(crate) range: f32,
}

/// A sprite atlas stepped through in time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Animation {
    /// Columns and rows.
    pub(crate) grid: [u32; 2],
    pub(crate) frames: u32,
    pub(crate) frame_seconds: f32,
    pub(crate) offset_seconds: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MapMaterialResponse<T> {
    pub(crate) effects: MapMaterialEffects<T>,
    pub(crate) metalness: f32,
    pub(crate) reflectance: Option<f32>,
    pub(crate) metalness_texture: bool,
    pub(crate) specular: [bool; 2],
    pub(crate) ambient_occlusion_scale: f32,
    pub(crate) glass: Option<Glass<T>>,
    pub(crate) parallax: Option<Parallax<T>>,
    pub(crate) detail: Vec<Detail<T>>,
    pub(crate) water_refraction_limit: Option<f32>,
}

/// CS2's complex detail uses a blend mask; environment detail is per layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Detail<T> {
    pub(crate) layer: u8,
    pub(crate) color: Option<T>,
    pub(crate) normal: Option<T>,
    pub(crate) mask: Option<T>,
    pub(crate) mode: DetailMode,
    pub(crate) uv: Affine,
    pub(crate) uv_set: u8,
    pub(crate) mask_uv_set: u8,
    pub(crate) strength: f32,
    pub(crate) blend_factor: f32,
    pub(crate) blend_to_full: f32,
    pub(crate) gamma22: bool,
    pub(crate) tint: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DetailMode {
    Mod2x,
    Overlay,
    Normal,
    OverlayNormal,
    Environment,
    Lightmapped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Glass<T> {
    pub(crate) tint: Option<T>,
    pub(crate) opacity_range: [f32; 2],
    pub(crate) refract_min_roughness: f32,
    pub(crate) model_tint_amount: f32,
    pub(crate) opaque_cubemap_refraction: bool,
    pub(crate) fog_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Parallax<T> {
    pub(crate) mask: T,
    pub(crate) layers: [ParallaxLayer<T>; 2],
    pub(crate) emissive_fresnel: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ParallaxLayer<T> {
    pub(crate) color: T,
    pub(crate) offset: f32,
    pub(crate) refraction: f32,
    pub(crate) blur: [f32; 2],
    pub(crate) emissive: [f32; 3],
}

impl<T> MapMaterialResponse<T> {
    pub(crate) fn textures(&self) -> impl Iterator<Item = (&T, Slot)> {
        self.glass
            .iter()
            .filter_map(|glass| glass.tint.as_ref())
            .map(|tint| (tint, Slot::Colour))
            .chain(self.parallax.iter().flat_map(|parallax| {
                [
                    (&parallax.mask, Slot::ColourOrMask),
                    (&parallax.layers[0].color, Slot::Colour),
                    (&parallax.layers[1].color, Slot::Colour),
                ]
            }))
    }
}
