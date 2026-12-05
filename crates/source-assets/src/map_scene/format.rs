//! The `VMSC` v13 [container](crate::container). Manifest offsets count from
//! the start of the binary section.
use serde::{Deserialize, Serialize};

use super::{
    MAP_SCENE_MAX_BYTES,
    check::check,
    shading::{
        ActorLighting, Animation, Blend, Lighting, MapMaterialResponse, SurfaceLayer, Water,
    },
};
pub(crate) use crate::container::{Encoding, Mip, Texture};
use crate::{
    Result, SourceAssetError,
    container::Format,
    map_render::{
        ambient::MapAmbientBundle, lighting::BakedLocalLight, sky::effects::SkyEffectsBundle,
    },
};

pub(super) const FORMAT: Format = Format {
    magic: *b"VMSC",
    version: 13,
    limit: MAP_SCENE_MAX_BYTES,
    label: "map scene",
    bytes_label: "map scene bytes",
};
/// Index 65535 restarts a primitive in WebGL2, so it cannot name a vertex.
pub(super) const MAX_BATCH_VERTICES: usize = 65_535;
pub(super) const BRDF_EDGE: usize = 64;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Manifest {
    /// The grid of `batches`.
    pub(super) position: PositionGrid,
    /// Shared by the map's and the sky's materials.
    pub(super) textures: Vec<Texture>,
    pub(super) materials: Vec<Material>,
    /// In draw order.
    pub(super) batches: Vec<Batch>,
    /// Main-world Source 2 PVS. Absent on maps with no baked voxel visibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) visibility: Option<Visibility>,
    pub(super) dynamic_props: Vec<DynamicProp<PropGeometry>>,
    pub(super) lighting: Lighting<usize, usize>,
    pub(super) actor_lighting: Option<ActorLighting<usize>>,
    pub(super) has_light_probes: bool,
    pub(super) sky: Option<Sky>,
    pub(super) backdrop: Option<Backdrop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) fog_backdrop: Option<Backdrop>,
    /// RG16F split-sum table from the installed Source 2 engine.
    pub(super) environment_brdf: Option<usize>,
    pub(super) baked_local_lights: Vec<BakedLocalLight>,
    pub(super) ambient: MapAmbientBundle,
    pub(super) foliage_volumes: Vec<FoliageVolume>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Visibility {
    pub(super) min: [f32; 3],
    pub(super) max: [f32; 3],
    pub(super) grid_size: f32,
    pub(super) cluster_count: usize,
    pub(super) row_bytes: usize,
    pub(super) row_count: usize,
    pub(super) sky_cluster: usize,
    pub(super) sun_cluster: usize,
    pub(super) nodes: usize,
    pub(super) node_count: usize,
    pub(super) regions: usize,
    pub(super) region_count: usize,
    pub(super) masks: usize,
    pub(super) mask_count: usize,
    pub(super) rows: usize,
    pub(super) memberships: usize,
    pub(super) membership_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DynamicPropKind {
    Breakable,
    RotatingDoor,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DynamicProp<G> {
    #[serde(flatten)]
    pub(crate) identity: DynamicPropIdentity,
    pub(crate) geometry: G,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DynamicPropIdentity {
    /// Ordinal in the world's entity lumps, independent of renderability.
    pub(crate) entity_index: usize,
    pub(crate) hammer_unique_id: Option<String>,
    pub(crate) kind: DynamicPropKind,
    pub(crate) classname: String,
    pub(crate) name: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) pivot_origin: [f32; 3],
    /// Source pitch, yaw, roll in degrees. Apply Rz(yaw) Ry(pitch) Rx(roll).
    pub(crate) initial_angles: [f32; 3],
    pub(crate) initially_visible: bool,
    pub(crate) health: Option<f64>,
    pub(crate) spawnflags: Option<u32>,
    pub(crate) distance: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct PropGeometry {
    /// Local to the prop pivot, with entity scale and reference pose applied.
    pub(super) position: PositionGrid,
    /// Material and vertex streams shared with static batches. Probe lighting
    /// was sampled at each vertex's spawn position in world space.
    pub(super) batches: Vec<Batch>,
}

/// One grid for a whole batch list, so that surfaces lying on each other in
/// different batches are quantised identically: `p = origin + q * step`, in
/// Source units with Z up.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct PositionGrid {
    pub(super) origin: [f32; 3],
    pub(super) step: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Alpha {
    Opaque,
    Cutout,
    Blend,
    Additive,
    Multiply,
    Mod2x,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent material switches"
)]
pub(super) struct Material {
    /// sRGB base colour, layer 1 of a blend; absent means white, the colour
    /// coming from the tints.
    pub(super) texture: Option<usize>,
    /// An `r8` texture: where it is zero the tint does not apply.
    pub(super) tint_mask: Option<usize>,
    pub(super) surface_layers: Vec<SurfaceLayer<usize>>,
    pub(super) alpha: Alpha,
    /// Zero unless `alpha` is `cutout`.
    pub(super) alpha_cutoff: f32,
    /// Coverage-matched thresholds, beginning at the top mip.
    pub(super) alpha_cutoffs: Vec<f32>,
    pub(super) opacity: f32,
    pub(super) two_sided: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) dont_flip_backface_normals: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) no_shadow_cast: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) alpha_edge_strength: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) two_texture: Option<super::TwoTexture<usize>>,
    pub(super) uv_scale: [f32; 2],
    pub(super) uv_offset: [f32; 2],
    /// No lighting applies, and its batches carry no light.
    pub(super) unlit: bool,
    /// Coordinate units per second.
    pub(super) scroll: [f32; 2],
    pub(super) animation: Option<Animation>,
    pub(super) blend: Option<Blend<usize>>,
    pub(super) water: Option<Water<usize>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) wetness: Option<Box<crate::material::Wetness<usize>>>,
    pub(super) response: MapMaterialResponse<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Batch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) distance_fade: Option<[f32; 5]>,
    pub(super) material: usize,
    /// Lies on other geometry, so it needs a depth offset.
    pub(super) overlay: bool,
    /// Where overlays cover each other, the higher order lies on top.
    pub(super) order: i32,
    pub(super) vertex_count: usize,
    pub(super) index_count: usize,
    /// `uv = uv_origin + q * uv_step`.
    pub(super) uv_origin: [f32; 2],
    pub(super) uv_step: [f32; 2],
    /// Three u16 per vertex.
    pub(super) positions: usize,
    /// Two bytes per vertex, signed octahedral normal plus a missing sentinel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) normals: Option<usize>,
    /// Two u16 per vertex.
    pub(super) uvs: usize,
    /// The second coordinate set; absent reads as zero.
    pub(super) uvs2: Option<Uvs>,
    /// Four bytes per vertex, sRGB colour and linear alpha; absent when every
    /// vertex is untinted.
    pub(super) tints: Option<usize>,
    /// Four linear bytes per vertex whose meaning the material kind gives;
    /// absent is `(0, 0, 0, 255)`.
    pub(super) paint: Option<usize>,
    /// Four bytes per vertex of painted colour; absent is white.
    pub(super) colors: Option<usize>,
    /// Two u16 per vertex, unsigned normalised lightmap coordinates.
    pub(super) lightmap_uvs: Option<usize>,
    /// Four bytes per vertex: the probes' irradiance as `(rgb / 255)^2 * 4` and
    /// the share of the sun that reaches it. Present on every lit batch; where
    /// the batch is lightmapped its irradiance stands in for the lightmap where
    /// the baker left that unlit, the share of the sun is unused, and it is
    /// zero when the world has no probe volume.
    pub(super) light: Option<usize>,
    /// u16, counter-clockwise front faces.
    pub(super) indices: usize,
    /// Tighter culling bounds for consecutive ranges of the original indices.
    /// Empty when the whole draw is one range.
    pub(super) sections: Vec<Section>,
    /// View offset and count of consecutive PVS ranges, three u32s per range:
    /// exclusive end index, membership offset and membership count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) visibility_runs: Option<[usize; 2]>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Section {
    pub(super) index_count: usize,
    /// Conservative bounds in quantized position units.
    pub(super) min: [u16; 3],
    pub(super) max: [u16; 3],
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Uvs {
    pub(super) origin: [f32; 2],
    pub(super) step: [f32; 2],
    /// Two u16 per vertex.
    pub(super) offset: usize,
}

/// The 3D skybox: a small world drawn behind the map with a scaled camera.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Sky {
    /// Where the map places it, in map space.
    pub(super) reference: [f32; 3],
    pub(super) camera: SkyCamera,
    pub(super) sun_direction: [f32; 3],
    pub(super) sun_color: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) fog: Option<super::Atmosphere>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) fog_backdrop: Option<Backdrop>,
    /// The grid of `batches`, in sky space.
    pub(super) position: PositionGrid,
    /// In draw order; never lit by the map's lightmap.
    pub(super) batches: Vec<Batch>,
    pub(super) effects: SkyEffectsBundle,
    pub(super) effect_textures: std::collections::BTreeMap<String, usize>,
    pub(super) ambient: MapAmbientBundle,
}

/// `sky position = (camera position - reference) / scale + origin`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct SkyCamera {
    pub(crate) origin: [f32; 3],
    pub(crate) scale: f32,
}

/// The 2D sky: a cube of unsigned BC6H levels behind everything.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Backdrop {
    /// Face edge of the first level.
    pub(super) size: u32,
    /// Level `i` has the edge `size >> i` and holds +X -X +Y -Y +Z -Z.
    pub(super) mips: Vec<Level>,
    /// Linear multiplier.
    pub(super) intensity: [f32; 3],
    /// Material rotation in turns, horizon offset, render-only gain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) shader: Option<[f32; 3]>,
    /// Degrees about the vertical axis.
    pub(super) yaw: f32,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct FoliageVolume {
    pub(super) dimensions: [u32; 3],
    pub(super) offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Level {
    pub(super) offset: usize,
    pub(super) length: usize,
}

pub(super) fn invalid(message: impl std::fmt::Display) -> SourceAssetError {
    FORMAT.invalid(message)
}

/// Put the header and manifest in front of the binary section.
pub(super) fn container(manifest: &Manifest, binary: Vec<u8>, limit: usize) -> Result<Vec<u8>> {
    FORMAT.seal(manifest, binary, limit)
}

/// Check an artifact read back from disk: container, checksum, that every view
/// lies inside the binary section and that references and indices are in range.
///
/// # Errors
/// Returns [`SourceAssetError::InvalidResource`] or
/// [`SourceAssetError::LimitExceeded`].
pub fn validate_map_scene(bytes: &[u8]) -> Result<()> {
    parse(bytes).map(drop)
}

/// The manifest and binary section of an artifact whose checksum, views and
/// references all hold.
pub(super) fn parse(bytes: &[u8]) -> Result<(Manifest, &[u8])> {
    let (manifest, binary) = FORMAT.open(bytes)?;
    check(&manifest, binary)?;
    Ok((manifest, binary))
}

/// The bytes of one manifest view.
pub(super) fn view(binary: &[u8], offset: usize, length: usize) -> Result<&[u8]> {
    FORMAT.view(binary, offset, length)
}
