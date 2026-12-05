//! A map's static render geometry, in Source coordinates (Z up, game units),
//! grouped by material, with its baked light and its skies.
//!
//! Placement follows `ValveResourceFormat` `GltfModelExporter.World.cs`,
//! `GltfModelExporter.Mesh.cs`, `WorldNode.cs` and `WorldNodeLoader.cs`,
//! revision de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Assembled are what the world nodes place ([`nodes`]: scene objects,
//! aggregate fragments and clutter, with the vertex paint the nodes bind to
//! single draw calls), the models of the entities shown at the start of a round
//! ([`props`]), the 3D skybox as a second world ([`sky`]), and the 2D sky
//! ([`backdrop`]). Not assembled, and not
//! counted in [`MapRenderReport`]: the projected decals of `m_infoOverlays`,
//! and the hanging wires of `path_particle_rope_clientside`, which name no model.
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

use crate::{
    Kv3Value, Resource, Result, SourceAssetError, VpkArchive, VtexBlocks, decode_kv3,
    map_scene::{
        ColorLut, GradientFog, Lighting, LightmapImage, Post, SceneBackdrop, SceneCube, SceneFog,
    },
    material::{ResolvedMaterial, decode_compiled_texture, read_compiled_resource},
    read_vtex_lightmap,
};

mod backdrop;
mod batch;
mod entities;
mod envmap;
mod fog;
mod lighting;
mod model;
mod nodes;
mod pose;
mod post;
mod probes;
mod props;
#[cfg(test)]
mod real_map;
mod report;
mod sky;
mod streams;
#[cfg(test)]
mod tests;
mod transform;
mod vbib;
mod water_depth;

pub(crate) use batch::{BatchLight, MapRenderBatch};
use entities::Entity;
pub use lighting::{LightingFallback, LightingReport};
use model::Model;
pub use report::{MapRenderReport, ModelSkip, SkippedMaterial, SkippedModel};
pub(crate) use sky::SkyRender;
use transform::Transform;

// Shipped maps differ widely: Mirage draws 1.2 million world triangles and
// Ancient 9.4 million.
const MAX_TRIANGLES: usize = 16_000_000;

#[derive(Debug, Default)]
pub(crate) struct MapRender {
    /// Sorted by `overlay_order`, then material path, then `overlay`, so that
    /// drawing in sequence layers decals the way the map orders them.
    pub(crate) batches: Vec<MapRenderBatch>,
    /// What lights the batches.
    pub(crate) lighting: Lighting<LightmapImage>,
    /// How the light is shown; the map's alone is drawn.
    pub(crate) post: Post<ColorLut>,
    /// The 3D skybox, a world of its own; it has no skies.
    pub(crate) sky: Option<Box<SkyRender>>,
    /// The 2D sky.
    pub(crate) backdrop: Option<SceneBackdrop>,
    /// The fog of the map's view.
    pub(crate) fog: SceneFog,
    /// The 3D skybox's own gradient fog, which its view takes over the map's.
    pub(crate) sky_gradient: Option<GradientFog>,
    /// The environment maps that the map's water reflects, which its
    /// captures index.
    pub(crate) captures: Vec<SceneCube>,
    pub(crate) report: MapRenderReport,
}

/// Assemble `map_name`, taking each resource from the first package that holds
/// it. Its skies are read from `sky_packages`: the 3D skybox's own package, if
/// there is one, then the map's. Nothing is written or cached.
pub(crate) fn assemble_packages(
    packages: &[&VpkArchive],
    sky_packages: &[&VpkArchive],
    map_name: &str,
) -> Result<MapRender> {
    assemble(
        &mut Packages(packages),
        &mut Packages(sky_packages),
        map_name,
    )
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
    /// The largest level of a lightmap within `max_edge`, read no further.
    fn lightmap(&mut self, name: &str, max_edge: u32) -> Result<Option<VtexBlocks>>;
}

struct Packages<'a>(&'a [&'a VpkArchive]);

impl AssetSource for Packages<'_> {
    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        match read_compiled_resource(self.0, name) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(SourceAssetError::EntryNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn lightmap(&mut self, name: &str, max_edge: u32) -> Result<Option<VtexBlocks>> {
        match decode_compiled_texture(self.0, name, |texture| {
            read_vtex_lightmap(texture, max_edge)
        }) {
            Ok(blocks) => Ok(Some(blocks)),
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
            .map(|bytes| Model::parse(&bytes).map_err(|error| invalid(format!("{name}: {error}"))))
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

fn compiled(source: &mut impl AssetSource, name: &str) -> Result<Vec<u8>> {
    source
        .compiled(name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
}

fn assemble(
    source: &mut impl AssetSource,
    sky_source: &mut impl AssetSource,
    map_name: &str,
) -> Result<MapRender> {
    let (mut render, entities) = world(source, map_name, WorldKind::Map)?;
    let sky_entities = sky::add_world(&mut render, sky_source, &entities)?;
    backdrop::add_backdrop(&mut render, sky_source, &sky_entities, &entities)?;
    fog::add_fog(&mut render, sky_source, &sky_entities, &entities)?;
    envmap::add_captures(&mut render, source, &entities)?;
    Ok(render)
}

/// Which world is assembled.
#[derive(Clone, Copy)]
enum WorldKind<'a> {
    Map,
    /// A 3D skybox, and the map's sun for it to borrow.
    Sky(Option<&'a lighting::Sun>),
}

/// One world, without its skies, and its entities.
fn world(
    source: &mut impl AssetSource,
    map_name: &str,
    kind: WorldKind<'_>,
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
    let donor = match kind {
        WorldKind::Map => None,
        WorldKind::Sky(donor) => donor,
    };
    let lit = matches!(kind, WorldKind::Map);
    let light = lighting::load(source, &world, &entities, donor, lit, &mut report.lighting)?;
    drop(world);
    let mut assembler = Assembler {
        source,
        models: HashMap::new(),
        materials: HashMap::new(),
        batches: BTreeMap::new(),
        triangles: 0,
        lightmapped: light.lighting.lightmap.is_some(),
        sky: matches!(kind, WorldKind::Sky(_)),
        report,
    };
    for node in &nodes {
        assembler.node(node)?;
    }
    drop(nodes);
    assembler.entities(&entities)?;
    // The models, materials and node trees are let go before the light is baked.
    let (mut batches, mut report) = assembler.finish();
    water_depth::measure(&mut batches);
    let uncovered = light
        .probes
        .bake(&mut batches, report.lighting.shadowed_lights > 0);
    let counts = &mut report.lighting;
    counts.uncovered_probe_vertices += uncovered;
    for batch in &batches {
        let vertices = batch.positions.len() as u64;
        match batch.light {
            BatchLight::None => counts.unlit_vertices += vertices,
            BatchLight::Lightmap { .. } => counts.lightmapped_vertices += vertices,
            BatchLight::Vertex(_) | BatchLight::Stream(_) => counts.probe_lit_vertices += vertices,
        }
    }
    let render = MapRender {
        batches,
        lighting: light.lighting,
        post: light.post,
        sky: None,
        backdrop: None,
        fog: SceneFog::default(),
        sky_gradient: None,
        captures: Vec::new(),
        report,
    };
    Ok((render, entities))
}

struct Placement<'a> {
    transform: Transform,
    tint: [f32; 4],
    material: &'a str,
    overlay: bool,
    overlay_order: i32,
}

struct Assembler<'s, S> {
    source: &'s mut S,
    models: HashMap<String, Option<Rc<Model>>>,
    materials: HashMap<String, Rc<ResolvedMaterial>>,
    batches: BTreeMap<batch::BatchKey, MapRenderBatch>,
    triangles: usize,
    /// The scene has a lightmap that lightmapped draws can use.
    lightmapped: bool,
    /// This world is a 3D skybox.
    sky: bool,
    report: MapRenderReport,
}

impl<S: AssetSource> Assembler<'_, S> {
    fn finish(self) -> (Vec<MapRenderBatch>, MapRenderReport) {
        (self.batches.into_values().collect(), self.report)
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
}
