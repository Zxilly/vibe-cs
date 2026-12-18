//! A map's static render geometry, in Source coordinates (Z up, game units),
//! grouped by material, with its baked light and its skies.
//!
//! Placement follows `ValveResourceFormat` `GltfModelExporter.World.cs`,
//! `GltfModelExporter.Mesh.cs`, `WorldNode.cs` and `WorldNodeLoader.cs`,
//! revision de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Assembled are what the world nodes place (scene objects, aggregate fragments
//! and clutter, with the vertex paint the nodes bind to single draw calls), the
//! models of the entities shown at the start of a round ([`props`]), the 3D
//! skybox as a second world, and the 2D sky ([`sky`]). Projected world-node
//! overlays are clipped to the opaque receivers after placing the models.
//! The hanging wires of `path_particle_rope_clientside` name no model.
//! Materials, models and layers that are left out are counted there. A material
//! that cannot be used is such a case, not a failure: the caller decides how
//! much may be missing.
//!
//! Water is raised by its plane offset and given the depth measured under it.
//!
//! Every lit vertex gets the map's baked light: it is lit from the light probes
//! after placement, and draws that are lightmapped keep their lightmap
//! coordinates as well. The probes' irradiance stands in where the baker left
//! the lightmap unlit, as it does for surfaces no player sees.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    Result, SkipReason, VpkArchive,
    map_scene::{Lighting, LightmapImage, MapMaterialResponse, SceneBackdrop},
    material::SurfaceMaterial,
};

pub(crate) mod ambient;
mod baked_texture;
mod entities;
pub(crate) mod lighting;
pub(crate) mod material;
pub(crate) mod model;
mod overlays;
pub(crate) mod pose;
mod probes;
mod props;
#[cfg(test)]
mod real_map;
mod reflections;
pub(crate) mod sky;
mod streams;
#[cfg(test)]
mod tests;
mod vbib;
pub(crate) mod visibility;
mod water_depth;
mod world_build;

#[allow(
    unused_imports,
    reason = "shared across map_render submodules and tests"
)]
use model::Model;
pub(crate) use probes::load_probe_volumes;
pub(crate) use sky::SkyRender;
#[allow(
    unused_imports,
    reason = "shared across map_render submodules and tests"
)]
use world_build::{
    Assembler, AssetSource, Packages, Placement, Transform, assemble, byte_tint, invalid,
    is_overlay, items, skin, text, too_many_triangles, word, world,
};

// Shipped maps differ widely: Mirage draws 1.2 million world triangles and
// Ancient 9.4 million.
const MAX_TRIANGLES: usize = 16_000_000;
// Layers other than this one are toggled by game logic.
const BASE_LAYER: &str = "world_layer_base";
const OVERLAY_FLAG: u64 = 0x2000;
const OVERLAY_NAME: &str = "OBJECT_TYPE_OVERLAY";
/// What a vertex without painted weights reads as.
const UNPAINTED: [u8; 4] = [0, 0, 0, 255];

#[derive(Debug, Default)]
pub(crate) struct MapRender {
    /// Sorted by `overlay_order`, then material path, then `overlay`, so that
    /// drawing in sequence layers decals the way the map orders them.
    pub(crate) batches: Vec<MapRenderBatch>,
    pub(crate) visibility: Option<WorldVisibility>,
    /// What lights the batches.
    pub(crate) lighting: Lighting<LightmapImage, Vec<u8>>,
    pub(crate) actor_lighting: Option<crate::map_scene::ActorLighting<Vec<[u8; 4]>>>,
    pub(crate) probe_volumes: Vec<crate::map_light_probes::NativeProbeVolume>,
    pub(crate) has_light_probes: bool,
    pub(crate) baked_local_lights: Vec<lighting::BakedLocalLight>,
    pub(crate) ambient: ambient::MapAmbientBundle,
    /// The 3D skybox, a world of its own; it has no skies.
    pub(crate) sky: Option<Box<SkyRender>>,
    /// The 2D sky.
    pub(crate) backdrop: Option<SceneBackdrop>,
    pub(crate) fog_backdrop: Option<SceneBackdrop>,
    pub(crate) report: MapRenderReport,
}

/// Triangles sharing one material, already placed in the world.
#[derive(Debug)]
pub(crate) struct MapRenderBatch {
    pub(crate) distance_fade: Option<[f32; 5]>,
    /// Source resource name (`materials/....vmat`); the compiled entry appends
    /// `_c`. Placement overrides and skins are already applied.
    pub(crate) material: String,
    /// How to draw that material.
    pub(crate) surface: SurfaceMaterial,
    pub(crate) response: MapMaterialResponse<String>,
    /// The placement is a decal lying on other geometry, so it needs a depth
    /// offset to win against the surface under it.
    pub(crate) overlay: bool,
    /// Where decals cover each other, the higher order lies on top.
    pub(crate) overlay_order: i32,
    pub(crate) positions: Vec<[f32; 3]>,
    /// Authored foliage normals in placement space. Zero denotes missing data.
    pub(crate) normals: Vec<[f32; 3]>,
    /// Authored tangents in placement space, bitangent sign in `w`; parallel to
    /// `positions` or empty, zero where a vertex has none.
    pub(crate) tangents: Vec<[f32; 4]>,
    /// The coordinate set the material's colour texture is laid out on, as
    /// stored, with the origin at the texture's top left.
    pub(crate) uvs: Vec<[f32; 2]>,
    /// Per-vertex placement tint: sRGB colour, linear alpha. The material's own
    /// colour parameters are not included.
    pub(crate) tints: Vec<[u8; 4]>,
    /// The second coordinate set, for materials that sample it as well; `uvs`
    /// then holds the first one. This and
    /// the two streams below are empty or hold one value per vertex: a draw
    /// without the stream inside a batch that has it is filled with what an
    /// absent stream reads as.
    pub(crate) uvs2: Vec<[f32; 2]>,
    /// Linear weights whose meaning the material kind gives; absent is
    /// `(0, 0, 0, 255)`.
    pub(crate) paint: Vec<[u8; 4]>,
    /// Painted vertex colour as stored; absent is white.
    pub(crate) colors: Vec<[u8; 4]>,
    pub(crate) light: BatchLight,
    /// Counter-clockwise front faces.
    pub(crate) triangles: Vec<[u32; 3]>,
}

/// The baked light of a batch's vertices. Every vertex of a lit material has
/// the light of the probes around it, and where the draw is lightmapped its
/// lightmap coordinates as well; a batch of an unlit material has neither.
#[derive(Debug, Default)]
pub(crate) enum BatchLight {
    #[default]
    None,
    /// Lightmap coordinates as stored, unsigned normalised, and the probe
    /// light, whose irradiance stands in wherever the baker left the lightmap
    /// unlit ([`probes::unbaked`]); all zero without probe volumes.
    Lightmap {
        coordinates: Vec<[u16; 2]>,
        light: Vec<[u8; 4]>,
    },
    /// Irradiance as `(rgb / 255)^2 * 4` and the visible share of the sun.
    Vertex(Vec<[u8; 4]>),
}

/// How the vertices were lit, and what stood in for missing lighting data.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingReport {
    pub lightmapped_vertices: u64,
    pub probe_lit_vertices: u64,
    pub unlit_vertices: u64,
    pub probe_volumes: usize,
    /// Volumes left out because their box or atlas cannot be read.
    pub unread_probe_volumes: usize,
    /// Probe lit vertices that no volume contains; the nearest one lit them.
    pub outside_probe_vertices: u64,
    /// Lit draws that say they are lightmapped but bind no lightmap coordinates
    /// that can be read. The probes light them.
    pub draws_without_lightmap_uv: usize,
    /// What could not be had from the map, and why.
    pub fallbacks: BTreeMap<LightingFallback, String>,
}

/// A part of a map's lighting and what is drawn when it cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum LightingFallback {
    /// An entity lump cannot be read, and what it holds is missing: its sun,
    /// tone mapping volume, light probes, entity models or skies.
    Entities,
    /// No sun.
    Sun,
    /// A nearly linear tone curve at exposure one.
    Tonemap,
    /// Invalid bloom parameters disable scene bloom.
    Bloom,
    /// Unusable color correction leaves the scene ungraded.
    ColorCorrection,
    /// Every lit vertex takes its light from the probes.
    Lightmap,
    /// The baked irradiance remains isotropic.
    DirectionalLightmap,
    /// Local reflections fall back to the sky.
    LocalIbl,
    /// Volumes that cannot be read are left out. With none at all, an even
    /// irradiance of one half and the full sun.
    Probes,
}

/// What was assembled, and what was left out and why.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapRenderReport {
    pub world_nodes: usize,
    pub projected_overlay_triangles: usize,
    pub skipped_projected_overlays: usize,
    /// Draw calls emitted, counting each placement.
    pub placed_draws: usize,
    /// Of those, placements that move, rotate or scale their model.
    pub transformed_draws: usize,
    pub mirrored_draws: usize,
    /// Emitted draws without the coordinate set their material samples; their
    /// UVs are zero, or the base set when only the second one is missing.
    pub draws_without_uv: usize,
    /// Clutter instances placed, such as grass and litter.
    pub clutter_instances: usize,
    /// Entity models placed, such as doors and other props.
    pub entity_models: usize,
    /// Entities left out because their key values, or where they stand, cannot
    /// be read.
    pub unreadable_entities: usize,
    /// Entities that start out unseen: disabled, or drawn with no opacity.
    pub hidden_entities: usize,
    /// Entities that name a model but are of a class that is not drawn.
    pub undrawn_entity_classes: BTreeMap<String, usize>,
    /// Entity models whose skinned meshes their spawn animation moved.
    pub posed_entities: usize,
    /// Entity models whose spawn animation cannot be applied; their meshes
    /// keep the shape the model stores.
    pub unposed_entities: usize,
    /// Why the 3D skybox that the map refers to is not drawn.
    pub sky_fallback: Option<String>,
    /// Why the 2D sky that the map names is not drawn.
    pub backdrop_fallback: Option<String>,
    /// Vertex streams that world nodes bind to single draw calls of the scene
    /// objects placed here: used, painted for another vertex count, and bound
    /// to a draw call that is not read.
    pub applied_vertex_streams: usize,
    pub mismatched_vertex_streams: usize,
    pub unmatched_vertex_streams: usize,
    /// Triangles of blend materials whose draws bind no blend paint; only the
    /// first layer shows on them.
    pub unpainted_blend_triangles: u64,
    pub lighting: LightingReport,
    /// Scene objects, aggregates and clutter on layers that game logic toggles.
    pub hidden_layer_objects: usize,
    /// Aggregate fragments of coarser levels of detail.
    pub lod_fragments: usize,
    /// Placements whose transform collapses them to nothing.
    pub degenerate_placements: usize,
    pub skipped_materials: BTreeMap<String, SkippedMaterial>,
    pub skipped_models: BTreeMap<String, SkippedModel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedMaterial {
    pub reason: SkipReason,
    pub triangles: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelSkip {
    NotInstalled,
    /// An entity's model that cannot be read or decoded.
    Unreadable,
    /// Keeps its meshes in separate resources, which is not read.
    NoEmbeddedMeshes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedModel {
    pub reason: ModelSkip,
    /// Scene objects, aggregate fragments, clutter instances and entities
    /// that name the model.
    pub placements: u64,
}

type BatchKey = (i32, String, bool, bool, bool, Option<[u32; 5]>);

#[derive(Debug)]
pub(crate) struct DrawMembership {
    pub(crate) first_vertex: u32,
    pub(crate) end_vertex: u32,
    pub(crate) clusters: Vec<u16>,
}

#[derive(Debug)]
pub(crate) struct WorldVisibility {
    pub(crate) volume: visibility::Visibility,
    draws: BTreeMap<BatchKey, Vec<DrawMembership>>,
}

impl MapRenderBatch {
    fn key(&self) -> BatchKey {
        (
            self.overlay_order,
            self.material.clone(),
            self.overlay,
            matches!(self.light, BatchLight::Lightmap { .. }),
            !self.normals.is_empty(),
            self.distance_fade.map(|fade| fade.map(f32::to_bits)),
        )
    }
}

impl WorldVisibility {
    /// Texture gathering can omit a batch. Its stable material and render key
    /// associates each surviving stream with the original source draw ranges.
    pub(crate) fn take_draws(&mut self, batch: &MapRenderBatch) -> Vec<DrawMembership> {
        self.draws.remove(&batch.key()).unwrap_or_default()
    }
}

/// Assemble `map_name`, taking each resource from the first package that holds
/// it. Its skies are read from `sky_packages`: the 3D skybox's own package, if
/// there is one, then the map's. Nothing is written or cached.
pub(crate) fn assemble_packages(
    packages: &[&VpkArchive],
    sky_packages: &[&VpkArchive],
    map_name: &str,
) -> Result<MapRender> {
    let mut render = assemble(
        &mut Packages(packages),
        &mut Packages(sky_packages),
        map_name,
    )?;
    if let Some(sky) = &mut render.sky
        && let Some(name) = sky_map_name(packages, map_name)?
    {
        match sky::effects::extract(sky_packages, &name) {
            Ok(effects) => sky.effects = effects,
            Err(error) if error.is_package_fault() => return Err(error),
            Err(error) => sky.render.report.sky_fallback = Some(error.to_string()),
        }
    }
    Ok(render)
}

/// The name of the world that the map's 3D skybox is, if it refers to one.
pub(crate) fn sky_map_name(packages: &[&VpkArchive], map_name: &str) -> Result<Option<String>> {
    let mut source = Packages(packages);
    let entities = source
        .data(&format!("maps/{map_name}/world.vwrld"))
        .and_then(|world| match world {
            // What a lump or an entity lacks is reported when the scene is built.
            Some(world) => entities::read(&mut source, &world, &mut MapRenderReport::default()),
            None => Ok(Vec::new()),
        });
    match entities {
        Ok(entities) => Ok(sky::reference(&entities).and_then(|reference| reference.map_name)),
        Err(error) if error.is_package_fault() => Err(error),
        // Whatever else is wrong, building the scene says so.
        Err(_) => Ok(None),
    }
}
