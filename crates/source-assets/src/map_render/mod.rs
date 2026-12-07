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
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use rayon::prelude::*;

use crate::{
    Kv3Value, Resource, Result, SkipReason, SourceAssetError, VpkArchive, decode_kv3,
    map_scene::{
        Blend, Lighting, LightmapImage, MapMaterialResponse, SceneBackdrop, SurfaceLayer, bounds,
    },
    material::{
        self as base_material, ResolvedMaterial, SurfaceMaterial, decode_compiled_texture,
        read_compiled_resource,
    },
    vtex::{VtexBlocks, read_vtex_lightmap},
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

use entities::Entity;
use model::{Draw, Model, Skinning, in_lowest_level};
use probes::Blocks;
pub(crate) use probes::load_probe_volumes;
pub(crate) use sky::SkyRender;
use streams::{Override, Painted, Tally};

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
#[derive(Debug, Default, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
#[derive(Debug, Default, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedMaterial {
    pub reason: SkipReason,
    pub triangles: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSkip {
    NotInstalled,
    /// An entity's model that cannot be read or decoded.
    Unreadable,
    /// Keeps its meshes in separate resources, which is not read.
    NoEmbeddedMeshes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedModel {
    pub reason: ModelSkip,
    /// Scene objects, aggregate fragments, clutter instances and entities
    /// that name the model.
    pub placements: u64,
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

/// The installed resources assembly asks for, by source name.
trait AssetSource {
    /// The `DATA` tree of a compiled resource, `None` when not installed.
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>>;
    fn model(&mut self, name: &str) -> Result<Option<Model>>;
    /// A compiled resource as it is stored, such as a texture.
    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>>;
    /// The largest stored level of a lightmap whose edges are at most
    /// `max_edge`, `None` when not installed.
    fn lightmap(&mut self, name: &str, max_edge: u32) -> Result<Option<VtexBlocks>> {
        self.compiled(name)?
            .map(|bytes| read_vtex_lightmap(&bytes, max_edge))
            .transpose()
    }
}

struct Packages<'a>(&'a [&'a VpkArchive]);

impl AssetSource for Packages<'_> {
    // Shipped lightmaps declare a level larger than the one kept, which makes
    // up most of the file and is not read.
    fn lightmap(&mut self, name: &str, max_edge: u32) -> Result<Option<VtexBlocks>> {
        let level = decode_compiled_texture(self.0, name, |head, length, read| {
            crate::vtex::lightmap_level(head, length, read, max_edge)
        });
        match level {
            Ok(level) => Ok(Some(level)),
            Err(SourceAssetError::EntryNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        match read_compiled_resource(self.0, name) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(SourceAssetError::EntryNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        self.compiled(name)?
            .map(|bytes| {
                decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data)
                    .map_err(|error| invalid(format!("{name}: {error}")))
            })
            .transpose()
    }

    fn model(&mut self, name: &str) -> Result<Option<Model>> {
        self.compiled(name)?
            .map(|bytes| {
                Model::parse(&bytes, Skinning::Ignored)
                    .map_err(|error| invalid(format!("{name}: {error}")))
            })
            .transpose()
    }
}

fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: message.into(),
    }
}

fn too_many_triangles(actual: u64) -> SourceAssetError {
    SourceAssetError::LimitExceeded {
        kind: "map render triangle count",
        actual,
        limit: MAX_TRIANGLES as u64,
    }
}

/// An array member, empty when the member is absent.
fn items<'a>(value: &'a Kv3Value, name: &str) -> Result<&'a [Kv3Value]> {
    value.get(name).map_or(Ok(&[]), Kv3Value::array)
}

/// A string member, empty when the member is absent.
fn text<'a>(value: &'a Kv3Value, name: &str) -> Result<&'a str> {
    value.get(name).map_or(Ok(""), Kv3Value::string)
}

fn assemble(
    source: &mut impl AssetSource,
    sky_source: &mut impl AssetSource,
    map_name: &str,
) -> Result<MapRender> {
    let (mut render, entities) = world(source, map_name, false)?;
    let sky_entities = sky::add_world(&mut render, sky_source, &entities)?;
    sky::add_backdrop(&mut render, sky_source, &sky_entities, &entities)?;
    Ok(render)
}

/// One world, without its skies, and its entities. `sky` says that it is a 3D
/// skybox.
fn world(
    source: &mut impl AssetSource,
    map_name: &str,
    sky: bool,
) -> Result<(MapRender, Vec<Entity>)> {
    let mut required = |name: String| {
        source
            .data(&name)?
            .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
    };
    let world = required(format!("maps/{map_name}/world.vwrld"))?;
    let nodes = world
        .field("m_worldNodes")?
        .array()?
        .iter()
        .map(|node| {
            let prefix = node.field("m_worldNodePrefix")?.string()?;
            required(format!("{}.vwnod", prefix.replace('\\', "/")))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut report = MapRenderReport {
        world_nodes: nodes.len(),
        ..MapRenderReport::default()
    };
    let entities = entities::read(source, &world, &mut report)?;
    let light = lighting::load(source, &world, &entities, &mut report.lighting)?;
    let mut visibility = if sky {
        None
    } else {
        source
            .compiled(&format!("maps/{map_name}/world_visibility.vvis"))?
            .as_deref()
            .map(visibility::Visibility::decode)
            .transpose()?
            .flatten()
            .map(|volume| WorldVisibility {
                volume,
                draws: BTreeMap::new(),
            })
    };
    let mut assembler = Assembler {
        source,
        models: HashMap::new(),
        materials: HashMap::new(),
        batches: BTreeMap::new(),
        triangles: 0,
        lightmapped: light.lighting.lightmap.is_some(),
        sky,
        report,
    };
    for node in &nodes {
        assembler.node_with_visibility(node, visibility.as_mut())?;
    }
    assembler.entities(&entities)?;
    let mut batches = std::mem::take(&mut assembler.batches);
    assembler.project_overlays(&nodes, &mut batches)?;
    let mut report = assembler.report;
    let mut batches = batches.into_values().collect::<Vec<_>>();
    water_depth::measure(&mut batches);
    // Rayon makes caches for every piece it splits the batches into: a few
    // pieces a thread are enough to share the work.
    let piece = batches
        .len()
        .div_ceil(4 * rayon::current_num_threads())
        .max(1);
    let outside = batches
        .par_iter_mut()
        .with_min_len(piece)
        .map_init(Blocks::new, |blocks, batch| {
            light.probes.bake(blocks, batch)
        })
        .collect::<Vec<_>>();
    for (batch, outside) in batches.iter().zip(outside) {
        let vertices = batch.positions.len() as u64;
        let counts = &mut report.lighting;
        counts.outside_probe_vertices += outside;
        match batch.light {
            BatchLight::None => counts.unlit_vertices += vertices,
            BatchLight::Lightmap { .. } => counts.lightmapped_vertices += vertices,
            BatchLight::Vertex(_) => counts.probe_lit_vertices += vertices,
        }
    }
    let actor_lighting = if sky {
        None
    } else {
        light.probes.actor_lighting(&batches)
    };
    let has_light_probes = !sky && light.probes.available();
    let probe_volumes = if has_light_probes {
        match light.probes.extract_volumes() {
            Ok(volumes) => volumes,
            Err(error) => {
                report
                    .lighting
                    .fallbacks
                    .insert(LightingFallback::Probes, error.to_string());
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    let render = MapRender {
        batches,
        visibility,
        lighting: light.lighting,
        actor_lighting,
        probe_volumes,
        has_light_probes,
        baked_local_lights: light.baked_local_lights,
        ambient: ambient::read_entities(source, &entities)?,
        sky: None,
        backdrop: None,
        fog_backdrop: None,
        report,
    };
    Ok((render, entities))
}

/// A row-major 3x4 placement applied to column vectors: `p' = R p + t`, with
/// the translation in the last element of each row.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Transform([[f32; 4]; 3]);

impl Transform {
    const IDENTITY: Self = Self([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// Scene objects store three rows, aggregate fragments twelve flat numbers.
    fn read(value: &Kv3Value) -> Result<Self> {
        let parts = value.array()?;
        let mut rows = [[0.0; 4]; 3];
        if parts.len() == 3 {
            for (row, part) in rows.iter_mut().zip(parts) {
                *row = part.vector::<4>()?;
            }
        } else {
            let flat = value.vector::<12>()?;
            rows.as_flattened_mut().copy_from_slice(&flat);
        }
        Self(rows).finite()
    }

    /// A clutter instance: uniform scale, then rotation, then position. The
    /// rotation is a quaternion packed into 32 bits, `x` in bits 0-10, `y` in
    /// 11-20, `z` in 21-30, each mapped from `0..=1` to `-1..=1`; `w` follows
    /// from unit length and is negative when bit 31 is set.
    #[allow(clippy::many_single_char_names, reason = "quaternion and matrix terms")]
    fn instance(position: [f32; 3], packed: u32, scale: f32) -> Result<Self> {
        let part = |shift: u32, most: u16| {
            #[allow(clippy::cast_possible_truncation, reason = "masked to eleven bits")]
            let bits = ((packed >> shift) & u32::from(most)) as u16;
            f32::from(bits) * (2.0 / f32::from(most)) - 1.0
        };
        let (x, y, z) = (part(0, 0x7ff), part(11, 0x3ff), part(21, 0x3ff));
        let length = (x * x + y * y + z * z).min(0.999_999);
        let sign = if packed >> 31 == 0 { 1.0 } else { -1.0 };
        let w = sign * (1.0 - length).sqrt();
        let rotation = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - z * w),
                2.0 * (x * z + y * w),
            ],
            [
                2.0 * (x * y + z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - x * w),
            ],
            [
                2.0 * (x * z - y * w),
                2.0 * (y * z + x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ];
        Self(std::array::from_fn(|row| {
            let [a, b, c] = rotation[row].map(|value| value * scale);
            [a, b, c, position[row]]
        }))
        .finite()
    }

    fn finite(self) -> Result<Self> {
        if self.0.iter().flatten().any(|element| !element.is_finite()) {
            return Err(invalid("non-finite placement transform"));
        }
        Ok(self)
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        self.0
            .map(|row| row[0] * point[0] + row[1] * point[1] + row[2] * point[2] + row[3])
    }

    /// Inverse transpose up to a positive scale, including mirrored placements.
    fn normal_transform(&self, mirrored: bool) -> [[f32; 3]; 3] {
        let [a, b, c] = self.0;
        let cofactor = |x: [f32; 4], y: [f32; 4]| {
            [
                x[1] * y[2] - x[2] * y[1],
                x[2] * y[0] - x[0] * y[2],
                x[0] * y[1] - x[1] * y[0],
            ]
            .map(|value| if mirrored { -value } else { value })
        };
        [cofactor(b, c), cofactor(c, a), cofactor(a, b)]
    }

    /// `inner` first, then `self`.
    fn after(&self, inner: &Self) -> Self {
        Self(std::array::from_fn(|row| {
            let own = self.0[row];
            std::array::from_fn(|column| {
                let turned = (0..3)
                    .map(|axis| own[axis] * inner.0[axis][column])
                    .sum::<f32>();
                if column == 3 { turned + own[3] } else { turned }
            })
        }))
    }

    /// Of the linear part: negative mirrors the model, zero collapses it.
    fn determinant(&self) -> f32 {
        let [a, b, c] = self.0;
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0])
    }
}

/// Object flags are a bit set, or the enum name when only one bit is set.
fn is_overlay(flags: Option<&Kv3Value>) -> Result<bool> {
    Ok(match flags {
        None => false,
        Some(Kv3Value::String(names)) => names.split('|').any(|name| name.trim() == OVERLAY_NAME),
        Some(bits) => bits.unsigned()? & OVERLAY_FLAG != 0,
    })
}

/// The 32 bits of a word that is stored as a signed number when its top bit is
/// set, and as an unsigned one in other files.
fn word(value: i64) -> Result<u32> {
    u32::try_from(value)
        .or_else(|_| i32::try_from(value).map(i32::cast_unsigned))
        .map_err(|_| invalid("value outside 32 bits"))
}

/// A tint stored as bytes. Some maps store a fourth one, which the reference
/// ignores.
fn byte_tint(color: &Kv3Value) -> Result<[f32; 4]> {
    let channels = color.array()?;
    if channels.len() < 3 {
        return Err(invalid("placement tint with under three channels"));
    }
    let mut tint = [1.0; 4];
    for (slot, channel) in tint[..3].iter_mut().zip(channels) {
        #[allow(clippy::cast_possible_truncation, reason = "a byte value")]
        let channel = channel.float()? as f32;
        *slot = channel / 255.0;
    }
    Ok(tint)
}

struct Placement<'a> {
    distance_fade: Option<[f32; 5]>,
    transform: Transform,
    tint: [f32; 4],
    material: &'a str,
    overlay: bool,
    overlay_order: i32,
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

struct Assembler<'s, S> {
    source: &'s mut S,
    models: HashMap<String, Option<Rc<Model>>>,
    materials: HashMap<String, Rc<(ResolvedMaterial, MapMaterialResponse<String>)>>,
    /// Batches separate overlay state, lightmap use and authored normals.
    batches: BTreeMap<BatchKey, MapRenderBatch>,
    triangles: usize,
    /// The scene has a lightmap that lightmapped draws can use.
    lightmapped: bool,
    /// This world is a 3D skybox.
    sky: bool,
    report: MapRenderReport,
}

impl<S: AssetSource> Assembler<'_, S> {
    fn node(&mut self, node: &Kv3Value) -> Result<()> {
        self.node_with_visibility(node, None)
    }

    fn node_with_visibility(
        &mut self,
        node: &Kv3Value,
        mut visibility: Option<&mut WorldVisibility>,
    ) -> Result<()> {
        let layers = items(node, "m_layerNames")?
            .iter()
            .map(Kv3Value::string)
            .collect::<Result<Vec<_>>>()?;
        let hidden = |layer: Option<&Kv3Value>| -> Result<bool> {
            let Some(layer) = layer else {
                return Ok(false);
            };
            let name = layers
                .get(layer.index()?)
                .ok_or_else(|| invalid("layer index outside the layer names"))?;
            Ok(*name != BASE_LAYER)
        };

        let object_layers = items(node, "m_sceneObjectLayerIndices")?;
        let membership = if visibility.is_some() {
            items(node, "m_visClusterMembership")?
        } else {
            &[]
        };
        let streams = streams::overrides(node)?;
        let mut overrides = HashMap::<u64, Vec<&Kv3Value>>::new();
        for replacement in items(node, "m_materialOverrides")? {
            overrides
                .entry(replacement.field("m_nSceneObjectIndex")?.unsigned()?)
                .or_default()
                .push(replacement);
        }
        for (ordinal, object) in items(node, "m_sceneObjects")?.iter().enumerate() {
            if hidden(object_layers.get(ordinal))? {
                self.report.hidden_layer_objects += 1;
                continue;
            }
            let replacements = overrides
                .get(&(ordinal as u64))
                .map_or(&[][..], Vec::as_slice);
            let painted = streams
                .get(&(ordinal as u64))
                .map_or(&[][..], Vec::as_slice);
            self.scene_object(
                object,
                replacements,
                painted,
                visibility.as_deref_mut(),
                membership,
            )?;
        }
        for aggregate in items(node, "m_aggregateSceneObjects")? {
            if hidden(aggregate.get("m_nLayer"))? {
                self.report.hidden_layer_objects += 1;
                continue;
            }
            self.aggregate(aggregate, visibility.as_deref_mut(), membership)?;
        }
        for clutter in items(node, "m_clutterSceneObjects")? {
            if hidden(clutter.get("m_nLayer"))? {
                self.report.hidden_layer_objects += 1;
                continue;
            }
            self.clutter(clutter)?;
        }
        Ok(())
    }

    fn model(&mut self, name: &str) -> Result<Option<Rc<Model>>> {
        if !self.models.contains_key(name) {
            let model = self.source.model(name)?.map(Rc::new);
            self.models.insert(name.to_owned(), model);
        }
        Ok(self.models[name].clone())
    }

    fn skip_model(&mut self, name: &str, reason: ModelSkip, placements: u64) {
        let skipped = self
            .report
            .skipped_models
            .entry(name.to_owned())
            .or_insert(SkippedModel {
                reason,
                placements: 0,
            });
        skipped.placements = skipped.placements.saturating_add(placements);
    }

    /// The model of a scene object or of clutter, `None` when it is not
    /// installed. Whatever of it cannot be drawn is counted for `placements`.
    fn placed_model(&mut self, name: &str, placements: u64) -> Result<Option<Rc<Model>>> {
        let Some(model) = self.model(name)? else {
            self.skip_model(name, ModelSkip::NotInstalled, placements);
            return Ok(None);
        };
        if model.meshes.is_empty() {
            self.skip_model(name, ModelSkip::NoEmbeddedMeshes, placements);
        }
        Ok(Some(model))
    }

    fn scene_object(
        &mut self,
        object: &Kv3Value,
        replacements: &[&Kv3Value],
        streams: &[Override],
        visibility: Option<&mut WorldVisibility>,
        membership: &[Kv3Value],
    ) -> Result<()> {
        let name = text(object, "m_renderableModel")?;
        if name.is_empty() {
            return Ok(());
        }
        let model = self.placed_model(name, 1)?;
        let mut tally = Tally::default();
        streams::tally(streams, model.as_deref(), &mut tally);
        self.report.applied_vertex_streams += tally.applied;
        self.report.mismatched_vertex_streams += tally.mismatched;
        self.report.unmatched_vertex_streams += tally.unmatched;
        let Some(model) = model else {
            return Ok(());
        };
        let transform = Transform::read(object.field("m_vTransform")?)?;
        if transform.determinant() == 0.0 {
            self.report.degenerate_placements += 1;
            return Ok(());
        }
        let mut tint = object
            .get("m_vTintColor")
            .map_or(Ok([1.0; 4]), Kv3Value::vector::<4>)?;
        // Zero alpha marks a tint that was never set.
        if tint[3] == 0.0 {
            tint = [1.0; 4];
        }
        let overlay_order = object
            .get("m_nOverlayRenderOrder")
            .map_or(Ok(0), Kv3Value::integer)?;
        let placement = Placement {
            transform,
            distance_fade: {
                let end = object
                    .get("m_flFadeEndDistance")
                    .map_or(Ok(-1.0), Kv3Value::float)?;
                let start = object
                    .get("m_flFadeStartDistance")
                    .map_or(Ok(-1.0), Kv3Value::float)?;
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "authored single-precision distances"
                )]
                (end > 0.0 && end <= f64::from(f32::MAX)).then(|| {
                    // Baked placements can hold world-space vertices with an
                    // identity transform. Use their own bounds before batching.
                    let mut low = [f32::INFINITY; 3];
                    let mut high = [f32::NEG_INFINITY; 3];
                    for position in model
                        .meshes
                        .iter()
                        .filter(|mesh| mesh.shown)
                        .flat_map(|mesh| &mesh.draws)
                        .flat_map(|draw| &draw.positions)
                    {
                        let placed = transform.apply(*position);
                        for axis in 0..3 {
                            low[axis] = low[axis].min(placed[axis]);
                            high[axis] = high[axis].max(placed[axis]);
                        }
                    }
                    let [x, y, z] = if low[0].is_finite() {
                        std::array::from_fn(|axis| low[axis].midpoint(high[axis]))
                    } else {
                        transform.apply([0.0; 3])
                    };
                    let start = if start < 0.0 { end } else { start.min(end) };
                    [x, y, z, start as f32, end as f32]
                })
            },
            tint,
            material: "",
            overlay: is_overlay(object.get("m_nObjectTypeFlags"))?,
            overlay_order: i32::try_from(overlay_order)
                .map_err(|_| invalid("overlay render order"))?,
        };
        let skin = skin(&model, text(object, "m_skin")?);
        let clusters = if let Some(pvs) = visibility.as_deref() {
            if let Some(clusters) = pvs.volume.members(object, membership, false)? {
                clusters
            } else {
                let positions = model
                    .meshes
                    .iter()
                    .filter(|mesh| mesh.shown)
                    .flat_map(|mesh| &mesh.draws)
                    .flat_map(|draw| &draw.positions);
                transform_clusters(&pvs.volume, transform, positions)
            }
        } else {
            Vec::new()
        };
        let tracked = visibility.map(|volume| (volume, clusters.as_slice()));
        self.place_meshes(&model, &placement, &skin, replacements, streams, tracked)
    }

    /// Every draw call of a model at one placement. Each takes its material from
    /// the world node's replacements, else the skin, else itself.
    fn place_meshes(
        &mut self,
        model: &Model,
        placement: &Placement<'_>,
        skin: &HashMap<&str, &str>,
        replacements: &[&Kv3Value],
        streams: &[Override],
        mut visibility: Option<(&mut WorldVisibility, &[u16])>,
    ) -> Result<()> {
        for mesh in model.meshes.iter().filter(|mesh| mesh.shown) {
            for (ordinal, draw) in mesh.draws.iter().enumerate() {
                let material = match replacement(replacements, mesh.index, ordinal)? {
                    Some(material) => material,
                    None => skin
                        .get(draw.material.as_str())
                        .copied()
                        .unwrap_or(&draw.material),
                };
                self.place_with_visibility(
                    draw,
                    &Placement {
                        material,
                        ..*placement
                    },
                    &Painted::replaced(draw, streams, mesh.index, ordinal),
                    visibility
                        .as_mut()
                        .map(|(world, clusters)| (&mut **world, *clusters)),
                )?;
            }
        }
        Ok(())
    }

    fn clutter(&mut self, clutter: &Kv3Value) -> Result<()> {
        let name = text(clutter, "m_renderableModel")?;
        if name.is_empty() {
            return Ok(());
        }
        let positions = clutter.field("m_instancePositions")?.array()?;
        let scales = clutter.field("m_instanceScales")?.array()?;
        let rotations = clutter.field("m_InstanceOrientations32")?.array()?;
        let tints = clutter.field("m_instanceTintSrgb")?.array()?;
        // Only instances that a tile covers are drawn. The last index of a tile
        // is one past its last instance.
        let mut tiles = Vec::new();
        let mut placements = 0_u64;
        for tile in items(clutter, "m_tiles")? {
            let first = tile.field("m_nFirstInstance")?.index()?;
            let end = tile.field("m_nLastInstance")?.index()?;
            if first > end || end > positions.len() {
                return Err(invalid(format!("{name}: clutter tile range")));
            }
            placements = placements.saturating_add((end - first) as u64);
            tiles.push(first..end);
        }
        // Tiles partition the instances, so together they cannot hold more.
        if placements > positions.len() as u64 {
            return Err(invalid(format!("{name}: clutter tiles overlap")));
        }
        let Some(model) = self.placed_model(name, placements)? else {
            return Ok(());
        };
        let skin = skin(&model, text(clutter, "m_materialGroup")?);
        let overlay = is_overlay(clutter.get("m_flags"))?;
        let instance = |values: &'_ [Kv3Value], index: usize| {
            values
                .get(index)
                .cloned()
                .ok_or_else(|| invalid(format!("{name}: missing clutter instance value")))
        };
        for index in tiles.into_iter().flatten() {
            #[allow(clippy::cast_possible_truncation, reason = "a model scale")]
            let scale = instance(scales, index)?.float()? as f32;
            let transform = Transform::instance(
                instance(positions, index)?.vector::<3>()?,
                word(instance(rotations, index)?.integer()?)?,
                scale,
            )?;
            if transform.determinant() == 0.0 {
                self.report.degenerate_placements += 1;
                continue;
            }
            let placement = Placement {
                transform,
                distance_fade: None,
                tint: byte_tint(&instance(tints, index)?)?,
                material: "",
                overlay,
                overlay_order: 0,
            };
            self.place_meshes(&model, &placement, &skin, &[], &[], None)?;
            self.report.clutter_instances += 1;
        }
        Ok(())
    }

    fn aggregate(
        &mut self,
        aggregate: &Kv3Value,
        mut visibility: Option<&mut WorldVisibility>,
        membership: &[Kv3Value],
    ) -> Result<()> {
        let name = text(aggregate, "m_renderableModel")?;
        if name.is_empty() {
            return Ok(());
        }
        let fragments = aggregate.field("m_aggregateMeshes")?.array()?;
        let placements = fragments.len() as u64;
        let Some(model) = self.model(name)? else {
            self.skip_model(name, ModelSkip::NotInstalled, placements);
            return Ok(());
        };
        // An aggregate's model is merged for it alone and by far the largest
        // kind, so it is not kept for later placements.
        self.models.remove(name);
        if model.meshes.is_empty() {
            self.skip_model(name, ModelSkip::NoEmbeddedMeshes, placements);
            return Ok(());
        }
        let mut selected = model.meshes.iter().filter(|mesh| mesh.shown);
        let Some(mesh) = selected.next() else {
            return Ok(());
        };
        if selected.next().is_some() {
            return Err(invalid(format!(
                "{name}: aggregate model has multiple selected meshes"
            )));
        }

        // Levels are numbered within each LOD setup, so the most detailed one
        // has to be found per setup.
        let setup = |fragment: &Kv3Value| {
            fragment
                .get("m_nLODSetupIndex")
                .map_or(Ok(-1), Kv3Value::integer)
        };
        let mask = |fragment: &Kv3Value| {
            fragment
                .get("m_nLODGroupMask")
                .map_or(Ok(0), Kv3Value::unsigned)
        };
        let mut combined = HashMap::<i64, u64>::new();
        for fragment in fragments {
            *combined.entry(setup(fragment)?).or_default() |= mask(fragment)?;
        }

        let mut transforms = items(aggregate, "m_fragmentTransforms")?.iter();
        for fragment in fragments {
            // Transforms are consumed in order, including by fragments that are
            // then not drawn.
            let transform = if fragment.field("m_bHasTransform")?.boolean()? {
                Transform::read(
                    transforms
                        .next()
                        .ok_or_else(|| invalid(format!("{name}: missing fragment transform")))?,
                )?
            } else {
                Transform::IDENTITY
            };
            if transform.determinant() == 0.0 {
                self.report.degenerate_placements += 1;
                continue;
            }
            let levels = mask(fragment)?;
            if levels != 0 && !in_lowest_level(levels, combined[&setup(fragment)?]) {
                self.report.lod_fragments += 1;
                continue;
            }
            let draw = mesh
                .draws
                .get(fragment.field("m_nDrawCallIndex")?.index()?)
                .ok_or_else(|| invalid(format!("{name}: fragment draw call index")))?;
            let clusters = if let Some(pvs) = visibility.as_deref() {
                pvs.volume
                    .members(fragment, membership, true)?
                    .unwrap_or_else(|| {
                        transform_clusters(&pvs.volume, transform, draw.positions.iter())
                    })
            } else {
                Vec::new()
            };
            self.place_with_visibility(
                draw,
                &Placement {
                    transform,
                    distance_fade: None,
                    tint: fragment
                        .get("m_vTintColor")
                        .map_or(Ok([1.0; 4]), byte_tint)?,
                    material: &draw.material,
                    overlay: is_overlay(fragment.get("m_objectFlags"))?,
                    overlay_order: 0,
                },
                &Painted::of(draw),
                visibility
                    .as_deref_mut()
                    .map(|world| (world, clusters.as_slice())),
            )?;
        }
        Ok(())
    }

    fn material(
        &mut self,
        name: &str,
    ) -> Result<Rc<(ResolvedMaterial, MapMaterialResponse<String>)>> {
        if let Some(material) = self.materials.get(name) {
            return Ok(Rc::clone(material));
        }
        let mut response = MapMaterialResponse::default();
        let resolved = match self.source.data(name) {
            Ok(data) => {
                let resolved = base_material::resolve(name, data.as_ref())
                    .unwrap_or(ResolvedMaterial::Skip(SkipReason::Unsupported));
                if let (Some(data), ResolvedMaterial::Surface(surface)) = (&data, &resolved) {
                    response = material::response(data, surface);
                }
                resolved
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => ResolvedMaterial::Skip(SkipReason::Unreadable),
        };
        let resolved = Rc::new((resolved, response));
        self.materials.insert(name.to_owned(), Rc::clone(&resolved));
        Ok(resolved)
    }

    fn place(
        &mut self,
        draw: &Draw,
        placement: &Placement<'_>,
        painted: &Painted<'_>,
    ) -> Result<()> {
        self.place_with_visibility(draw, placement, painted, None)
    }

    fn place_with_visibility(
        &mut self,
        draw: &Draw,
        placement: &Placement<'_>,
        painted: &Painted<'_>,
        visibility: Option<(&mut WorldVisibility, &[u16])>,
    ) -> Result<()> {
        let name = placement.material;
        if name.is_empty() || draw.triangles.is_empty() {
            return Ok(());
        }
        let resolved = self.material(name)?;
        let surface = match &resolved.0 {
            ResolvedMaterial::Surface(surface)
                if !(self.sky && surface.shader == "csgo_effects") =>
            {
                Ok(surface.as_ref())
            }
            // The sky's effect sheets are haze and glow cards: drawn without
            // their masks and fades they turn the upper sky grey.
            ResolvedMaterial::Surface(_) => Err(SkipReason::SkyHaze),
            &ResolvedMaterial::Skip(reason) => Err(reason),
        };
        let surface = match surface {
            Ok(surface) => surface,
            Err(reason) => {
                let skipped = self
                    .report
                    .skipped_materials
                    .entry(name.to_owned())
                    .or_insert(SkippedMaterial {
                        reason,
                        triangles: 0,
                    });
                skipped.triangles = skipped
                    .triangles
                    .saturating_add(draw.triangles.len() as u64);
                return Ok(());
            }
        };

        self.triangles += draw.triangles.len();
        if self.triangles > MAX_TRIANGLES {
            return Err(too_many_triangles(self.triangles as u64));
        }
        let lightmapped = !surface.unlit && self.lightmapped && !draw.lightmap_uvs.is_empty();
        let unlit = surface.unlit;
        let authored_normals = !draw.normals.is_empty()
            && (resolved.1.effects.foliage.is_some() || draw.has_smooth_normals());
        let batch = self
            .batches
            .entry((
                placement.overlay_order,
                name.to_owned(),
                placement.overlay,
                lightmapped,
                authored_normals,
                placement.distance_fade.map(|fade| fade.map(f32::to_bits)),
            ))
            .or_insert_with(|| MapRenderBatch {
                distance_fade: placement.distance_fade,
                material: name.to_owned(),
                surface: surface.clone(),
                response: resolved.1.clone(),
                overlay: placement.overlay,
                overlay_order: placement.overlay_order,
                positions: Vec::new(),
                normals: Vec::new(),
                uvs: Vec::new(),
                tints: Vec::new(),
                uvs2: Vec::new(),
                paint: Vec::new(),
                colors: Vec::new(),
                light: if unlit {
                    BatchLight::None
                } else if lightmapped {
                    // Its light is baked like the vertex light below.
                    BatchLight::Lightmap {
                        coordinates: Vec::new(),
                        light: Vec::new(),
                    }
                } else {
                    // Baked once everything is placed.
                    BatchLight::Vertex(Vec::new())
                },
                triangles: Vec::new(),
            });
        if let BatchLight::Lightmap { coordinates, .. } = &mut batch.light {
            coordinates.extend_from_slice(&draw.lightmap_uvs);
        }
        self.report.lighting.draws_without_lightmap_uv +=
            usize::from(!unlit && draw.unread_lightmap_uvs);
        let first = u32::try_from(batch.positions.len())
            .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
        let transform = placement.transform;
        let mirrored = transform.determinant() < 0.0;
        if authored_normals {
            let matrix = transform.normal_transform(mirrored);
            batch.normals.extend(
                draw.normals.iter().map(|normal| {
                    matrix.map(|row| row.iter().zip(normal).map(|(a, b)| a * b).sum())
                }),
            );
        }
        for &position in &draw.positions {
            let mut placed = transform.apply(position);
            placed[2] += surface.lift;
            if placed.iter().any(|value| !value.is_finite()) {
                return Err(invalid("placed vertex is not finite"));
            }
            batch.positions.push(placed);
        }
        let second = surface.second_uv_set && !draw.second_uvs.is_empty();
        let uv_factor = surface.uv_model_scale_axes.map(|axis| {
            axis.map_or(1.0, |axis| {
                transform
                    .0
                    .map(|row| row[axis])
                    .iter()
                    .map(|v| v * v)
                    .sum::<f32>()
                    .sqrt()
            })
        });
        let scale_uv = |uv: [f32; 2]| [uv[0] * uv_factor[0], uv[1] * uv_factor[1]];
        let primary = if second { &draw.second_uvs } else { &draw.uvs };
        batch.uvs.extend(primary.iter().copied().map(scale_uv));
        let mut has_uv = if surface.water.is_some() {
            true
        } else if surface.second_uv_set {
            second
        } else {
            draw.has_uv
        };
        // Streams are only kept for the materials that sample them, and every
        // draw of such a batch fills them.
        let vertices = draw.positions.len();
        let blend = surface.blend.as_deref();
        let blend_uv2 = blend.is_some_and(samples_second_set);
        if blend_uv2
            || batch
                .response
                .effects
                .self_illum
                .as_ref()
                .is_some_and(|effect| effect.use_secondary_uv)
            || batch
                .response
                .detail
                .iter()
                .any(|detail| detail.uv_set == 2 || detail.mask_uv_set == 2)
            || surface
                .surface_layers
                .iter()
                .flat_map(SurfaceLayer::coordinates)
                .any(|(set, _)| set == 2)
        {
            has_uv &= !blend_uv2 || !draw.second_uvs.is_empty();
            let alternate = if second { &draw.uvs } else { &draw.second_uvs };
            if blend_uv2
                && surface.uv_model_scale_axes.iter().any(Option::is_some)
                && !alternate.is_empty()
            {
                batch.uvs2.extend(alternate.iter().copied().map(scale_uv));
            } else {
                extend(&mut batch.uvs2, alternate, [0.0; 2], vertices);
            }
        }
        let layered = matches!(blend, Some(Blend::Height { .. } | Blend::Mask { .. }));
        if layered || surface.water.is_some() || surface.wetness.is_some() {
            extend(&mut batch.paint, &painted.paint, UNPAINTED, vertices);
        }
        if matches!(blend, Some(Blend::Height { .. })) {
            extend(&mut batch.colors, &painted.colors, [255; 4], vertices);
        } else if batch
            .response
            .effects
            .foliage
            .as_ref()
            .is_some_and(|effect| effect.wind.is_some())
        {
            extend(&mut batch.colors, &painted.colors, [0; 4], vertices);
        }
        if layered && painted.paint.is_empty() {
            self.report.unpainted_blend_triangles += draw.triangles.len() as u64;
        }
        let tint = std::array::from_fn(|channel| {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the byte range first"
            )]
            let byte = (placement.tint[channel] * draw.tint[channel] * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            byte
        });
        batch
            .tints
            .extend(std::iter::repeat_n(tint, draw.positions.len()));
        // A mirrored placement turns the faces inside out unless the winding is
        // reversed with it.
        batch
            .triangles
            .extend(draw.triangles.iter().map(|&[a, b, c]| {
                let [b, c] = if mirrored { [c, b] } else { [b, c] };
                [first + a, first + b, first + c]
            }));
        if let Some((world, clusters)) =
            visibility.filter(|(_, clusters)| !clusters.is_empty() && !clusters.contains(&0))
        {
            let end_vertex = u32::try_from(batch.positions.len())
                .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
            world
                .draws
                .entry(batch.key())
                .or_default()
                .push(DrawMembership {
                    first_vertex: first,
                    end_vertex,
                    clusters: clusters.to_vec(),
                });
        }

        self.report.placed_draws += 1;
        self.report.transformed_draws += usize::from(transform != Transform::IDENTITY);
        self.report.mirrored_draws += usize::from(mirrored);
        self.report.draws_without_uv += usize::from(!has_uv);
        Ok(())
    }
}

fn transform_clusters<'a>(
    visibility: &visibility::Visibility,
    transform: Transform,
    positions: impl Iterator<Item = &'a [f32; 3]>,
) -> Vec<u16> {
    let (low, high) = bounds(positions.copied());
    if (0..3).any(|i| low[i] > high[i]) {
        return Vec::new();
    }
    let (min, max) = bounds((0..8).map(|corner| {
        transform.apply(std::array::from_fn(|axis| {
            if corner & (1 << axis) == 0 {
                low[axis]
            } else {
                high[axis]
            }
        }))
    }));
    visibility.clusters(min, max)
}

/// Whether a blend reads the second coordinate set besides the first.
fn samples_second_set(blend: &Blend<String>) -> bool {
    match blend {
        Blend::Mask { .. } => false,
        Blend::Decal { .. } => true,
        Blend::Height {
            layers, overlay, ..
        } => {
            layers.iter().any(|layer| layer.params.uv_set == 2)
                || overlay.as_ref().is_some_and(|o| o.params.uv_set == 2)
        }
    }
}

/// Append a draw's values of a stream, or what an absent stream reads as.
fn extend<T: Copy>(stream: &mut Vec<T>, values: &[T], absent: T, vertices: usize) {
    if values.is_empty() {
        stream.extend(std::iter::repeat_n(absent, vertices));
    } else {
        stream.extend_from_slice(values);
    }
}

/// The material replacements a named skin makes. Unknown names, like the
/// default ones, keep the model's own materials.
fn skin<'a>(model: &'a Model, name: &str) -> HashMap<&'a str, &'a str> {
    if matches!(name, "" | "0" | "default") {
        return HashMap::new();
    }
    let Some((default, others)) = model.material_groups.split_first() else {
        return HashMap::new();
    };
    others
        .iter()
        .find(|(group, _)| group == name)
        .map(|(_, materials)| {
            default
                .1
                .iter()
                .map(String::as_str)
                .zip(materials.iter().map(String::as_str))
                .collect()
        })
        .unwrap_or_default()
}

/// The world node's replacement material for one draw call of a scene object. A
/// replacement for every draw call wins over single ones.
fn replacement<'a>(
    replacements: &[&'a Kv3Value],
    mesh: usize,
    draw: usize,
) -> Result<Option<&'a str>> {
    let mut single = None;
    for &replacement in replacements {
        let material = text(replacement, "m_pMaterial")?;
        if material.is_empty() {
            continue;
        }
        let target = replacement.field("m_nDrawCallIndex")?.unsigned()?;
        if target == u64::from(u32::MAX) {
            return Ok(Some(material));
        }
        if target == draw as u64
            && replacement.field("m_nSubSceneObject")?.unsigned()? == mesh as u64
        {
            single = Some(material);
        }
    }
    Ok(single)
}
