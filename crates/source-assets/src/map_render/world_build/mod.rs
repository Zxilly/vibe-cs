//! World resource loading, assembly orchestration, and asset source trait.
use std::collections::{BTreeMap, HashMap};

use rayon::prelude::*;

use crate::{
    Kv3Value, Resource, Result, SourceAssetError, VpkArchive, decode_kv3,
    material::{decode_compiled_texture, read_compiled_resource},
    vtex::{VtexBlocks, read_vtex_lightmap},
};

use super::{
    BatchKey, BatchLight, LightingFallback, MAX_TRIANGLES, MapRender, MapRenderReport,
    OVERLAY_FLAG, OVERLAY_NAME, WorldVisibility, ambient, entities,
    entities::Entity,
    lighting,
    model::{Model, Skinning},
    probes::Blocks,
    sky, visibility, water_depth,
};

mod aggregates;
mod assembler;
mod placement;
mod transform;

pub(in crate::map_render) use assembler::{Assembler, skin};
pub(in crate::map_render) use placement::Placement;
pub(in crate::map_render) use transform::{Transform, byte_tint, is_overlay, word};

/// The installed resources assembly asks for, by source name.
pub(in crate::map_render) trait AssetSource {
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

pub(in crate::map_render) struct Packages<'a>(pub(in crate::map_render) &'a [&'a VpkArchive]);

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

pub(in crate::map_render) fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: message.into(),
    }
}

pub(in crate::map_render) fn too_many_triangles(actual: u64) -> SourceAssetError {
    SourceAssetError::LimitExceeded {
        kind: "map render triangle count",
        actual,
        limit: MAX_TRIANGLES as u64,
    }
}

/// An array member, empty when the member is absent.
pub(in crate::map_render) fn items<'a>(value: &'a Kv3Value, name: &str) -> Result<&'a [Kv3Value]> {
    value.get(name).map_or(Ok(&[]), Kv3Value::array)
}

/// A string member, empty when the member is absent.
pub(in crate::map_render) fn text<'a>(value: &'a Kv3Value, name: &str) -> Result<&'a str> {
    value.get(name).map_or(Ok(""), Kv3Value::string)
}

pub(in crate::map_render) fn assemble(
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
pub(in crate::map_render) fn world(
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
