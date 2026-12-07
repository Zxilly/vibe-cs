//! Direct in-memory Source 2 map scene representation for the native Rust `wgpu` renderer.
//!
//! Eliminates browser-oriented quantization (`f32 -> u16`), JSON manifest serialization,
//! flat binary container copying, and CRC32 framing: geometry, compressed BC textures,
//! baked lighting, probes, local IBL, PVS visibility, ambient effects, and full material
//! shader data flow directly from VPK parsing in `crates/source-assets` into `crates/renderer`.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::{
    BRDF_EDGE, cluster,
    shading::{
        ActorLighting, Animation, Atmosphere, Blend, Bloom, Border, Channel, ColorMatrix,
        DetailMode, Exposure, ExposureMetering, Facing, FogLayer, Lighting, LocalIbl,
        OcclusionChannel, REFLECTION_EDGE, Softness, SunShadow, WaterSkyboxFade,
        reflection_columns,
    },
};
use crate::{
    AlphaMode, BatchLight, MapRenderBatch, VtexEncoding, VtexMip, VtexMipChain,
    map_light_probes::{NativeActorLightingGrid, NativeActorProbes, NativeProbeVolume},
    map_render::{
        DrawMembership, WorldVisibility,
        ambient::{
            MapAmbientBundle, MapParticleEmitter, MapParticleKind, MapRopeSegment, MapWind,
        },
        lighting::{BakedLocalLight, BakedLocalLightKind, BakedLocalLightShape},
        sky::effects::{
            SkyEffectAddress, SkyEffectBlend, SkyEffectFade, SkyEffectFeather, SkyEffectLayer,
            SkyEffectMask, SkyEffectsBundle,
        },
        visibility,
    },
    material::{
        FoliageNoise, FoliageWind, LayerBorder, LayerOcclusion, SelfIllumParams,
        TransmissiveParams, WaterFoamCausticsParams, WaterShader, Wetness, srgb_to_linear,
    },
};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone)]
pub struct NativeMip {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct NativeTexture {
    pub encoding: Encoding,
    pub mips: Vec<NativeMip>,
}

// ── Material & shader types ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq)]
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeFacing {
    pub direction: [f32; 3],
    pub spread: f32,
    pub softness: f32,
}

/// Border color tint and blend mode along a height-layer transition.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeBorderColor {
    pub tint: [f32; 3],
    pub mode: u8,
}

/// Roughness and color effects along a height-layer boundary.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeLayerSurface {
    /// Normal combine/replace, then roughness combine/replace.
    pub composition: [f32; 4],
    #[serde(default)]
    pub bevel: Option<NativeLayerBevel>,
}

/// Per-layer environment AO levels, combine/replace weights, and surface/bevel settings.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct NativeLayerOcclusion {
    pub levels: [f32; 3],
    pub combine: f32,
    pub replace: f32,
    #[serde(default)]
    pub surface: Option<NativeLayerSurface>,
}

/// Shared color variation overlay across height-blend layers.
#[derive(Debug, Clone, Copy, PartialEq)]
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NativeSoftness {
    Constant { value: f32 },
    MaskRed,
    PaintAlpha,
}

/// Linear border tint along a mask-blend transition (layer 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeBorder {
    pub offset: f32,
    pub softness: f32,
    pub strength: f32,
    pub tint: [f32; 3],
}

/// Complete mask modulation parameters for [`NativeBlend::Mask`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeBlendMask {
    pub texture: usize,
    /// `0 = R`, `1 = G`, `3 = A`.
    pub channel: u8,
    pub uv: [f32; 6],
    pub softness: NativeSoftness,
    pub border: Option<NativeBorder>,
}

#[derive(Debug, Clone, PartialEq)]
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
#[derive(Debug, Clone, PartialEq)]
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeTwoTexture {
    pub texture: usize,
    pub primary_uv: [f32; 6],
    pub secondary_uv: [f32; 6],
    pub offset_rate: Option<[f32; 2]>,
}

/// Sprite atlas animation parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeAnimation {
    pub grid: [u32; 2],
    pub frames: u32,
    pub frame_seconds: f32,
    pub offset_seconds: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeWaterSsr {
    pub steps: u16,
    pub step_size: f32,
    pub jitter: f32,
    pub thickness: f32,
    pub brightness: f32,
    pub boost_threshold: f32,
    pub boost: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NativeWaterShader {
    Fancy(NativeFancyWater),
    Flow(NativeFlowWater),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeWaterSkyboxFade {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub range: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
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
#[derive(Debug, Clone, PartialEq)]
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

/// `csgo_glass` transmission and roughness parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeGlass {
    pub tint: Option<usize>,
    pub opacity_range: [f32; 2],
    pub roughness: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeParallaxLayer {
    pub color: usize,
    pub offset: f32,
    pub refraction: f32,
    pub blur: [f32; 2],
    pub emissive: [f32; 3],
}

/// `csgo_simple_3layer_parallax` interior/window parallax parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeParallax {
    pub mask: usize,
    pub layers: [NativeParallaxLayer; 2],
    pub emissive_fresnel: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeDetailMode {
    Mod2x,
    Overlay,
    Normal,
    OverlayNormal,
    Environment,
    Lightmapped,
}

impl From<DetailMode> for NativeDetailMode {
    fn from(mode: DetailMode) -> Self {
        match mode {
            DetailMode::Mod2x => Self::Mod2x,
            DetailMode::Overlay => Self::Overlay,
            DetailMode::Normal => Self::Normal,
            DetailMode::OverlayNormal => Self::OverlayNormal,
            DetailMode::Environment => Self::Environment,
            DetailMode::Lightmapped => Self::Lightmapped,
        }
    }
}

/// Detail texture/normal layer attached to a material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeDetail {
    pub layer: u8,
    pub color: Option<usize>,
    pub normal: Option<usize>,
    pub mask: Option<usize>,
    pub mode: NativeDetailMode,
    pub uv: [f32; 6],
    pub uv_set: u8,
    pub mask_uv_set: u8,
    pub strength: f32,
    pub blend_factor: f32,
    pub blend_to_full: f32,
    pub gamma22: bool,
    pub tint: [f32; 3],
}

/// Self-illumination parameters (`csgo_complex` / `csgo_vertexlitgeneric`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeSelfIllum {
    pub mask_texture: Option<usize>,
    pub tint: [f32; 3],
    pub brightness: f32,
    pub scale: f32,
    pub albedo_factor: f32,
    pub scroll_speed: [f32; 2],
    pub use_secondary_uv: bool,
}

/// Backface light transmission parameters (`csgo_foliage` / `csgo_complex`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeTransmissive {
    pub texture: Option<usize>,
    pub use_albedo: bool,
    pub disable_shadows: bool,
}

/// Foliage normal/roughness and vertex lighting overrides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeFoliageSurface {
    pub normal_roughness: [f32; 3],
    pub vertex_lighting: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeFoliageNoise {
    pub scale: [f32; 3],
    pub speed: [f32; 3],
    pub strength: f32,
    pub falloff: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NativeFoliageWind {
    Sway {
        sway: [f32; 4],
        flutter: [f32; 4],
    },
    Noise {
        layers: [NativeFoliageNoise; 2],
        use_env_wind: bool,
    },
}

/// 3D RGBA8 foliage wind noise volume referenced by [`NativeFoliage::noise_volume`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeFoliageVolume {
    pub dimensions: [u32; 3],
    pub data: Vec<u8>,
}

/// Complete foliage shader data (`csgo_foliage`).
#[derive(Debug, Clone, PartialEq)]
pub struct NativeFoliage {
    pub surface: Option<NativeFoliageSurface>,
    /// Index into [`NativeMapScene::foliage_volumes`].
    pub noise_volume: Option<usize>,
    pub wind: Option<NativeFoliageWind>,
    pub alpha_cutoffs: Vec<f32>,
    pub alpha_edge_strength: Option<f32>,
    pub transmissive: Option<NativeTransmissive>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeWetHeight {
    pub texture: usize,
    pub uv: [f32; 6],
    pub uv_set: u8,
    pub scale: f32,
    pub zero: f32,
}

/// Environment wetness / puddle parameters (`F_WETNESS`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeWetness {
    pub waves: usize,
    pub height: Option<NativeWetHeight>,
    pub darkening: [f32; 3],
    pub sediment_tint: [f32; 3],
    pub sediment_opacity: f32,
    pub sediment_height: f32,
    pub puddle_height: f32,
    pub puddle_strength: f32,
    pub puddle_softness: f32,
    pub puddle_roughness: f32,
    pub edge_strength: f32,
    pub edge_spread: f32,
    pub edge_softness: f32,
    pub sheen_strength: f32,
    pub horizontal_tolerance: f32,
    pub underlying_height_influence: f32,
    pub rain_strength: f32,
    pub ripple_strength: f32,
    pub vertical_puddles: bool,
    pub adjust_height: bool,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent Source 2 material switches"
)]
pub struct NativeMaterial {
    pub shader: String,
    pub texture: Option<usize>,
    pub tint: [f32; 3],
    pub model_tint_amount: f32,
    pub tint_mask: Option<usize>,
    pub normal0: Option<(usize, [f32; 6], u8)>,
    pub normal1: Option<usize>,
    pub normal1_uv: Option<([f32; 6], u8)>,
    pub normal2: Option<(usize, [f32; 6], u8)>,
    /// Baked material ambient occlusion: `(tex_idx, uv_affine, uv_set, channel)` where channel is `0=R, 2=B, 3=A`.
    pub ao0: Option<(usize, [f32; 6], u8, u8)>,
    pub ao1: Option<(usize, [f32; 6], u8, u8)>,
    pub ao2: Option<(usize, [f32; 6], u8, u8)>,
    /// Up to 3 linear surface layers (`normal_roughness` + `occlusion`) matching the authored blend order.
    pub surface_layers: Vec<NativeSurfaceLayer>,
    /// Environment AO levels & bevel/composition data for layers 0..=2.
    pub environment_ao: Vec<NativeLayerOcclusion>,
    pub alpha: NativeAlphaMode,
    pub alpha_cutoff: f32,
    /// Coverage-matched alpha cutout thresholds per mip level (beginning at mip 0).
    pub alpha_cutoffs: Vec<f32>,
    pub alpha_edge_strength: Option<f32>,
    pub opacity: f32,
    pub two_sided: bool,
    pub dont_flip_backface_normals: bool,
    pub no_shadow_cast: bool,
    pub uv_scale: [f32; 2],
    pub uv_offset: [f32; 2],
    pub unlit: bool,
    pub is_water: bool,
    pub metalness: f32,
    /// Base texture index whose alpha channel encodes per-texel metalness when `F_METALNESS_TEXTURE` is enabled.
    pub metalness_texture: Option<usize>,
    pub reflectance: f32,
    pub blend: Option<NativeBlend>,
    /// Full mask modulation parameters (`uv`, `softness`, `border`) for [`NativeBlend::Mask`].
    pub blend_mask: Option<NativeBlendMask>,
    /// Shared color variation overlay for [`NativeBlend::Height`].
    pub blend_color_overlay: Option<NativeColorOverlay>,
    pub two_texture: Option<NativeTwoTexture>,
    pub scroll: [f32; 2],
    pub animation: Option<NativeAnimation>,
    pub water: Option<NativeWater>,
    pub glass: Option<NativeGlass>,
    pub parallax: Option<NativeParallax>,
    pub details: Vec<NativeDetail>,
    pub self_illum: Option<NativeSelfIllum>,
    pub foliage: Option<NativeFoliage>,
    pub transmissive: Option<NativeTransmissive>,
    pub wetness: Option<NativeWetness>,
}

// ── Geometry, visibility & dynamic prop types ───────────────────────────────────────────

/// Tighter world-space culling bounds for a consecutive index range within a batch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeBatchSection {
    pub index_count: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Consecutive index range sharing a set of PVS visibility clusters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeVisibilityRun {
    pub end_index: u32,
    pub membership_offset: u32,
    pub membership_count: u32,
}

/// Source 2 voxel visibility octree (`world_visibility.vvis` VXVS) and cluster membership arena.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeVisibility {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub grid_size: f32,
    pub cluster_count: usize,
    pub row_bytes: usize,
    pub row_count: usize,
    pub sky_cluster: usize,
    pub sun_cluster: usize,
    pub nodes: Vec<[u32; 2]>,
    pub regions: Vec<[u32; 2]>,
    pub masks: Vec<u64>,
    pub rows: Vec<u8>,
    pub enclosed_lists: Vec<[u32; 2]>,
    pub enclosed_clusters: Vec<u16>,
    pub memberships: Vec<u16>,
}

#[derive(Debug, Clone)]
pub struct NativeBatch {
    pub material: usize,
    pub overlay: bool,
    pub order: i32,
    pub distance_fade: Option<[f32; 5]>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub uvs2: Vec<[f32; 2]>,
    pub lightmap_uvs: Vec<[f32; 2]>,
    pub tints: Vec<[u8; 4]>,
    pub vlight: Vec<[u8; 4]>,
    pub paint: Vec<[u8; 4]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub sections: Vec<NativeBatchSection>,
    pub visibility_runs: Vec<NativeVisibilityRun>,
    pub has_lightmap: bool,
    pub has_vertex_light: bool,
}

#[derive(Debug, Clone)]
pub struct NativeDynamicProp {
    pub entity_index: usize,
    pub hammer_unique_id: Option<String>,
    pub kind: DynamicPropKind,
    pub classname: String,
    pub name: Option<String>,
    pub model: Option<String>,
    pub pivot_origin: [f32; 3],
    pub initial_angles: [f32; 3],
    pub initially_visible: bool,
    pub health: Option<f64>,
    pub spawnflags: Option<u32>,
    pub distance: Option<f64>,
    pub batches: Vec<NativeBatch>,
}

// ── Lighting, IBL, post-processing, fog & sky types ─────────────────────────────────────

#[derive(Debug, Clone)]
pub struct NativeLightmap {
    pub irradiance: usize,
    pub directional: Option<usize>,
    pub shadow: usize,
    pub shadow_mask: [f32; 4],
    pub uv_scale: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeTonemap {
    pub p: f32,
    pub q: f32,
    pub r: f32,
    pub s: f32,
    pub u: f32,
    pub scale: f32,
    pub white: f32,
    pub gain: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeSunShadow {
    pub cast_shadows: bool,
    pub angular_diameter: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeExposureMetering {
    pub min_shadow_lum: f32,
    pub max_shadow_lum: f32,
    pub min_highlight_lum: f32,
    pub max_highlight_lum: f32,
    pub exposure_bias_shadows: f32,
    pub exposure_bias_highlights: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeExposure {
    pub enabled: bool,
    pub min: f32,
    pub max: f32,
    pub speed_up: f32,
    pub speed_down: f32,
    pub bias_scale: f32,
    pub compensation: f32,
    pub metering: Option<NativeExposureMetering>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeBloom {
    pub add_strength: f32,
    pub screen_strength: f32,
    pub blur_strength: f32,
    pub threshold: f32,
    pub threshold_width: f32,
    pub skybox_strength: Option<f32>,
    pub start_value: Option<f32>,
    pub blend_mode: Option<u8>,
    pub weights: [f32; 5],
    pub tints: [[f32; 3]; 5],
}

/// Tightly packed RGBA8888 3D color-grading LUT. X (red) varies fastest, then Y (green), then Z (blue).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeColorLut {
    pub size: usize,
    pub data: Vec<u8>,
}

/// Source 2 split-sum GGX environment BRDF lookup table (`textures/dev/brdf_lut.vtex`),
/// `edge x edge` tightly packed `RG16F` (4 bytes per texel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBrdfLut {
    pub edge: u32,
    pub data: Vec<u8>,
}

/// One mip level of the prefiltered HDR octahedral reflection probe atlas (`RGB9_E5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeIblMip {
    pub width: u32,
    pub height: u32,
    pub tile_edge: u32,
    /// Little-endian packed `RGB9_E5` texels (`width * height * 4` bytes).
    pub data: Vec<u8>,
}

/// One oriented parallax-corrected local reflection probe box.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeReflectionProbe {
    pub slice: u16,
    pub origin: [f32; 3],
    pub rows: [[f32; 3]; 3],
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub projection_mins: [f32; 3],
    pub projection_maxs: [f32; 3],
    pub edge_fade: [f32; 3],
    pub priority: i32,
    /// Band 0+1 diffuse cosine-lobe luminance SH normalization coefficients in Source space.
    pub normalization: Option<[f32; 4]>,
}

/// Spatial acceleration grid mapping 3D Source-space cells to sorted reflection probe indices.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeIblLookupGrid {
    pub origin: [f32; 3],
    pub cell_size: f32,
    pub dimensions: [u32; 3],
    /// Per-cell `[offset, count]` into [`Self::probe_indices`], indexed as `x + dx * (y + dy * z)`.
    pub cells: Vec<[u32; 2]>,
    /// Deduplicated flat list of indices into [`NativeLocalIbl::probes`].
    pub probe_indices: Vec<u16>,
}

/// Complete local IBL reflection atlas, probe OBBs, spatial lookup grid, and environment BRDF LUT.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeLocalIbl {
    pub slices: u16,
    pub columns: u32,
    pub tile_edge: u32,
    pub mips: Vec<NativeIblMip>,
    pub probes: Vec<NativeReflectionProbe>,
    pub lookup_grid: NativeIblLookupGrid,
    pub environment_brdf: Option<NativeBrdfLut>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeLocalLightKind {
    Barn,
    Omni,
    Rect,
    Spot,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeLocalLightShape {
    pub width: f32,
    pub height: f32,
    pub inverse_near: f32,
    pub shear: [f32; 2],
    pub soft_x: f32,
    pub soft_y: f32,
    pub skirt: f32,
    pub skirt_near: f32,
    pub roundness: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub angle_segment_half_length: f32,
}

/// Decoded RGBA8 projection cookie texture for a barn/rect local light.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeLightCookie {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

/// Stationary or dynamic Source 2 local light (`light_barn`, `light_omni2`, `light_rect`, `light_spot`).
#[derive(Debug, Clone, PartialEq)]
pub struct NativeLocalLight {
    pub kind: NativeLocalLightKind,
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub color: [f32; 3],
    pub lumens: Option<f32>,
    pub range: f32,
    pub falloff: [f32; 3],
    pub shape_size: NativeLocalLightShape,
    pub baked_shadow_index: Option<u8>,
    pub min_roughness: f32,
    pub distance_fade: Option<[f32; 2]>,
    pub priority: Option<i32>,
    pub render_diffuse: bool,
    pub render_specular: bool,
    /// Rows of the world-to-illumination-box clip transform, with translation in W.
    pub illumination: Option<[[f32; 4]; 3]>,
    pub cookie: Option<String>,
    pub cookie_texture: Option<NativeLightCookie>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeFogLayer {
    pub enabled: bool,
    pub start: f32,
    pub end: f32,
    pub max_opacity: f32,
    pub color: [f32; 3],
    pub height: Option<[f32; 3]>,
    pub exponent: f32,
    pub lod: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeAtmosphere {
    pub gradient: Option<NativeFogLayer>,
    pub cubemap: Option<NativeFogLayer>,
    pub fog_backdrop: Option<NativeBackdrop>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeWetWeather {
    pub coverage: f32,
    pub drying: f32,
    pub rain: f32,
    pub ripples: f32,
    pub direction: f32,
}

#[derive(Debug, Clone)]
pub struct NativeLighting {
    pub sun_direction: [f32; 3],
    pub sun_color: [f32; 3],
    pub sun_shadow: Option<NativeSunShadow>,
    pub sky_color: [f32; 3],
    pub ground_color: [f32; 3],
    pub exposure: f32,
    pub exposure_params: NativeExposure,
    pub tonemap: NativeTonemap,
    pub bloom: Option<NativeBloom>,
    pub color_correction: Option<NativeColorLut>,
    pub local_ibl: Option<NativeLocalIbl>,
    pub environment_brdf: Option<NativeBrdfLut>,
    pub baked_local_lights: Vec<NativeLocalLight>,
    pub fog: NativeAtmosphere,
    pub wet_weather: Option<NativeWetWeather>,
    pub lightmap: Option<NativeLightmap>,
    pub has_light_probes: bool,
    pub actor_probes: Option<NativeActorProbes>,
}

// ── Skybox effects & ambient entities ───────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSkyEffectAddress {
    Repeat,
    Mirror,
    Clamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSkyEffectBlend {
    Translucent,
    Additive,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeSkyEffectMask {
    pub texture: Option<usize>,
    pub pan_speed: [f32; 2],
    pub scale: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeSkyEffectFade {
    pub min: f32,
    pub max: f32,
    pub falloff: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeSkyEffectFeather {
    pub distance: f32,
    pub falloff: f32,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent sky effect shader switches"
)]
pub struct NativeSkyEffectParams {
    pub color_texture: Option<usize>,
    pub masks: [NativeSkyEffectMask; 3],
    pub tint_mask: Option<usize>,
    pub address: [NativeSkyEffectAddress; 2],
    pub color_scroll: [f32; 2],
    pub color_boost: f32,
    pub color_tint: [f32; 3],
    pub opacity_scale: f32,
    pub fresnel: NativeSkyEffectFade,
    pub fresnel_exponent: f32,
    pub fade: NativeSkyEffectFade,
    pub fade_distance: f32,
    pub fog_enabled: bool,
    pub blend: NativeSkyEffectBlend,
    pub two_sided: bool,
    pub flip_backface_normals: bool,
    pub depth_test: bool,
    pub depth_feather: Option<NativeSkyEffectFeather>,
}

#[derive(Debug, Clone)]
pub struct NativeSkyEffectLayer {
    pub material: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub tints: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub render_order: i32,
    pub params: NativeSkyEffectParams,
}

#[derive(Debug, Clone, Default)]
pub struct NativeSkyEffects {
    pub layers: Vec<NativeSkyEffectLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeParticleKind {
    Rain,
    Waterfall,
    Steam,
    DustMotes,
    DustFog,
    PaperDevil,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NativeParticleEmitter {
    pub position: [f32; 3],
    pub angles: [f32; 3],
    pub effect_name: String,
    pub kind: NativeParticleKind,
    pub bounds: Option<[[f32; 3]; 2]>,
    pub scale: [f32; 3],
    pub tint: [f32; 3],
    pub start_active: bool,
    pub velocity: Option<[f32; 3]>,
    pub texture: Option<String>,
    pub snapshot: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NativeRopeSegment {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub slack: f32,
    pub width: f32,
    pub radius_scales: [[f32; 2]; 2],
    pub color: [f32; 3],
    pub node_colors: [[f32; 3]; 2],
    pub material: Option<String>,
    pub subdivisions: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeWind {
    pub direction: [f32; 3],
    pub min_speed: f32,
    pub max_speed: f32,
    pub gust_interval: [f32; 2],
    pub gust_speed: [f32; 2],
    pub gust_duration: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeAmbient {
    pub emitters: Vec<NativeParticleEmitter>,
    pub ropes: Vec<NativeRopeSegment>,
    pub wind: Option<NativeWind>,
}

#[derive(Debug, Clone)]
pub struct NativeSky {
    pub reference: [f32; 3],
    pub camera: SkyCamera,
    pub sun_direction: [f32; 3],
    pub sun_color: [f32; 3],
    pub fog: NativeAtmosphere,
    pub fog_backdrop: Option<NativeBackdrop>,
    pub batches: Vec<NativeBatch>,
    pub effects: NativeSkyEffects,
    pub ambient: NativeAmbient,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NativeBackdrop {
    pub size: u32,
    pub levels: Vec<Vec<u8>>,
    pub intensity: [f32; 3],
    pub shader: Option<[f32; 3]>,
    pub yaw: f32,
}

/// Complete in-memory Source 2 map scene ready for direct GPU upload by `vibe-cs-renderer`.
#[derive(Debug)]
pub struct NativeMapScene {
    pub textures: Vec<NativeTexture>,
    pub foliage_volumes: Vec<NativeFoliageVolume>,
    pub materials: Vec<NativeMaterial>,
    pub batches: Vec<NativeBatch>,
    pub visibility: Option<NativeVisibility>,
    pub dynamic_props: Vec<NativeDynamicProp>,
    pub lighting: NativeLighting,
    pub sky: Option<NativeSky>,
    pub backdrop: Option<NativeBackdrop>,
    pub ambient: NativeAmbient,
    pub report: super::MapSceneReport,
}

// ── Shared internal geometry/asset descriptors used by `map_render` & `gather` ──────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DynamicPropKind {
    Breakable,
    RotatingDoor,
}

#[derive(Debug)]
pub(crate) struct DynamicProp<G> {
    pub(crate) identity: DynamicPropIdentity,
    pub(crate) geometry: G,
}

#[derive(Debug)]
pub(crate) struct DynamicPropIdentity {
    pub(crate) entity_index: usize,
    pub(crate) hammer_unique_id: Option<String>,
    pub(crate) kind: DynamicPropKind,
    pub(crate) classname: String,
    pub(crate) name: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) pivot_origin: [f32; 3],
    pub(crate) initial_angles: [f32; 3],
    pub(crate) initially_visible: bool,
    pub(crate) health: Option<f64>,
    pub(crate) spawnflags: Option<u32>,
    pub(crate) distance: Option<f64>,
}

/// `sky position = (camera position - reference) / scale + origin`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SkyCamera {
    pub origin: [f32; 3],
    pub scale: f32,
}

#[derive(Debug, PartialEq)]
pub(crate) struct LightmapImage {
    pub(crate) encoding: Encoding,
    pub(crate) level: VtexMip,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SceneBackdrop {
    pub(crate) size: u32,
    pub(crate) levels: Vec<Vec<u8>>,
    pub(crate) intensity: [f32; 3],
    pub(crate) shader: Option<[f32; 3]>,
    pub(crate) yaw: f32,
}

#[derive(Debug, Default)]
pub(super) struct Textures {
    pub(super) colors: BTreeMap<String, VtexMipChain>,
    pub(super) masks: BTreeMap<String, Vec<VtexMip>>,
    pub(super) volumes: BTreeMap<String, ([u32; 3], Vec<u8>)>,
}

pub(crate) fn bounds<const N: usize>(
    values: impl Iterator<Item = [f32; N]>,
) -> ([f32; N], [f32; N]) {
    values.fold(
        ([f32::INFINITY; N], [f32::NEG_INFINITY; N]),
        |(low, high), value| {
            (
                std::array::from_fn(|i| low[i].min(value[i])),
                std::array::from_fn(|i| high[i].max(value[i])),
            )
        },
    )
}

pub(super) struct NativeInput {
    pub(super) batches: Vec<MapRenderBatch>,
    pub(super) visibility: Option<WorldVisibility>,
    pub(super) dynamic_props: Vec<DynamicProp<Vec<MapRenderBatch>>>,
    pub(super) lighting: Lighting<LightmapImage, Vec<u8>>,
    pub(super) actor_lighting: Option<ActorLighting<Vec<[u8; 4]>>>,
    pub(super) probe_volumes: Vec<NativeProbeVolume>,
    pub(super) has_light_probes: bool,
    pub(super) baked_local_lights: Vec<BakedLocalLight>,
    pub(super) ambient: MapAmbientBundle,
    pub(super) sky: Option<NativeSkyInput>,
    pub(super) backdrop: Option<SceneBackdrop>,
    pub(super) fog_backdrop: Option<SceneBackdrop>,
    pub(super) environment_brdf: Option<Vec<u8>>,
    pub(super) report: super::MapSceneReport,
}

pub(super) struct NativeSkyInput {
    pub(super) reference: [f32; 3],
    pub(super) camera: SkyCamera,
    pub(super) sun_direction: [f32; 3],
    pub(super) sun_color: [f32; 3],
    pub(super) fog: Atmosphere,
    pub(super) fog_backdrop: Option<SceneBackdrop>,
    pub(super) batches: Vec<MapRenderBatch>,
    pub(super) effects: SkyEffectsBundle,
    pub(super) ambient: MapAmbientBundle,
}

// ── Visibility cluster membership packing ───────────────────────────────────────────────

#[derive(Default)]
struct Memberships {
    arena: Vec<u16>,
    offsets: HashMap<Vec<u16>, u32>,
}

impl Memberships {
    fn slice(&mut self, clusters: &[u16]) -> [u32; 2] {
        if clusters.is_empty() {
            return [0, 0];
        }
        let Ok(length) = u32::try_from(clusters.len()) else {
            return [0, 0];
        };
        if let Some(&offset) = self.offsets.get(clusters) {
            return [offset, length];
        }
        let Ok(offset) = u32::try_from(self.arena.len()) else {
            return [0, 0];
        };
        self.offsets.insert(clusters.to_vec(), offset);
        self.arena.extend_from_slice(clusters);
        [offset, length]
    }

    fn runs(&mut self, draws: &[DrawMembership], triangles: &[[u32; 3]]) -> Vec<NativeVisibilityRun> {
        if draws.is_empty() || triangles.is_empty() {
            return Vec::new();
        }
        let mut ranges = Vec::<NativeVisibilityRun>::new();
        let mut last = usize::MAX;
        let mut membership = [0_u32, 0_u32];
        for (triangle_idx, &[vertex, _, _]) in triangles.iter().enumerate() {
            let previous_draw = last;
            if last == usize::MAX
                || vertex < draws[last].first_vertex
                || draws
                    .get(last + 1)
                    .is_some_and(|next| vertex >= next.first_vertex)
            {
                let draw = draws.partition_point(|draw| draw.first_vertex <= vertex);
                last = draw.checked_sub(1).unwrap_or(usize::MAX);
            }
            if last == usize::MAX || vertex >= draws[last].end_vertex {
                membership = [0, 0];
            } else if membership[1] == 0 || previous_draw != last {
                membership = self.slice(&draws[last].clusters);
            }
            let Ok(end_index) = u32::try_from((triangle_idx + 1) * 3) else {
                break;
            };
            let [membership_offset, membership_count] = membership;
            if let Some(previous) = ranges.last_mut().filter(|prev| {
                prev.membership_offset == membership_offset
                    && prev.membership_count == membership_count
            }) {
                previous.end_index = end_index;
            } else {
                ranges.push(NativeVisibilityRun {
                    end_index,
                    membership_offset,
                    membership_count,
                });
            }
        }
        if ranges.len() == 1 && ranges[0].membership_count == 0 {
            ranges.clear();
        }
        ranges
    }
}

fn convert_visibility(source: visibility::Visibility, memberships: Memberships) -> NativeVisibility {
    let row_count = source.rows.len() / source.row_bytes;
    NativeVisibility {
        min: source.min,
        max: source.max,
        grid_size: source.grid_size,
        cluster_count: source.cluster_count,
        row_bytes: source.row_bytes,
        row_count,
        sky_cluster: source.sky_cluster,
        sun_cluster: source.sun_cluster,
        nodes: source.nodes,
        regions: source.regions,
        masks: source.masks,
        rows: source.rows,
        enclosed_lists: source.enclosed_lists,
        enclosed_clusters: source.enclosed_clusters,
        memberships: memberships.arena,
    }
}

// ── Scene builder ───────────────────────────────────────────────────────────────────────

struct SceneBuilder {
    source: Textures,
    textures: Vec<NativeTexture>,
    foliage_volumes: Vec<NativeFoliageVolume>,
    color_indices: HashMap<String, usize>,
    mask_indices: HashMap<String, usize>,
    volume_indices: HashMap<String, usize>,
    alpha_cutoffs: HashMap<(usize, u32), Vec<f32>>,
    materials: Vec<NativeMaterial>,
    memberships: Memberships,
}

impl SceneBuilder {
    fn new(source: Textures) -> Self {
        Self {
            source,
            textures: Vec::new(),
            foliage_volumes: Vec::new(),
            color_indices: HashMap::new(),
            mask_indices: HashMap::new(),
            volume_indices: HashMap::new(),
            alpha_cutoffs: HashMap::new(),
            materials: Vec::new(),
            memberships: Memberships::default(),
        }
    }

    fn take_color(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.color_indices.get(name) {
            return Some(idx);
        }
        let chain = self.source.colors.remove(name)?;
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            encoding: Encoding::of_vtex(chain.encoding),
            mips: chain
                .mips
                .into_iter()
                .map(|m| NativeMip {
                    width: m.width,
                    height: m.height,
                    data: m.data,
                })
                .collect(),
        });
        self.color_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    fn take_mask(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.mask_indices.get(name) {
            return Some(idx);
        }
        let mips = self.source.masks.remove(name)?;
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            encoding: Encoding::R8,
            mips: mips
                .into_iter()
                .map(|m| NativeMip {
                    width: m.width,
                    height: m.height,
                    data: m.data,
                })
                .collect(),
        });
        self.mask_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    fn take_color_or_mask(&mut self, name: &str) -> Option<usize> {
        self.take_color(name).or_else(|| self.take_mask(name))
    }

    fn take_foliage_volume(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.volume_indices.get(name) {
            return Some(idx);
        }
        let (dimensions, data) = self.source.volumes.remove(name)?;
        let idx = self.foliage_volumes.len();
        self.foliage_volumes
            .push(NativeFoliageVolume { dimensions, data });
        self.volume_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    fn push_lightmap_image(&mut self, img: LightmapImage) -> usize {
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            encoding: img.encoding,
            mips: vec![NativeMip {
                width: img.level.width,
                height: img.level.height,
                data: img.level.data,
            }],
        });
        idx
    }

    fn resolve_cutoffs(&mut self, texture: Option<usize>, alpha: AlphaMode) -> (f32, Vec<f32>) {
        match alpha {
            AlphaMode::Cutout { reference } => {
                let cutoffs = texture.map_or_else(Vec::new, |idx| {
                    self.alpha_cutoffs
                        .entry((idx, reference.to_bits()))
                        .or_insert_with(|| coverage_cutoffs(&self.textures[idx], reference))
                        .clone()
                });
                (reference, cutoffs)
            }
            _ => (0.5, Vec::new()),
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "single cohesive conversion from parsed Source 2 material into NativeMaterial"
    )]
    fn build_material(&mut self, batch: &MapRenderBatch) -> usize {
        let surface = &batch.surface;
        let response = &batch.response;

        let base_tex = surface
            .color_texture
            .as_deref()
            .and_then(|n| self.take_color(n));
        let tint_mask = surface.tint_mask.as_deref().and_then(|n| self.take_mask(n));

        let mut surface_layers = Vec::with_capacity(surface.surface_layers.len());
        for layer in &surface.surface_layers {
            let normal_roughness = layer
                .normal_roughness
                .as_deref()
                .and_then(|n| self.take_color(n));
            let occlusion = layer.occlusion.as_deref().and_then(|n| {
                if layer.occlusion_channel == OcclusionChannel::R {
                    self.take_color_or_mask(n)
                } else {
                    self.take_color(n)
                }
            });
            surface_layers.push(NativeSurfaceLayer {
                normal_roughness,
                normal_uv: layer.normal_uv,
                normal_uv_set: layer.normal_uv_set,
                occlusion,
                occlusion_channel: layer.occlusion_channel.into(),
                occlusion_uv: layer.occlusion_uv,
                occlusion_uv_set: layer.occlusion_uv_set,
            });
        }
        if !surface_layers
            .iter()
            .any(|layer| layer.normal_roughness.is_some() || layer.occlusion.is_some())
        {
            surface_layers.clear();
        }

        let normal_slot = |index: usize| {
            surface_layers.get(index).and_then(|layer| {
                Some((layer.normal_roughness?, layer.normal_uv, layer.normal_uv_set))
            })
        };
        let ao_slot = |index: usize| {
            surface_layers.get(index).and_then(|layer| {
                Some((
                    layer.occlusion?,
                    layer.occlusion_uv,
                    layer.occlusion_uv_set,
                    layer.occlusion_channel.as_u8(),
                ))
            })
        };

        let normal0 = normal_slot(0);
        let normal1_full = normal_slot(1);
        let normal1 = normal1_full.map(|(idx, _, _)| idx);
        let normal1_uv = normal1_full.map(|(_, uv, set)| (uv, set));
        let normal2 = normal_slot(2);
        let ao0 = ao_slot(0);
        let ao1 = ao_slot(1);
        let ao2 = ao_slot(2);

        let mut blend_mask = None;
        let mut blend_color_overlay = None;
        let mut environment_ao = Vec::new();
        let blend = surface.blend.as_deref().and_then(|b| match b {
            Blend::Height {
                new_blending,
                color_tint,
                model_tint_amount,
                layers,
                overlay,
            } => {
                let mut out_layers = Vec::with_capacity(layers.len());
                for layer in layers {
                    let tex = self.take_color(&layer.texture)?;
                    let height = self.take_color_or_mask(&layer.height)?;
                    let occlusion = layer.params.occlusion.as_ref().map(convert_layer_occlusion);
                    if let Some(occ) = occlusion {
                        environment_ao.push(occ);
                    }
                    out_layers.push(NativeHeightLayer {
                        texture: tex,
                        height,
                        uv_set: layer.params.uv_set,
                        uv: layer.params.uv,
                        height_scale: layer.params.height_scale,
                        height_zero: layer.params.height_zero,
                        softness: layer.params.softness,
                        mask_with_height: layer.params.mask_with_height,
                        distance_softness: layer.params.distance_softness,
                        correct: layer.params.correct,
                        tinted: layer.params.tinted,
                        tint_mask: layer.params.tint_mask,
                        model_tint: layer.params.model_tint,
                        vertex_color_mode: layer.params.vertex_color_mode,
                        underlying: layer.params.underlying,
                        color_overlay: layer.params.color_overlay,
                        color_replace: layer.params.color_replace,
                        facing: layer.params.facing.map(convert_facing),
                        border_roughness: layer
                            .params
                            .border_roughness
                            .as_ref()
                            .map(convert_layer_border),
                        occlusion,
                    });
                }
                if let Some(ov) = overlay
                    && let Some(tex) = self.take_color(&ov.texture)
                {
                    blend_color_overlay = Some(NativeColorOverlay {
                        texture: tex,
                        uv_set: ov.params.uv_set,
                        uv: ov.params.uv,
                        layer_strength: ov.params.layer_strength,
                        mask_strength: ov.params.mask_strength,
                        darkness: ov.params.darkness,
                        brightness: ov.params.brightness,
                    });
                }
                Some(NativeBlend::Height {
                    new_blending: *new_blending,
                    color_tint: *color_tint,
                    model_tint_amount: *model_tint_amount,
                    layers: out_layers,
                })
            }
            Blend::Mask {
                layer2,
                layer1_uv,
                layer2_uv,
                tint1,
                tint2,
                mask,
            } => {
                let l2 = self.take_color(layer2)?;
                let (mask_texture, mask_channel) = match mask {
                    Some(m) => {
                        let tex = self.take_color_or_mask(&m.texture);
                        let ch = channel_to_u8(m.params.channel);
                        if let Some(mask_idx) = tex {
                            blend_mask = Some(NativeBlendMask {
                                texture: mask_idx,
                                channel: ch,
                                uv: m.params.uv,
                                softness: convert_softness(m.params.softness),
                                border: m.params.border.map(convert_border),
                            });
                        }
                        (tex, ch)
                    }
                    None => (None, 0),
                };
                Some(NativeBlend::Mask {
                    layer2: l2,
                    layer1_uv: *layer1_uv,
                    layer2_uv: *layer2_uv,
                    tint1: *tint1,
                    tint2: *tint2,
                    mask_texture,
                    mask_channel,
                })
            }
            Blend::Decal { texture, multiply } => Some(NativeBlend::Decal {
                texture: self.take_color(texture)?,
                multiply: *multiply,
            }),
        });

        let two_texture = surface.two_texture.as_ref().and_then(|tt| {
            Some(NativeTwoTexture {
                texture: self.take_color(&tt.texture)?,
                primary_uv: tt.primary_uv,
                secondary_uv: tt.secondary_uv,
                offset_rate: tt.offset_rate,
            })
        });

        let water = surface.water.as_deref().and_then(|w| {
            let waves = self.take_color(&w.waves)?;
            let shader = match &w.shader {
                WaterShader::Fancy(fancy) => NativeWaterShader::Fancy(NativeFancyWater {
                    waves_height_offset: fancy.waves_height_offset,
                    waves_normal_jitter: fancy.waves_normal_jitter,
                    reflection_distance_effect: fancy.reflection_distance_effect,
                    edge_shape_effect: fancy.edge_shape_effect,
                    edge_hardness: fancy.edge_hardness,
                    debris_wobble: fancy.debris_wobble,
                    debris_oilyness: fancy.debris_oilyness,
                    cube_intensity: fancy.cube_intensity,
                    environment_brightness: fancy.environment_brightness,
                    cube_roughness: fancy.cube_roughness,
                    triplanar_caustics: fancy.triplanar_caustics,
                    specular_normal_multiple: fancy.specular_normal_multiple,
                    specular_bloom_threshold: fancy.specular_bloom_threshold,
                    specular_bloom_strength: fancy.specular_bloom_strength,
                    ssr: fancy.ssr.map(|ssr| NativeWaterSsr {
                        steps: ssr.steps,
                        step_size: ssr.step_size,
                        jitter: ssr.jitter,
                        thickness: ssr.thickness,
                        brightness: ssr.brightness,
                        boost_threshold: ssr.boost_threshold,
                        boost: ssr.boost,
                    }),
                }),
                WaterShader::Flow(flow) => NativeWaterShader::Flow(NativeFlowWater {
                    flow_map: self.take_color(&flow.flow_map)?,
                    noise_map: self.take_color(&flow.noise_map)?,
                    world_position_scale: flow.params.world_position_scale,
                    world_uv_scale: flow.params.world_uv_scale,
                    normal_uv_scale: flow.params.normal_uv_scale,
                    noise_uv_scale: flow.params.noise_uv_scale,
                    time_scale: flow.params.time_scale,
                    phase_interval: flow.params.phase_interval,
                    scroll_distance: flow.params.scroll_distance,
                    lerp_exponent: flow.params.lerp_exponent,
                    noise_strength: flow.params.noise_strength,
                    bump_strength: flow.params.bump_strength,
                    refraction_amount: flow.params.refraction_amount,
                    clip_adjustment: flow.params.clip_adjustment,
                    depth_start: flow.params.depth_start,
                    depth_end: flow.params.depth_end,
                    refraction_tint: flow.params.refraction_tint,
                    reflection_direction: flow.params.reflection_direction,
                    reflection_color: flow.params.reflection_color,
                    reflection_power: flow.params.reflection_power,
                }),
            };
            let debris = w.debris.as_deref().and_then(|d| self.take_color(d));
            let foam_caustics = response
                .effects
                .water_foam_caustics
                .as_ref()
                .map(|fc| self.convert_water_foam_caustics(fc));
            let p = &w.params;
            Some(NativeWater {
                waves,
                shader,
                debris,
                foam_caustics,
                refraction_limit: response.water_refraction_limit,
                depth: p.depth,
                plane_offset: p.plane_offset,
                glossiness: p.glossiness,
                max_depth: p.max_depth,
                fog_color: p.fog_color,
                fog_strength: p.fog_strength,
                decay_color: p.decay_color,
                decay_strength: p.decay_strength,
                fog_shadow_strength: p.fog_shadow_strength,
                darkening: p.darkening,
                wave_scale: p.wave_scale,
                direction: p.direction,
                speed: p.speed,
                iterations: p.iterations,
                frequency_weights: p.frequency_weights,
                phase_offset: p.phase_offset,
                sharpness: p.sharpness,
                normal_strength: p.normal_strength,
                roughness: p.roughness,
                debris_range: p.debris_range,
                debris_scale: p.debris_scale,
                debris_sharpness: p.debris_sharpness,
                debris_reflectance: p.debris_reflectance,
                debris_tint: p.debris_tint,
                reflectance: p.reflectance,
                fresnel_exponent: p.fresnel_exponent,
                specular_power: p.specular_power,
                skybox_fade: p.skybox_fade.map(convert_water_skybox_fade),
            })
        });

        let glass = response.glass.as_ref().map(|g| NativeGlass {
            tint: g.tint.as_deref().and_then(|n| self.take_color(n)),
            opacity_range: g.opacity_range,
            roughness: g.roughness,
        });

        let parallax = response.parallax.as_ref().and_then(|p| {
            let mask = self.take_color_or_mask(&p.mask)?;
            let l0 = NativeParallaxLayer {
                color: self.take_color(&p.layers[0].color)?,
                offset: p.layers[0].offset,
                refraction: p.layers[0].refraction,
                blur: p.layers[0].blur,
                emissive: p.layers[0].emissive,
            };
            let l1 = NativeParallaxLayer {
                color: self.take_color(&p.layers[1].color)?,
                offset: p.layers[1].offset,
                refraction: p.layers[1].refraction,
                blur: p.layers[1].blur,
                emissive: p.layers[1].emissive,
            };
            Some(NativeParallax {
                mask,
                layers: [l0, l1],
                emissive_fresnel: p.emissive_fresnel,
            })
        });

        let details = response
            .detail
            .iter()
            .filter_map(|d| {
                let color = d.color.as_deref().and_then(|n| self.take_color(n));
                let normal = d.normal.as_deref().and_then(|n| self.take_color(n));
                if color.is_none() && normal.is_none() {
                    return None;
                }
                let mask = d.mask.as_deref().and_then(|n| self.take_color_or_mask(n));
                Some(NativeDetail {
                    layer: d.layer,
                    color,
                    normal,
                    mask,
                    mode: d.mode.into(),
                    uv: d.uv,
                    uv_set: d.uv_set,
                    mask_uv_set: d.mask_uv_set,
                    strength: d.strength,
                    blend_factor: d.blend_factor,
                    blend_to_full: d.blend_to_full,
                    gamma22: d.gamma22,
                    tint: d.tint,
                })
            })
            .collect();

        let self_illum = response
            .effects
            .self_illum
            .as_ref()
            .map(|si| self.convert_self_illum(si));
        let transmissive = response
            .effects
            .transmissive
            .as_ref()
            .map(|tr| self.convert_transmissive(tr));

        let (alpha_cutoff, alpha_cutoffs) = self.resolve_cutoffs(base_tex, surface.alpha);

        let foliage = response.effects.foliage.as_ref().map(|f| {
            let noise_volume = f
                .noise_map
                .as_deref()
                .and_then(|n| self.take_foliage_volume(n));
            NativeFoliage {
                surface: f.surface.as_ref().map(|s| NativeFoliageSurface {
                    normal_roughness: s.normal_roughness,
                    vertex_lighting: s.vertex_lighting,
                }),
                noise_volume,
                wind: f.wind.as_ref().map(convert_foliage_wind),
                alpha_cutoffs: alpha_cutoffs.clone(),
                alpha_edge_strength: surface.alpha_edge_strength,
                transmissive,
            }
        });

        let wetness = surface
            .wetness
            .as_deref()
            .and_then(|w| self.convert_wetness(w));

        let metalness_texture = if response.metalness_texture {
            base_tex
        } else {
            None
        };

        let material = NativeMaterial {
            shader: surface.shader.clone(),
            texture: base_tex,
            tint: surface.tint,
            model_tint_amount: surface.model_tint_amount,
            tint_mask,
            normal0,
            normal1,
            normal1_uv,
            normal2,
            ao0,
            ao1,
            ao2,
            surface_layers,
            environment_ao,
            alpha: surface.alpha.into(),
            alpha_cutoff,
            alpha_cutoffs,
            alpha_edge_strength: surface.alpha_edge_strength,
            opacity: surface.opacity,
            two_sided: surface.two_sided,
            dont_flip_backface_normals: surface.dont_flip_backface_normals,
            no_shadow_cast: surface.no_shadow_cast,
            uv_scale: surface.uv_scale,
            uv_offset: surface.uv_offset,
            unlit: surface.unlit,
            is_water: water.is_some(),
            metalness: response.metalness,
            metalness_texture,
            reflectance: response.reflectance.unwrap_or(0.04),
            blend,
            blend_mask,
            blend_color_overlay,
            two_texture,
            scroll: surface.scroll,
            animation: surface.animation.map(convert_animation),
            water,
            glass,
            parallax,
            details,
            self_illum,
            foliage,
            transmissive,
            wetness,
        };

        if let Some(idx) = self.materials.iter().position(|known| *known == material) {
            idx
        } else {
            let idx = self.materials.len();
            self.materials.push(material);
            idx
        }
    }

    fn convert_self_illum(&mut self, si: &SelfIllumParams<String>) -> NativeSelfIllum {
        NativeSelfIllum {
            mask_texture: si
                .mask_texture
                .as_deref()
                .and_then(|n| self.take_color_or_mask(n)),
            tint: si.tint,
            brightness: si.brightness,
            scale: si.scale,
            albedo_factor: si.albedo_factor,
            scroll_speed: si.scroll_speed,
            use_secondary_uv: si.use_secondary_uv,
        }
    }

    fn convert_transmissive(&mut self, tr: &TransmissiveParams<String>) -> NativeTransmissive {
        NativeTransmissive {
            texture: tr.texture.as_deref().and_then(|n| self.take_color(n)),
            use_albedo: tr.use_albedo,
            disable_shadows: tr.disable_shadows,
        }
    }

    fn convert_water_foam_caustics(
        &mut self,
        fc: &WaterFoamCausticsParams<String>,
    ) -> NativeWaterFoamCaustics {
        NativeWaterFoamCaustics {
            foam_texture: fc.foam_texture.as_deref().and_then(|n| self.take_color(n)),
            debris_normal_texture: fc
                .debris_normal_texture
                .as_deref()
                .and_then(|n| self.take_color(n)),
            caustics_enabled: fc.caustics_enabled,
            caustics_strength: fc.caustics_strength,
            foam_scale: fc.foam_scale,
            foam_depth: fc.foam_depth,
            foam_range: fc.foam_range,
            foam_wobble: fc.foam_wobble,
            foam_color: fc.foam_color,
            debris_normal_strength: fc.debris_normal_strength,
            caustic_uv_scale: fc.caustic_uv_scale,
            caustic_distortion: fc.caustic_distortion,
            caustic_sharpness: fc.caustic_sharpness,
            caustic_depth_falloff: fc.caustic_depth_falloff,
            caustic_shadow_cutoff: fc.caustic_shadow_cutoff,
            caustics_tint: fc.caustics_tint,
        }
    }

    fn convert_wetness(&mut self, w: &Wetness<String>) -> Option<NativeWetness> {
        let waves = self.take_color(&w.waves)?;
        let height = match &w.height {
            Some(h) => Some(NativeWetHeight {
                texture: self.take_color(&h.texture)?,
                uv: h.uv,
                uv_set: h.uv_set,
                scale: h.scale,
                zero: h.zero,
            }),
            None => None,
        };
        let p = &w.params;
        Some(NativeWetness {
            waves,
            height,
            darkening: p.darkening,
            sediment_tint: p.sediment_tint,
            sediment_opacity: p.sediment_opacity,
            sediment_height: p.sediment_height,
            puddle_height: p.puddle_height,
            puddle_strength: p.puddle_strength,
            puddle_softness: p.puddle_softness,
            puddle_roughness: p.puddle_roughness,
            edge_strength: p.edge_strength,
            edge_spread: p.edge_spread,
            edge_softness: p.edge_softness,
            sheen_strength: p.sheen_strength,
            horizontal_tolerance: p.horizontal_tolerance,
            underlying_height_influence: p.underlying_height_influence,
            rain_strength: p.rain_strength,
            ripple_strength: p.ripple_strength,
            vertical_puddles: p.vertical_puddles,
            adjust_height: p.adjust_height,
        })
    }

    fn convert_batch(
        &mut self,
        batch: MapRenderBatch,
        lm_scale: [f32; 2],
        world: bool,
        draws: &[DrawMembership],
    ) -> NativeBatch {
        let mat_idx = self.build_material(&batch);
        let tints = resolve_batch_tints(&batch);
        let overlay = batch.overlay || batch.surface.overlay;
        let partition = world
            && !overlay
            && batch.surface.water.is_none()
            && matches!(
                batch.surface.alpha,
                AlphaMode::Opaque | AlphaMode::Cutout { .. }
            );

        let visibility_runs = self.memberships.runs(draws, &batch.triangles);

        let (lightmap_uvs, vlight, has_lightmap, has_vertex_light) = match batch.light {
            BatchLight::Lightmap { coordinates, light } => {
                let uvs = coordinates
                    .into_iter()
                    .map(|[u, v]| {
                        [
                            (f32::from(u) / 65_535.0) * lm_scale[0],
                            (f32::from(v) / 65_535.0) * lm_scale[1],
                        ]
                    })
                    .collect();
                let has_vl = !light.is_empty();
                (uvs, light, true, has_vl)
            }
            BatchLight::Vertex(light) => (Vec::new(), light, false, true),
            BatchLight::None => (Vec::new(), Vec::new(), false, false),
        };

        let mut indices = Vec::with_capacity(batch.triangles.len() * 3);
        for [a, b, c] in batch.triangles {
            indices.push(a);
            indices.push(b);
            indices.push(c);
        }

        let sections = if partition {
            cluster::sections(&batch.positions, &indices)
                .into_iter()
                .map(|s| NativeBatchSection {
                    index_count: s.index_count,
                    min: s.min,
                    max: s.max,
                })
                .collect()
        } else {
            Vec::new()
        };

        NativeBatch {
            material: mat_idx,
            overlay,
            order: batch.overlay_order,
            distance_fade: batch.distance_fade,
            positions: batch.positions,
            normals: batch.normals,
            uvs: batch.uvs,
            uvs2: batch.uvs2,
            lightmap_uvs,
            tints,
            vlight,
            paint: batch.paint,
            colors: batch.colors,
            indices,
            sections,
            visibility_runs,
            has_lightmap,
            has_vertex_light,
        }
    }

    fn convert_sky_effects(&mut self, bundle: SkyEffectsBundle) -> NativeSkyEffects {
        let layers = bundle
            .layers
            .into_iter()
            .map(|layer| self.convert_sky_effect_layer(layer))
            .collect();
        NativeSkyEffects { layers }
    }

    fn convert_sky_effect_layer(&mut self, layer: SkyEffectLayer) -> NativeSkyEffectLayer {
        let p = layer.params;
        let color_texture = self.take_color_or_mask(&p.color_texture);
        let masks = p.masks.each_ref().map(|m| self.convert_sky_effect_mask(m));
        let tint_mask = p
            .tint_mask
            .as_deref()
            .and_then(|n| self.take_color_or_mask(n));
        let mut indices = Vec::with_capacity(layer.triangles.len() * 3);
        for [a, b, c] in layer.triangles {
            indices.push(a);
            indices.push(b);
            indices.push(c);
        }
        NativeSkyEffectLayer {
            material: layer.material,
            positions: layer.positions,
            normals: layer.normals,
            uvs: layer.uvs,
            tints: layer.tints,
            indices,
            render_order: layer.render_order,
            params: NativeSkyEffectParams {
                color_texture,
                masks,
                tint_mask,
                address: p.address.map(convert_sky_effect_address),
                color_scroll: p.color_scroll,
                color_boost: p.color_boost,
                color_tint: p.color_tint,
                opacity_scale: p.opacity_scale,
                fresnel: convert_sky_effect_fade(&p.fresnel),
                fresnel_exponent: p.fresnel_exponent,
                fade: convert_sky_effect_fade(&p.fade),
                fade_distance: p.fade_distance,
                fog_enabled: p.fog_enabled,
                blend: convert_sky_effect_blend(p.blend),
                two_sided: p.two_sided,
                flip_backface_normals: p.flip_backface_normals,
                depth_test: p.depth_test,
                depth_feather: p.depth_feather.as_ref().map(convert_sky_effect_feather),
            },
        }
    }

    fn convert_sky_effect_mask(&mut self, mask: &SkyEffectMask) -> NativeSkyEffectMask {
        NativeSkyEffectMask {
            texture: mask
                .texture
                .as_deref()
                .and_then(|n| self.take_color_or_mask(n)),
            pan_speed: mask.pan_speed,
            scale: mask.scale,
        }
    }
}

// ── Scene assembly ──────────────────────────────────────────────────────────────────────

pub(super) fn assemble_native_scene(mut input: NativeInput, textures: Textures) -> NativeMapScene {
    let mut builder = SceneBuilder::new(textures);

    let (lm_scale, lightmap) = match input.lighting.lightmap {
        Some(lm) => {
            let irr = builder.push_lightmap_image(lm.irradiance);
            let dir = lm.directional.map(|img| builder.push_lightmap_image(img));
            let shadow = builder.push_lightmap_image(lm.shadow);
            (
                lm.uv_scale,
                Some(NativeLightmap {
                    irradiance: irr,
                    directional: dir,
                    shadow,
                    shadow_mask: lm.shadow_mask,
                    uv_scale: lm.uv_scale,
                }),
            )
        }
        None => ([1.0, 1.0], None),
    };

    let batches = input
        .batches
        .into_iter()
        .map(|b| {
            let draws = input
                .visibility
                .as_mut()
                .map_or_else(Vec::new, |v| v.take_draws(&b));
            builder.convert_batch(b, lm_scale, true, &draws)
        })
        .collect();

    let visibility = input.visibility.map(|v| {
        let memberships = std::mem::take(&mut builder.memberships);
        convert_visibility(v.volume, memberships)
    });

    let dynamic_props = input
        .dynamic_props
        .into_iter()
        .map(|prop| {
            let prop_batches = prop
                .geometry
                .into_iter()
                .map(|b| builder.convert_batch(b, [1.0, 1.0], false, &[]))
                .collect();
            NativeDynamicProp {
                entity_index: prop.identity.entity_index,
                hammer_unique_id: prop.identity.hammer_unique_id,
                kind: prop.identity.kind,
                classname: prop.identity.classname,
                name: prop.identity.name,
                model: prop.identity.model,
                pivot_origin: prop.identity.pivot_origin,
                initial_angles: prop.identity.initial_angles,
                initially_visible: prop.identity.initially_visible,
                health: prop.identity.health,
                spawnflags: prop.identity.spawnflags,
                distance: prop.identity.distance,
                batches: prop_batches,
            }
        })
        .collect();

    let sky = input.sky.map(|sky| {
        let sky_fog_backdrop = sky.fog_backdrop.map(convert_backdrop);
        let sky_fog = convert_atmosphere(&sky.fog, sky_fog_backdrop.clone());
        let sky_batches = sky
            .batches
            .into_iter()
            .map(|b| builder.convert_batch(b, [1.0, 1.0], false, &[]))
            .collect();
        let effects = builder.convert_sky_effects(sky.effects);
        NativeSky {
            reference: sky.reference,
            camera: sky.camera,
            sun_direction: sky.sun_direction,
            sun_color: sky.sun_color,
            fog: sky_fog,
            fog_backdrop: sky_fog_backdrop,
            batches: sky_batches,
            effects,
            ambient: convert_ambient(sky.ambient),
        }
    });

    let backdrop = input.backdrop.map(convert_backdrop);
    let fog_backdrop = input.fog_backdrop.map(convert_backdrop);
    let environment_brdf = input.environment_brdf.map(|data| NativeBrdfLut {
        #[allow(clippy::cast_possible_truncation, reason = "BRDF_EDGE is 64")]
        edge: BRDF_EDGE as u32,
        data,
    });

    #[allow(
        clippy::cast_possible_truncation,
        reason = "GPU uniforms store single-precision filmic curve coefficients"
    )]
    let tonemap = {
        let tm = input.lighting.tonemap;
        let shoulder = f64::from(tm.shoulder);
        let lin_str = f64::from(tm.linear_strength);
        let lin_ang = f64::from(tm.linear_angle);
        let toe_str = f64::from(tm.toe_strength);
        let toe_num = f64::from(tm.toe_num);
        let toe_den = f64::from(tm.toe_den);
        let white = f64::from(tm.white).max(0.01);
        let num_a = shoulder * (toe_den - toe_num);
        let num_b = lin_str * (lin_ang * toe_den - toe_num);
        let den_a = toe_den * shoulder;
        let den_b = toe_den * lin_str;
        let den_c = toe_den * toe_den * toe_str;
        let at_white =
            white * (num_a * white + num_b) / (white * (den_a * white + den_b) + den_c).max(1e-9);
        let gain = if at_white.is_finite() && at_white > 1e-6 {
            1.0 / at_white
        } else {
            1.0
        };
        NativeTonemap {
            p: num_a as f32,
            q: num_b as f32,
            r: den_a as f32,
            s: den_b as f32,
            u: den_c as f32,
            scale: tm.scale.max(0.05),
            white: white as f32,
            gain: gain as f32,
        }
    };

    let exposure = input.lighting.exposure.compensation.clamp(0.25, 4.0)
        * (input.lighting.tonemap.scale / 2.8).clamp(0.35, 3.0);

    let local_ibl = input
        .lighting
        .local_ibl
        .map(|ibl| convert_local_ibl(ibl, environment_brdf.clone()));

    let actor_probes = if !input.probe_volumes.is_empty() || input.actor_lighting.is_some() {
        Some(NativeActorProbes {
            volumes: input.probe_volumes,
            grid: input.actor_lighting.map(|grid| NativeActorLightingGrid {
                origin: grid.origin,
                step: grid.step,
                dimensions: grid.dimensions,
                data: grid.data,
            }),
        })
    } else {
        None
    };

    NativeMapScene {
        textures: builder.textures,
        foliage_volumes: builder.foliage_volumes,
        materials: builder.materials,
        batches,
        visibility,
        dynamic_props,
        lighting: NativeLighting {
            sun_direction: input.lighting.sun_direction,
            sun_color: input.lighting.sun_color,
            sun_shadow: input.lighting.sun_shadow.map(convert_sun_shadow),
            sky_color: [0.45, 0.58, 0.78],
            ground_color: [0.22, 0.20, 0.18],
            exposure,
            exposure_params: convert_exposure(input.lighting.exposure),
            tonemap,
            bloom: input.lighting.bloom.map(convert_bloom),
            color_correction: input.lighting.color_correction.map(|lut| NativeColorLut {
                size: lut.size,
                data: lut.data,
            }),
            local_ibl,
            environment_brdf,
            baked_local_lights: input
                .baked_local_lights
                .into_iter()
                .map(convert_local_light)
                .collect(),
            fog: convert_atmosphere(&input.lighting.fog, fog_backdrop),
            wet_weather: input.lighting.wet_weather.map(|w| NativeWetWeather {
                coverage: w.coverage,
                drying: w.drying,
                rain: w.rain,
                ripples: w.ripples,
                direction: w.direction,
            }),
            lightmap,
            has_light_probes: input.has_light_probes,
            actor_probes,
        },
        sky,
        backdrop,
        ambient: convert_ambient(input.ambient),
        report: input.report,
    }
}

// ── Conversion helpers ──────────────────────────────────────────────────────────────────

const fn channel_to_u8(channel: Channel) -> u8 {
    match channel {
        Channel::R => 0,
        Channel::G => 1,
        Channel::A => 3,
    }
}

const fn convert_facing(f: Facing) -> NativeFacing {
    NativeFacing {
        direction: f.direction,
        spread: f.spread,
        softness: f.softness,
    }
}

const fn convert_softness(s: Softness) -> NativeSoftness {
    match s {
        Softness::Constant { value } => NativeSoftness::Constant { value },
        Softness::MaskRed => NativeSoftness::MaskRed,
        Softness::PaintAlpha => NativeSoftness::PaintAlpha,
    }
}

const fn convert_border(b: Border) -> NativeBorder {
    NativeBorder {
        offset: b.offset,
        softness: b.softness,
        strength: b.strength,
        tint: b.tint,
    }
}

const fn convert_animation(a: Animation) -> NativeAnimation {
    NativeAnimation {
        grid: a.grid,
        frames: a.frames,
        frame_seconds: a.frame_seconds,
        offset_seconds: a.offset_seconds,
    }
}

const fn convert_water_skybox_fade(f: WaterSkyboxFade) -> NativeWaterSkyboxFade {
    NativeWaterSkyboxFade {
        min: f.min,
        max: f.max,
        range: f.range,
    }
}

fn convert_foliage_wind(w: &FoliageWind) -> NativeFoliageWind {
    match w {
        FoliageWind::Sway { sway, flutter } => NativeFoliageWind::Sway {
            sway: *sway,
            flutter: *flutter,
        },
        FoliageWind::Noise {
            layers,
            use_env_wind,
        } => NativeFoliageWind::Noise {
            layers: layers.each_ref().map(|n: &FoliageNoise| NativeFoliageNoise {
                scale: n.scale,
                speed: n.speed,
                strength: n.strength,
                falloff: n.falloff,
            }),
            use_env_wind: *use_env_wind,
        },
    }
}

fn convert_layer_border(border: &LayerBorder) -> NativeLayerBorder {
    serde_json::to_value(border)
        .and_then(serde_json::from_value)
        .expect("LayerBorder schema matches NativeLayerBorder")
}

fn convert_layer_occlusion(occlusion: &LayerOcclusion) -> NativeLayerOcclusion {
    serde_json::to_value(occlusion)
        .and_then(serde_json::from_value)
        .expect("LayerOcclusion schema matches NativeLayerOcclusion")
}

fn convert_backdrop(bd: SceneBackdrop) -> NativeBackdrop {
    NativeBackdrop {
        size: bd.size,
        levels: bd.levels,
        intensity: bd.intensity,
        shader: bd.shader,
        yaw: bd.yaw,
    }
}

const fn convert_sun_shadow(s: SunShadow) -> NativeSunShadow {
    NativeSunShadow {
        cast_shadows: s.cast_shadows,
        angular_diameter: s.angular_diameter,
    }
}

const fn convert_exposure(e: Exposure) -> NativeExposure {
    NativeExposure {
        enabled: e.enabled,
        min: e.min,
        max: e.max,
        speed_up: e.speed_up,
        speed_down: e.speed_down,
        bias_scale: e.bias_scale,
        compensation: e.compensation,
        metering: match e.metering {
            Some(m) => Some(convert_exposure_metering(m)),
            None => None,
        },
    }
}

const fn convert_exposure_metering(m: ExposureMetering) -> NativeExposureMetering {
    NativeExposureMetering {
        min_shadow_lum: m.min_shadow_lum,
        max_shadow_lum: m.max_shadow_lum,
        min_highlight_lum: m.min_highlight_lum,
        max_highlight_lum: m.max_highlight_lum,
        exposure_bias_shadows: m.exposure_bias_shadows,
        exposure_bias_highlights: m.exposure_bias_highlights,
    }
}

const fn convert_bloom(b: Bloom) -> NativeBloom {
    NativeBloom {
        add_strength: b.add_strength,
        screen_strength: b.screen_strength,
        blur_strength: b.blur_strength,
        threshold: b.threshold,
        threshold_width: b.threshold_width,
        skybox_strength: b.skybox_strength,
        start_value: b.start_value,
        blend_mode: b.blend_mode,
        weights: b.weights,
        tints: b.tints,
    }
}

const fn convert_fog_layer(f: &FogLayer) -> NativeFogLayer {
    NativeFogLayer {
        enabled: f.enabled,
        start: f.start,
        end: f.end,
        max_opacity: f.max_opacity,
        color: f.color,
        height: f.height,
        exponent: f.exponent,
        lod: f.lod,
    }
}

fn convert_atmosphere(a: &Atmosphere, fog_backdrop: Option<NativeBackdrop>) -> NativeAtmosphere {
    NativeAtmosphere {
        gradient: a.gradient.as_ref().map(convert_fog_layer),
        cubemap: a.cubemap.as_ref().map(convert_fog_layer),
        fog_backdrop,
    }
}

fn convert_local_ibl(
    ibl: LocalIbl<Vec<u8>>,
    environment_brdf: Option<NativeBrdfLut>,
) -> NativeLocalIbl {
    let columns = reflection_columns(ibl.slices);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "reflection atlas dimensions are at most 1024"
    )]
    let mips = ibl
        .mips
        .into_iter()
        .enumerate()
        .map(|(level, data)| {
            let tile_edge = (REFLECTION_EDGE >> level).max(1) as u32;
            let edge = (columns as u32) * tile_edge;
            NativeIblMip {
                width: edge,
                height: edge,
                tile_edge,
                data,
            }
        })
        .collect();
    let probes: Vec<NativeReflectionProbe> = ibl
        .probes
        .into_iter()
        .map(|p| NativeReflectionProbe {
            slice: p.slice,
            origin: p.origin,
            rows: p.rows,
            mins: p.mins,
            maxs: p.maxs,
            projection_mins: p.projection_mins,
            projection_maxs: p.projection_maxs,
            edge_fade: p.edge_fade,
            priority: p.priority,
            normalization: p.normalization,
        })
        .collect();
    let lookup_grid = build_ibl_lookup_grid(&probes);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "reflection columns and tile edge are small constants"
    )]
    NativeLocalIbl {
        slices: ibl.slices,
        columns: columns as u32,
        tile_edge: REFLECTION_EDGE as u32,
        mips,
        probes,
        lookup_grid,
        environment_brdf,
    }
}

/// Builds a uniform 3D spatial lookup grid over the sorted reflection probe OBBs.
fn build_ibl_lookup_grid(probes: &[NativeReflectionProbe]) -> NativeIblLookupGrid {
    const MIN_CELL_SIZE: f32 = 128.0;
    const AXIS_CELL_TARGET: f32 = 128.0;
    const MAX_GRID_CELLS: usize = 65_536;

    if probes.is_empty() {
        return NativeIblLookupGrid {
            origin: [0.0; 3],
            cell_size: MIN_CELL_SIZE,
            dimensions: [1, 1, 1],
            cells: vec![[0, 0]],
            probe_indices: Vec::new(),
        };
    }

    let probe_aabb = |p: &NativeReflectionProbe| -> ([f32; 3], [f32; 3]) {
        let mut low = p.origin;
        let mut high = p.origin;
        for axis in 0..3 {
            for (i, row) in p.rows.iter().enumerate() {
                let a = row[axis] * p.mins[i];
                let b = row[axis] * p.maxs[i];
                low[axis] += a.min(b);
                high[axis] += a.max(b);
            }
        }
        (low, high)
    };

    let boxes: Vec<([f32; 3], [f32; 3])> = probes.iter().map(probe_aabb).collect();
    let mut origin = [f32::INFINITY; 3];
    let mut max_bound = [f32::NEG_INFINITY; 3];
    for &(low, high) in &boxes {
        for axis in 0..3 {
            origin[axis] = origin[axis].min(low[axis]);
            max_bound[axis] = max_bound[axis].max(high[axis]);
        }
    }
    let extent: [f32; 3] = std::array::from_fn(|axis| (max_bound[axis] - origin[axis]).max(0.0));
    let max_extent = extent[0].max(extent[1]).max(extent[2]);
    let mut cell_size = MIN_CELL_SIZE.max(max_extent / AXIS_CELL_TARGET);
    let compute_dims = |size: f32| -> [u32; 3] {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive dimension"
        )]
        std::array::from_fn(|axis| ((extent[axis] / size).ceil().max(1.0)) as u32)
    };
    let mut dimensions = compute_dims(cell_size);
    while (dimensions[0] as usize)
        .saturating_mul(dimensions[1] as usize)
        .saturating_mul(dimensions[2] as usize)
        > MAX_GRID_CELLS
    {
        cell_size *= 2.0;
        dimensions = compute_dims(cell_size);
    }

    let [dx, dy, dz] = dimensions.map(|d| d as usize);
    let mut buckets: Vec<Vec<u16>> = vec![Vec::new(); dx * dy * dz];
    let to_cell = |pos: [f32; 3]| -> [usize; 3] {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "clamped to grid bounds"
        )]
        std::array::from_fn(|axis| {
            let max_i = (dimensions[axis] - 1) as f32;
            ((pos[axis] - origin[axis]) / cell_size)
                .floor()
                .clamp(0.0, max_i) as usize
        })
    };

    for (idx, &(low, high)) in boxes.iter().enumerate() {
        let Ok(probe_idx) = u16::try_from(idx) else {
            break;
        };
        let min_c = to_cell(low);
        let max_c = to_cell(high);
        for z in min_c[2]..=max_c[2] {
            for y in min_c[1]..=max_c[1] {
                for x in min_c[0]..=max_c[0] {
                    buckets[x + dx * (y + dy * z)].push(probe_idx);
                }
            }
        }
    }

    let mut dedup: HashMap<Vec<u16>, u32> = HashMap::new();
    let mut probe_indices = Vec::new();
    let mut cells = Vec::with_capacity(buckets.len());
    for list in buckets {
        if list.is_empty() {
            cells.push([0, 0]);
            continue;
        }
        #[allow(clippy::cast_possible_truncation, reason = "probe count <= 1024")]
        let count = list.len() as u32;
        if let Some(&offset) = dedup.get(&list) {
            cells.push([offset, count]);
        } else {
            #[allow(clippy::cast_possible_truncation, reason = "grid index buffer fits u32")]
            let offset = probe_indices.len() as u32;
            probe_indices.extend_from_slice(&list);
            dedup.insert(list, offset);
            cells.push([offset, count]);
        }
    }

    NativeIblLookupGrid {
        origin,
        cell_size,
        dimensions,
        cells,
        probe_indices,
    }
}

fn convert_local_light(light: BakedLocalLight) -> NativeLocalLight {
    let kind = match light.kind {
        BakedLocalLightKind::Barn => NativeLocalLightKind::Barn,
        BakedLocalLightKind::Omni => NativeLocalLightKind::Omni,
        BakedLocalLightKind::Rect => NativeLocalLightKind::Rect,
        BakedLocalLightKind::Spot => NativeLocalLightKind::Spot,
    };
    let s: BakedLocalLightShape = light.shape_size;
    let (cookie, cookie_texture) = match light.cookie {
        Some(raw) => {
            if let Some((path, hex)) = raw.split_once("#rgb32=") {
                let decoded = decode_rgb32_cookie(hex);
                (Some(path.to_owned()), decoded)
            } else {
                (Some(raw), None)
            }
        }
        None => (None, None),
    };
    NativeLocalLight {
        kind,
        position: light.position,
        direction: light.direction,
        right: light.right,
        up: light.up,
        color: light.color,
        lumens: light.lumens,
        range: light.range,
        falloff: light.falloff,
        shape_size: NativeLocalLightShape {
            width: s.width,
            height: s.height,
            inverse_near: s.inverse_near,
            shear: s.shear,
            soft_x: s.soft_x,
            soft_y: s.soft_y,
            skirt: s.skirt,
            skirt_near: s.skirt_near,
            roundness: s.roundness,
            inner_angle: s.inner_angle,
            outer_angle: s.outer_angle,
            angle_segment_half_length: s.angle_segment_half_length,
        },
        baked_shadow_index: light.baked_shadow_index,
        min_roughness: light.min_roughness,
        distance_fade: light.distance_fade,
        priority: light.priority,
        render_diffuse: light.render_diffuse,
        render_specular: light.render_specular,
        illumination: light.illumination,
        cookie,
        cookie_texture,
    }
}

fn decode_rgb32_cookie(hex: &str) -> Option<NativeLightCookie> {
    const EDGE: u32 = 32;
    const PIXELS: usize = (EDGE * EDGE) as usize;
    let bytes = hex.as_bytes();
    if bytes.len() != PIXELS * 6 {
        return None;
    }
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut rgba8 = Vec::with_capacity(PIXELS * 4);
    for chunk in bytes.as_chunks::<6>().0 {
        let r = (nibble(chunk[0])? << 4) | nibble(chunk[1])?;
        let g = (nibble(chunk[2])? << 4) | nibble(chunk[3])?;
        let b = (nibble(chunk[4])? << 4) | nibble(chunk[5])?;
        rgba8.extend_from_slice(&[r, g, b, 255]);
    }
    Some(NativeLightCookie {
        width: EDGE,
        height: EDGE,
        rgba8,
    })
}

const fn convert_sky_effect_address(a: SkyEffectAddress) -> NativeSkyEffectAddress {
    match a {
        SkyEffectAddress::Repeat => NativeSkyEffectAddress::Repeat,
        SkyEffectAddress::Mirror => NativeSkyEffectAddress::Mirror,
        SkyEffectAddress::Clamp => NativeSkyEffectAddress::Clamp,
    }
}

const fn convert_sky_effect_blend(b: SkyEffectBlend) -> NativeSkyEffectBlend {
    match b {
        SkyEffectBlend::Translucent => NativeSkyEffectBlend::Translucent,
        SkyEffectBlend::Additive => NativeSkyEffectBlend::Additive,
    }
}

const fn convert_sky_effect_fade(f: &SkyEffectFade) -> NativeSkyEffectFade {
    NativeSkyEffectFade {
        min: f.min,
        max: f.max,
        falloff: f.falloff,
    }
}

const fn convert_sky_effect_feather(f: &SkyEffectFeather) -> NativeSkyEffectFeather {
    NativeSkyEffectFeather {
        distance: f.distance,
        falloff: f.falloff,
    }
}

fn convert_ambient(bundle: MapAmbientBundle) -> NativeAmbient {
    NativeAmbient {
        emitters: bundle
            .emitters
            .into_iter()
            .map(|e: MapParticleEmitter| NativeParticleEmitter {
                position: e.position,
                angles: e.angles,
                effect_name: e.effect_name,
                kind: match e.kind {
                    MapParticleKind::Rain => NativeParticleKind::Rain,
                    MapParticleKind::Waterfall => NativeParticleKind::Waterfall,
                    MapParticleKind::Steam => NativeParticleKind::Steam,
                    MapParticleKind::DustMotes => NativeParticleKind::DustMotes,
                    MapParticleKind::DustFog => NativeParticleKind::DustFog,
                    MapParticleKind::PaperDevil => NativeParticleKind::PaperDevil,
                    MapParticleKind::Other => NativeParticleKind::Other,
                },
                bounds: e.bounds,
                scale: e.scale,
                tint: e.tint,
                start_active: e.start_active,
                velocity: e.velocity,
                texture: e.texture,
                snapshot: e.snapshot,
            })
            .collect(),
        ropes: bundle
            .ropes
            .into_iter()
            .map(|r: MapRopeSegment| NativeRopeSegment {
                start: r.start,
                end: r.end,
                slack: r.slack,
                width: r.width,
                radius_scales: r.radius_scales,
                color: r.color,
                node_colors: r.node_colors,
                material: r.material,
                subdivisions: r.subdivisions,
            })
            .collect(),
        wind: bundle.wind.map(|w: MapWind| NativeWind {
            direction: w.direction,
            min_speed: w.min_speed,
            max_speed: w.max_speed,
            gust_interval: w.gust_interval,
            gust_speed: w.gust_speed,
            gust_duration: w.gust_duration,
        }),
    }
}

// ── Material tint baking & cutout mip coverage thresholds ───────────────────────────────

fn linear_to_srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// Applies `material tint * mix(1, linear(instance), model_tint_amount)` per vertex for
/// non-height-blended batches (height blends tint each layer independently from raw instance tints).
fn resolve_batch_tints(batch: &MapRenderBatch) -> Vec<[u8; 4]> {
    if matches!(batch.surface.blend.as_deref(), Some(Blend::Height { .. })) {
        return batch.tints.clone();
    }
    let amount = batch.surface.model_tint_amount;
    let table: [[u8; 256]; 3] = batch.surface.tint.map(|material| {
        std::array::from_fn(|byte| {
            #[allow(clippy::cast_precision_loss, reason = "a byte value")]
            let instance = srgb_to_linear(byte as f32 / 255.0);
            let total = material * ((1.0 - amount) + instance * amount);
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the byte range first"
            )]
            let encoded = (linear_to_srgb(total.clamp(0.0, 1.0)) * 255.0).round() as u8;
            encoded
        })
    });
    batch
        .tints
        .iter()
        .map(|&[r, g, b, a]| {
            [
                table[0][usize::from(r)],
                table[1][usize::from(g)],
                table[2][usize::from(b)],
                a,
            ]
        })
        .collect()
}

fn alpha_histogram(encoding: Encoding, mip: &NativeMip) -> Option<[usize; 256]> {
    let mut counts = [0; 256];
    match encoding {
        Encoding::Rgba8 => {
            for pixel in mip.data.as_chunks::<4>().0 {
                counts[usize::from(pixel[3])] += 1;
            }
        }
        Encoding::Bc3 | Encoding::Bc7 => {
            let (width, height) = (mip.width as usize, mip.height as usize);
            let mut decoded = vec![0; width * height];
            match encoding {
                Encoding::Bc3 => {
                    texture2ddecoder::decode_bc3(&mip.data, width, height, &mut decoded)
                }
                _ => texture2ddecoder::decode_bc7(&mip.data, width, height, &mut decoded),
            }
            .ok()?;
            for pixel in decoded {
                counts[usize::from(pixel.to_le_bytes()[3])] += 1;
            }
        }
        _ => return None,
    }
    Some(counts)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "alpha bytes, texel counts and normalized thresholds"
)]
fn coverage_cutoffs(texture: &NativeTexture, reference: f32) -> Vec<f32> {
    if texture.mips.len() < 2 || !(0.0..1.0).contains(&reference) {
        return Vec::new();
    }
    let top = &texture.mips[0];
    let Some(base) = alpha_histogram(texture.encoding, top) else {
        return Vec::new();
    };
    let covered = base[(reference * 255.0).ceil() as usize..]
        .iter()
        .sum::<usize>();
    if covered == 0 || covered == top.width as usize * top.height as usize {
        return Vec::new();
    }
    let coverage = covered as f64 / (f64::from(top.width) * f64::from(top.height));
    let mut thresholds = vec![reference];
    for mip in &texture.mips[1..] {
        let Some(histogram) = alpha_histogram(texture.encoding, mip) else {
            return Vec::new();
        };
        let expected = (coverage * f64::from(mip.width) * f64::from(mip.height)).round() as usize;
        let mut kept = 0;
        let mut best = (usize::MAX, f32::INFINITY, reference);
        for (bin, count) in histogram.into_iter().enumerate().rev() {
            kept += count;
            let cutoff = bin as f32 / 255.0;
            if cutoff < reference * 0.45 || cutoff > 0.98 {
                continue;
            }
            let score = (kept.abs_diff(expected), (cutoff - reference).abs(), cutoff);
            if score.0 < best.0 || score.0 == best.0 && score.1 < best.1 {
                best = score;
            }
        }
        thresholds.push(best.2);
    }
    thresholds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_border_and_occlusion_convert_cleanly() {
        let border: LayerBorder = serde_json::from_value(serde_json::json!({
            "spread": 0.15,
            "softness": 0.2,
            "offset": -0.05,
            "layerAmount": [0.8, 0.2],
            "tintMask": true,
            "roughness": 0.4,
            "color": { "tint": [0.5, 0.4, 0.3], "mode": 2 }
        }))
        .unwrap();
        let converted = convert_layer_border(&border);
        assert_eq!(converted.spread, 0.15);
        assert_eq!(converted.softness, 0.2);
        assert_eq!(converted.offset, -0.05);
        assert_eq!(converted.layer_amount, [0.8, 0.2]);
        assert!(converted.tint_mask);
        assert_eq!(converted.roughness, Some(0.4));
        assert_eq!(
            converted.color,
            Some(NativeBorderColor {
                tint: [0.5, 0.4, 0.3],
                mode: 2
            })
        );

        let occlusion: LayerOcclusion = serde_json::from_value(serde_json::json!({
            "levels": [0.1, 0.5, 0.9],
            "combine": 0.25,
            "replace": 0.75,
            "surface": {
                "composition": [0.1, 0.9, 0.2, 0.8],
                "bevel": {
                    "spread": 0.12,
                    "softness": 0.08,
                    "offset": 0.02,
                    "strength": 0.6,
                    "curve": 1.5,
                    "layerAmount": [1.0, 0.5]
                }
            }
        }))
        .unwrap();
        let occ = convert_layer_occlusion(&occlusion);
        assert_eq!(occ.levels, [0.1, 0.5, 0.9]);
        assert_eq!(occ.combine, 0.25);
        assert_eq!(occ.replace, 0.75);
        let surf = occ.surface.expect("surface");
        assert_eq!(surf.composition, [0.1, 0.9, 0.2, 0.8]);
        let bevel = surf.bevel.expect("bevel");
        assert_eq!(bevel.strength, 0.6);
        assert_eq!(bevel.curve, 1.5);
        assert_eq!(bevel.layer_amount, [1.0, 0.5]);
    }

    #[test]
    fn ibl_lookup_grid_indexes_overlapping_probes() {
        let probe = |slice, origin: [f32; 3]| NativeReflectionProbe {
            slice,
            origin,
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            mins: [-64.0; 3],
            maxs: [64.0; 3],
            projection_mins: [-64.0; 3],
            projection_maxs: [64.0; 3],
            edge_fade: [16.0; 3],
            priority: 0,
            normalization: Some([0.0, 0.0, 0.0, 1.0]),
        };
        let grid = build_ibl_lookup_grid(&[probe(0, [0.0, 0.0, 0.0]), probe(1, [64.0, 0.0, 0.0])]);
        assert!(grid.dimensions.iter().all(|&d| d >= 1));
        assert!(grid.cells.iter().any(|&[_, count]| count == 2));
    }

    #[test]
    fn decodes_inline_rgb32_cookie_texels() {
        let mut hex = String::with_capacity(32 * 32 * 6);
        for _ in 0..(32 * 32) {
            hex.push_str("12ab34");
        }
        let cookie = decode_rgb32_cookie(&hex).expect("valid cookie");
        assert_eq!((cookie.width, cookie.height), (32, 32));
        assert_eq!(cookie.rgba8.len(), 32 * 32 * 4);
        assert_eq!(&cookie.rgba8[..4], &[0x12, 0xab, 0x34, 0xff]);
    }

    #[test]
    fn assemble_native_scene_preserves_full_lighting_sky_props_visibility_and_ambient() {
        use crate::map_render::sky::effects::SkyEffectParams;
        use crate::map_scene::shading::{MapMaterialResponse, ReflectionProbe};
        use crate::SurfaceMaterial;

        let mut textures = Textures::default();
        let rgba_chain = || VtexMipChain {
            encoding: VtexEncoding::Rgba8,
            reflectivity: [0.5; 3],
            mips: vec![VtexMip {
                width: 2,
                height: 2,
                data: vec![255; 16],
            }],
        };
        textures.colors.insert("base.vtex".into(), rgba_chain());
        textures.colors.insert("n0.vtex".into(), rgba_chain());
        textures.colors.insert("n1.vtex".into(), rgba_chain());
        textures.colors.insert("n2.vtex".into(), rgba_chain());
        textures.colors.insert("sky_cloud.vtex".into(), rgba_chain());
        textures
            .volumes
            .insert("foliage_noise.vtex".into(), ([2, 2, 2], vec![128; 32]));

        let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let surface = SurfaceMaterial {
            shader: "csgo_foliage".into(),
            color_texture: Some("base.vtex".into()),
            tint: [1.0; 3],
            model_tint_amount: 1.0,
            tint_mask: None,
            surface_layers: vec![
                super::super::SurfaceLayer {
                    normal_roughness: Some("n0.vtex".into()),
                    normal_uv: identity,
                    normal_uv_set: 1,
                    occlusion: None,
                    occlusion_channel: OcclusionChannel::R,
                    occlusion_uv: identity,
                    occlusion_uv_set: 1,
                },
                super::super::SurfaceLayer {
                    normal_roughness: Some("n1.vtex".into()),
                    normal_uv: [2.0, 0.0, 0.0, 0.0, 2.0, 0.0],
                    normal_uv_set: 2,
                    occlusion: None,
                    occlusion_channel: OcclusionChannel::B,
                    occlusion_uv: identity,
                    occlusion_uv_set: 1,
                },
                super::super::SurfaceLayer {
                    normal_roughness: Some("n2.vtex".into()),
                    normal_uv: identity,
                    normal_uv_set: 1,
                    occlusion: None,
                    occlusion_channel: OcclusionChannel::A,
                    occlusion_uv: identity,
                    occlusion_uv_set: 1,
                },
            ],
            alpha: AlphaMode::Opaque,
            opacity: 1.0,
            two_sided: true,
            dont_flip_backface_normals: true,
            no_shadow_cast: true,
            alpha_edge_strength: Some(0.35),
            uv_model_scale_axes: [None; 2],
            two_texture: None,
            overlay: false,
            second_uv_set: false,
            uv_scale: [1.0; 2],
            uv_offset: [0.0; 2],
            unlit: false,
            scroll: [0.25, -0.5],
            animation: Some(Animation {
                grid: [4, 4],
                frames: 16,
                frame_seconds: 0.05,
                offset_seconds: 0.1,
            }),
            blend: None,
            color_adjust: Vec::new(),
            water: None,
            wetness: None,
            lift: 0.0,
        };
        let mut response = MapMaterialResponse {
            metalness: 0.75,
            reflectance: Some(0.08),
            metalness_texture: true,
            ..MapMaterialResponse::default()
        };
        response.effects.foliage = Some(crate::material::FoliageParams {
            surface: None,
            noise_map: Some("foliage_noise.vtex".into()),
            wind: Some(FoliageWind::Sway {
                sway: [0.2, 1.0, 0.5, 1.0],
                flutter: [0.1, 2.0, 1.0, 1.0],
            }),
        });
        let batch = MapRenderBatch {
            distance_fade: Some([0.0, 0.0, 0.0, 500.0, 1000.0]),
            material: "materials/test.vmat".into(),
            surface,
            response,
            overlay: false,
            overlay_order: 0,
            positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
            normals: Vec::new(),
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            tints: vec![[255; 4]; 3],
            uvs2: Vec::new(),
            paint: Vec::new(),
            colors: Vec::new(),
            light: BatchLight::None,
            triangles: vec![[0, 1, 2]],
        };
        let lighting = Lighting {
            bloom: Some(Bloom {
                add_strength: 0.5,
                screen_strength: 0.25,
                blur_strength: 0.1,
                threshold: 1.0,
                threshold_width: 0.5,
                skybox_strength: Some(0.2),
                start_value: Some(0.8),
                blend_mode: Some(1),
                weights: [0.2; 5],
                tints: [[1.0; 3]; 5],
            }),
            color_correction: Some(super::super::ColorCorrection {
                size: 2,
                data: vec![0; 2 * 2 * 2 * 4],
            }),
            local_ibl: Some(LocalIbl {
                slices: 1,
                mips: vec![vec![0; REFLECTION_EDGE * REFLECTION_EDGE * 4]],
                probes: vec![ReflectionProbe {
                    normalization: Some([0.0, 0.0, 0.0, 1.0]),
                    slice: 0,
                    origin: [0.0; 3],
                    rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    mins: [-128.0; 3],
                    maxs: [128.0; 3],
                    projection_mins: [-128.0; 3],
                    projection_maxs: [128.0; 3],
                    edge_fade: [16.0; 3],
                    priority: 1,
                }],
            }),
            wet_weather: Some(crate::material::WetWeather {
                coverage: 0.8,
                drying: 0.1,
                rain: 0.6,
                ripples: 0.9,
                direction: 45.0,
            }),
            ..Lighting::default()
        };

        let scene = assemble_native_scene(
            NativeInput {
                batches: vec![batch],
                visibility: None,
                dynamic_props: vec![DynamicProp {
                    identity: DynamicPropIdentity {
                        entity_index: 7,
                        hammer_unique_id: Some("42".into()),
                        kind: DynamicPropKind::RotatingDoor,
                        classname: "func_door_rotating".into(),
                        name: Some("squeaky".into()),
                        model: Some("models/door.vmdl".into()),
                        pivot_origin: [1.0, 2.0, 3.0],
                        initial_angles: [0.0, 90.0, 0.0],
                        initially_visible: true,
                        health: Some(100.0),
                        spawnflags: Some(4),
                        distance: Some(90.0),
                    },
                    geometry: Vec::new(),
                }],
                lighting,
                actor_lighting: Some(ActorLighting {
                    origin: [0.0; 3],
                    step: 96.0,
                    dimensions: [1, 1, 1],
                    data: vec![[128, 128, 128, 255]],
                }),
                probe_volumes: vec![NativeProbeVolume {
                    origin: [0.0; 3],
                    rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    scales: [1.0; 3],
                    mins: [-64.0; 3],
                    maxs: [64.0; 3],
                    dimensions: [1, 1, 1],
                    irradiance_rgb9e5: vec![0; 6],
                    sun_dimensions: [1, 1, 1],
                    sun: vec![255],
                }],
                has_light_probes: true,
                baked_local_lights: Vec::new(),
                ambient: MapAmbientBundle {
                    emitters: Vec::new(),
                    ropes: Vec::new(),
                    wind: Some(MapWind {
                        direction: [1.0, 0.0, 0.0],
                        min_speed: 10.0,
                        max_speed: 30.0,
                        gust_interval: [2.0, 5.0],
                        gust_speed: [5.0, 15.0],
                        gust_duration: 1.5,
                    }),
                },
                sky: Some(NativeSkyInput {
                    reference: [0.0; 3],
                    camera: SkyCamera {
                        origin: [0.0; 3],
                        scale: 16.0,
                    },
                    sun_direction: [0.0, 0.0, 1.0],
                    sun_color: [2.0, 1.8, 1.5],
                    fog: Atmosphere::default(),
                    fog_backdrop: None,
                    batches: Vec::new(),
                    effects: SkyEffectsBundle {
                        layers: vec![SkyEffectLayer {
                            material: "materials/effects/clouds.vmat".into(),
                            positions: vec![[0.0; 3]; 3],
                            normals: vec![[0.0, 0.0, 1.0]; 3],
                            uvs: vec![[0.0; 2]; 3],
                            tints: vec![[255; 4]; 3],
                            triangles: vec![[0, 1, 2]],
                            render_order: 1,
                            params: SkyEffectParams {
                                color_texture: "sky_cloud.vtex".into(),
                                masks: std::array::from_fn(|_| SkyEffectMask {
                                    texture: None,
                                    pan_speed: [0.0; 2],
                                    scale: [1.0; 2],
                                }),
                                tint_mask: None,
                                address: [SkyEffectAddress::Repeat; 2],
                                color_scroll: [0.0; 2],
                                color_boost: 1.5,
                                color_tint: [1.0; 3],
                                opacity_scale: 1.0,
                                fresnel: SkyEffectFade {
                                    min: 0.0,
                                    max: 1.0,
                                    falloff: 1.0,
                                },
                                fresnel_exponent: 1.0,
                                fade: SkyEffectFade {
                                    min: 0.0,
                                    max: 1.0,
                                    falloff: 1.0,
                                },
                                fade_distance: 1.0,
                                fog_enabled: true,
                                blend: SkyEffectBlend::Translucent,
                                two_sided: true,
                                flip_backface_normals: false,
                                depth_test: true,
                                depth_feather: None,
                            },
                        }],
                    },
                    ambient: MapAmbientBundle::default(),
                }),
                backdrop: None,
                fog_backdrop: None,
                environment_brdf: Some(vec![0; BRDF_EDGE * BRDF_EDGE * 4]),
                report: super::super::MapSceneReport::default(),
            },
            textures,
        );

        assert_eq!(scene.materials.len(), 1);
        let mat = &scene.materials[0];
        assert_eq!(mat.surface_layers.len(), 3);
        assert!(mat.normal0.is_some() && mat.normal1.is_some() && mat.normal2.is_some());
        assert_eq!(mat.metalness_texture, mat.texture);
        assert!(mat.dont_flip_backface_normals);
        assert_eq!(mat.scroll, [0.25, -0.5]);
        assert!(mat.animation.is_some());
        let foliage = mat.foliage.as_ref().expect("foliage");
        assert_eq!(foliage.noise_volume, Some(0));
        assert_eq!(scene.foliage_volumes.len(), 1);
        assert_eq!(scene.batches[0].distance_fade, Some([0.0, 0.0, 0.0, 500.0, 1000.0]));

        let lighting = &scene.lighting;
        assert!(lighting.bloom.is_some());
        assert!(lighting.color_correction.is_some());
        assert!(lighting.wet_weather.is_some());
        assert!(lighting.environment_brdf.is_some());
        let ibl = lighting.local_ibl.as_ref().expect("local_ibl");
        assert!(ibl.environment_brdf.is_some());
        assert_eq!(ibl.probes.len(), 1);
        let probes = lighting.actor_probes.as_ref().expect("actor_probes");
        assert_eq!(probes.volumes.len(), 1);
        assert!(probes.grid.is_some());

        let prop = &scene.dynamic_props[0];
        assert_eq!(prop.hammer_unique_id.as_deref(), Some("42"));
        assert_eq!(prop.classname, "func_door_rotating");
        assert_eq!(prop.model.as_deref(), Some("models/door.vmdl"));

        let sky = scene.sky.as_ref().expect("sky");
        assert_eq!(sky.sun_color, [2.0, 1.8, 1.5]);
        assert_eq!(sky.effects.layers.len(), 1);
        assert!(sky.effects.layers[0].params.color_texture.is_some());

        assert!(scene.ambient.wind.is_some());
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn loads_real_cs2_maps_with_full_lighting_ibl_probes_visibility_and_materials() {
        let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
        let store = crate::Cs2AssetStore::open(root).unwrap();

        let mirage_sources = store.map_scene_sources("de_mirage").unwrap();
        let mirage = crate::load_native_map_scene(&mirage_sources).unwrap();
        assert!(mirage.lighting.lightmap.is_some());
        assert!(mirage.lighting.bloom.is_some());
        assert!(mirage.lighting.environment_brdf.is_some());
        let ibl = mirage.lighting.local_ibl.as_ref().expect("mirage local_ibl");
        assert_ne!(ibl.probes.len(), 0);
        assert_ne!(ibl.mips.len(), 0);
        assert!(ibl.environment_brdf.is_some());
        let probes = mirage
            .lighting
            .actor_probes
            .as_ref()
            .expect("mirage actor_probes");
        assert_ne!(probes.volumes.len(), 0);
        assert!(probes.grid.is_some());
        let vis = mirage.visibility.as_ref().expect("mirage visibility");
        assert!(vis.cluster_count > 0 && !vis.nodes.is_empty());
        assert!(mirage.batches.iter().any(|b| !b.visibility_runs.is_empty()));
        assert!(mirage.batches.iter().any(|b| !b.sections.is_empty()));
        let sky = mirage.sky.as_ref().expect("mirage 3D sky");
        assert_ne!(sky.effects.layers.len(), 0);
        assert_ne!(mirage.dynamic_props.len(), 0);
        assert!(
            mirage
                .dynamic_props
                .iter()
                .all(|p| !p.classname.is_empty())
        );
        assert!(
            mirage
                .materials
                .iter()
                .any(|m| !m.surface_layers.is_empty())
        );
        assert!(mirage.materials.iter().any(|m| !m.details.is_empty()));
        assert!(mirage.materials.iter().any(|m| m.self_illum.is_some()));
        assert!(mirage.materials.iter().any(|m| m.transmissive.is_some()));

        let anubis_sources = store.map_scene_sources("de_anubis").unwrap();
        let anubis = crate::load_native_map_scene(&anubis_sources).unwrap();
        assert!(anubis.materials.iter().any(|m| m.water.is_some()));
        assert!(
            anubis
                .materials
                .iter()
                .any(|m| m.water.as_ref().is_some_and(|w| w.foam_caustics.is_some()))
        );
        assert!(anubis.materials.iter().any(|m| m.foliage.is_some()));
        assert_ne!(anubis.foliage_volumes.len(), 0);
        assert!(
            !mirage.lighting.baked_local_lights.is_empty()
                || !anubis.lighting.baked_local_lights.is_empty()
        );
    }
}
