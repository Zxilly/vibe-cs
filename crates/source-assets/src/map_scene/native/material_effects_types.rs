use serde::{Deserialize, Serialize};

use super::super::shading::DetailMode;
use super::material_types::{
    NativeAlphaMode, NativeAnimation, NativeBlend, NativeBlendMask, NativeColorOverlay,
    NativeLayerOcclusion, NativeSurfaceLayer, NativeTwoTexture, NativeWater,
};
use super::scene_types::DynamicPropKind;
/// `csgo_glass` transmission and roughness parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeGlass {
    pub tint: Option<usize>,
    pub opacity_range: [f32; 2],
    pub refract_min_roughness: f32,
    pub model_tint_amount: f32,
    pub opaque_cubemap_refraction: bool,
    pub fog_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeParallaxLayer {
    pub color: usize,
    pub offset: f32,
    pub refraction: f32,
    pub blur: [f32; 2],
    pub emissive: [f32; 3],
}

/// `csgo_simple_3layer_parallax` interior/window parallax parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeParallax {
    pub mask: usize,
    pub layers: [NativeParallaxLayer; 2],
    pub emissive_fresnel: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeTransmissive {
    pub texture: Option<usize>,
    pub use_albedo: bool,
    pub disable_shadows: bool,
}

/// Foliage normal/roughness and vertex lighting overrides.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeFoliageSurface {
    pub normal_roughness: [f32; 3],
    pub vertex_lighting: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeFoliageNoise {
    pub scale: [f32; 3],
    pub speed: [f32; 3],
    pub strength: f32,
    pub falloff: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeFoliageVolume {
    pub dimensions: [u32; 3],
    #[serde(with = "crate::fast_serde::bytes")]
    pub data: Vec<u8>,
}

/// Complete foliage shader data (`csgo_foliage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeFoliage {
    pub surface: Option<NativeFoliageSurface>,
    /// Index into [`NativeMapScene::foliage_volumes`].
    pub noise_volume: Option<usize>,
    pub wind: Option<NativeFoliageWind>,
    pub alpha_cutoffs: Vec<f32>,
    pub alpha_edge_strength: Option<f32>,
    pub transmissive: Option<NativeTransmissive>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeWetHeight {
    pub texture: usize,
    pub uv: [f32; 6],
    pub uv_set: u8,
    pub scale: f32,
    pub zero: f32,
}

/// Environment wetness / puddle parameters (`F_WETNESS`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Direct and indirect specular feature bits from the compiled VMAT.
    pub specular: [bool; 2],
    /// `csgo_vertexlitgeneric` `g_flAmbientOcclusionScale`. Zero selects the raw AO sample.
    pub ambient_occlusion_scale: f32,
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
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeBatchSection {
    pub index_count: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Consecutive index range sharing a set of PVS visibility clusters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeVisibilityRun {
    pub end_index: u32,
    pub membership_offset: u32,
    pub membership_count: u32,
}

/// Source 2 voxel visibility octree (`world_visibility.vvis` VXVS) and cluster membership arena.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeVisibility {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub grid_size: f32,
    pub cluster_count: usize,
    pub row_bytes: usize,
    pub row_count: usize,
    pub sky_cluster: usize,
    pub sun_cluster: usize,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub nodes: Vec<[u32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub regions: Vec<[u32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub masks: Vec<u64>,
    #[serde(with = "crate::fast_serde::bytes")]
    pub rows: Vec<u8>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub enclosed_lists: Vec<[u32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub enclosed_clusters: Vec<u16>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub memberships: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeBatch {
    pub material: usize,
    pub overlay: bool,
    pub order: i32,
    pub distance_fade: Option<[f32; 5]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub positions: Vec<[f32; 3]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub normals: Vec<[f32; 3]>,
    /// Authored tangents in Source world space with the bitangent sign in `w` (VRF
    /// `GetBitangent`: `cross(N, T) * w`), parallel to `positions`; zero where a vertex has
    /// none and empty when no draw in the batch carried a tangent stream.
    #[serde(default, with = "crate::fast_serde::pod_vec")]
    pub tangents: Vec<[f32; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub uvs: Vec<[f32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub uvs2: Vec<[f32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub lightmap_uvs: Vec<[f32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub tints: Vec<[u8; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub vlight: Vec<[u8; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub paint: Vec<[u8; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub colors: Vec<[u8; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub indices: Vec<u32>,
    pub sections: Vec<NativeBatchSection>,
    pub visibility_runs: Vec<NativeVisibilityRun>,
    pub has_lightmap: bool,
    pub has_vertex_light: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// Degrees per second about Source pitch, yaw and roll for spinning props.
    pub angular_velocity: Option<[f32; 3]>,
    pub batches: Vec<NativeBatch>,
}
