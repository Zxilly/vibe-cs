use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::super::shading::{ActorLighting, Atmosphere, Lighting};
use super::lighting_types::{NativeAtmosphere, NativeFogLayer, NativeLighting};
use super::material_effects_types::{
    NativeBatch, NativeDynamicProp, NativeFoliageVolume, NativeMaterial, NativeVisibility,
};
use super::material_types::{Encoding, NativeTexture};
use crate::{
    MapRenderBatch, NativeSpriteSheet, VtexMip, VtexMipChain,
    map_light_probes::NativeProbeVolume,
    map_render::{
        WorldVisibility, ambient::MapAmbientBundle, lighting::BakedLocalLight,
        sky::effects::SkyEffectsBundle,
    },
};
// ── Skybox effects & ambient entities ───────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeSkyEffectAddress {
    Repeat,
    Mirror,
    Clamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeSkyEffectBlend {
    Translucent,
    Additive,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeSkyEffectMask {
    pub texture: Option<usize>,
    pub pan_speed: [f32; 2],
    pub scale: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeSkyEffectFade {
    pub min: f32,
    pub max: f32,
    pub falloff: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeSkyEffectFeather {
    pub distance: f32,
    pub falloff: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeSkyEffectLayer {
    pub material: String,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub positions: Vec<[f32; 3]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub normals: Vec<[f32; 3]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub uvs: Vec<[f32; 2]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub tints: Vec<[u8; 4]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub indices: Vec<u32>,
    pub render_order: i32,
    pub params: NativeSkyEffectParams,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NativeSkyEffects {
    pub layers: Vec<NativeSkyEffectLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeParticleKind {
    Rain,
    Waterfall,
    Steam,
    DustMotes,
    DustFog,
    PaperDevil,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeCableMaterial {
    /// Linear RGB from the color texture's smallest stored mip.
    pub albedo_tint: [f32; 3],
    pub metalness: f32,
    /// Source 2 hemi-octahedral normal in the packed texture's RG channels.
    pub normal_octahedral: [f32; 2],
    pub roughness: f32,
    /// Dielectric Fresnel reflectance at normal incidence.
    pub reflectance: f32,
    pub ambient_occlusion: f32,
}

impl Default for NativeCableMaterial {
    fn default() -> Self {
        Self {
            albedo_tint: [1.0; 3],
            metalness: 0.0,
            normal_octahedral: [128.0 / 255.0; 2],
            roughness: 0.5,
            reflectance: 0.04,
            ambient_occlusion: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeRopeSegment {
    /// Settled Source-space particle centres, including both pinned endpoints.
    pub particles: Vec<[f32; 3]>,
    /// Base diameter in Source units.
    pub width: f32,
    /// Per-endpoint horizontal and vertical radius multipliers.
    pub radius_scales: [[f32; 2]; 2],
    /// Authored sRGB tint.
    pub color: [f32; 3],
    pub node_colors: [[f32; 3]; 2],
    pub material: Option<String>,
    pub cable_material: Option<NativeCableMaterial>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeWind {
    pub direction: [f32; 3],
    pub min_speed: f32,
    pub max_speed: f32,
    pub gust_interval: [f32; 2],
    pub gust_speed: [f32; 2],
    pub gust_duration: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeAmbient {
    pub emitters: Vec<NativeParticleEmitter>,
    pub spritecards: BTreeMap<String, NativeSpriteSheet>,
    pub ropes: Vec<NativeRopeSegment>,
    pub wind: Option<NativeWind>,
    pub gradient_fog: Option<NativeFogLayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeBackdrop {
    pub size: u32,
    #[serde(with = "crate::fast_serde::bytes_vec")]
    pub levels: Vec<Vec<u8>>,
    pub intensity: [f32; 3],
    pub shader: Option<[f32; 3]>,
    pub yaw: f32,
}

/// Complete in-memory Source 2 map scene ready for direct GPU upload by `vibe-cs-renderer`.
#[derive(Debug, Serialize, Deserialize)]
pub struct NativeMapScene {
    pub shot_geometry: std::sync::Arc<crate::NativeShotGeometry>,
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
    pub report: super::super::MapSceneReport,
}

// ── Shared internal geometry/asset descriptors used by `map_render` & `gather` ──────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DynamicPropKind {
    Breakable,
    RotatingDoor,
    /// A `func_rotating` that starts on and spins at its `maxspeed`.
    Rotating,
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
    /// Degrees per second about Source pitch, yaw and roll for spinning props.
    pub(crate) angular_velocity: Option<[f32; 3]>,
}

/// `sky position = R(angles)^-1 * (camera position - reference) / scale + origin`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SkyCamera {
    pub origin: [f32; 3],
    pub scale: f32,
    /// Source pitch, yaw and roll of the `sky_camera`, in degrees.
    pub angles: [f32; 3],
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
pub(in super::super) struct Textures {
    pub(in super::super) colors: BTreeMap<String, VtexMipChain>,
    pub(in super::super) masks: BTreeMap<String, Vec<VtexMip>>,
    pub(in super::super) volumes: BTreeMap<String, ([u32; 3], Vec<u8>)>,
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

pub(in super::super) struct NativeInput {
    pub(in super::super) shot_geometry: std::sync::Arc<crate::NativeShotGeometry>,
    pub(in super::super) batches: Vec<MapRenderBatch>,
    pub(in super::super) visibility: Option<WorldVisibility>,
    pub(in super::super) dynamic_props: Vec<DynamicProp<Vec<MapRenderBatch>>>,
    pub(in super::super) lighting: Lighting<LightmapImage, Vec<u8>>,
    pub(in super::super) actor_lighting: Option<ActorLighting<Vec<[u8; 4]>>>,
    pub(in super::super) probe_volumes: Vec<NativeProbeVolume>,
    pub(in super::super) has_light_probes: bool,
    pub(in super::super) baked_local_lights: Vec<BakedLocalLight>,
    pub(in super::super) ambient: MapAmbientBundle,
    pub(in super::super) sky: Option<NativeSkyInput>,
    pub(in super::super) backdrop: Option<SceneBackdrop>,
    pub(in super::super) fog_backdrop: Option<SceneBackdrop>,
    pub(in super::super) environment_brdf: Option<Vec<u8>>,
    pub(in super::super) report: super::super::MapSceneReport,
}

pub(in super::super) struct NativeSkyInput {
    pub(in super::super) reference: [f32; 3],
    pub(in super::super) camera: SkyCamera,
    pub(in super::super) sun_direction: [f32; 3],
    pub(in super::super) sun_color: [f32; 3],
    pub(in super::super) fog: Atmosphere,
    pub(in super::super) fog_backdrop: Option<SceneBackdrop>,
    pub(in super::super) batches: Vec<MapRenderBatch>,
    pub(in super::super) effects: SkyEffectsBundle,
    pub(in super::super) ambient: MapAmbientBundle,
}
