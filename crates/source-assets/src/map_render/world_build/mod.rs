//! World resource loading, assembly orchestration, and asset source trait.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    rc::Rc,
};

use rayon::prelude::*;

use crate::{
    Kv3Value, Resource, Result, SkipReason, SourceAssetError, VpkArchive, decode_kv3,
    map_scene::MapMaterialResponse,
    material::{
        self as base_material, ResolvedMaterial, decode_compiled_texture, read_compiled_resource,
    },
    vtex::{VtexBlocks, read_vtex_lightmap},
};

use super::{
    BASE_LAYER, BatchKey, BatchLight, LightingFallback, MAX_TRIANGLES, MapRender, MapRenderReport,
    OVERLAY_FLAG, OVERLAY_NAME, WorldVisibility, ambient, entities,
    entities::Entity,
    lighting, material,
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

pub(in crate::map_render) type PrefetchedMaterials = Vec<(
    String,
    Result<(ResolvedMaterial, MapMaterialResponse<String>)>,
)>;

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
    /// Optional parallel prefetch of compiled models (`Packages` overrides with `rayon`).
    fn prefetch_models(
        &mut self,
        _names: &[String],
    ) -> Option<Vec<(String, Result<Option<Model>>)>> {
        None
    }
    /// Optional parallel prefetch of compiled material KV3 trees (`Packages` overrides with `rayon`).
    fn prefetch_materials(&mut self, _names: &[String]) -> Option<PrefetchedMaterials> {
        None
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

    fn prefetch_models(
        &mut self,
        names: &[String],
    ) -> Option<Vec<(String, Result<Option<Model>>)>> {
        let packages = self.0;
        let decoded = names
            .par_iter()
            .map(|name| {
                let res = match read_compiled_resource(packages, name) {
                    Ok(bytes) => Model::parse(&bytes, Skinning::Ignored)
                        .map(Some)
                        .map_err(|error| invalid(format!("{name}: {error}"))),
                    Err(SourceAssetError::EntryNotFound(_)) => Ok(None),
                    Err(error) => Err(error),
                };
                (name.clone(), res)
            })
            .collect();
        Some(decoded)
    }

    fn prefetch_materials(&mut self, names: &[String]) -> Option<PrefetchedMaterials> {
        let packages = self.0;
        let decoded = names
            .par_iter()
            .map(|name| {
                let res = match read_compiled_resource(packages, name) {
                    Ok(bytes) => {
                        let parsed = Resource::parse(&bytes)
                            .and_then(|r| r.required(*b"DATA"))
                            .and_then(|b| decode_kv3(b.data));
                        match parsed {
                            Ok(data) => {
                                let resolved = base_material::resolve(name, Some(&data))
                                    .unwrap_or(ResolvedMaterial::Skip(SkipReason::Unsupported));
                                let response = match &resolved {
                                    ResolvedMaterial::Surface(surface) => {
                                        material::response(&data, surface)
                                    }
                                    ResolvedMaterial::Skip(_) => MapMaterialResponse::default(),
                                };
                                Ok((resolved, response))
                            }
                            Err(error) if error.is_package_fault() => Err(error),
                            Err(_) => Ok((
                                ResolvedMaterial::Skip(SkipReason::Unreadable),
                                MapMaterialResponse::default(),
                            )),
                        }
                    }
                    Err(SourceAssetError::EntryNotFound(_)) => {
                        let resolved = base_material::resolve(name, None)
                            .unwrap_or(ResolvedMaterial::Skip(SkipReason::Unsupported));
                        Ok((resolved, MapMaterialResponse::default()))
                    }
                    Err(error) if error.is_package_fault() => Err(error),
                    Err(_) => Ok((
                        ResolvedMaterial::Skip(SkipReason::Unreadable),
                        MapMaterialResponse::default(),
                    )),
                };
                (name.clone(), res)
            })
            .collect();
        Some(decoded)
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
    prefetch_node_assets(&mut assembler, &nodes)?;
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

/// Decodes all unique models and materials referenced by visible world-node objects in parallel
/// before deterministic `Assembler` placement so multi-core CPUs saturate VPK/meshopt/KV3 parsing.
fn prefetch_node_assets<S: AssetSource>(
    assembler: &mut Assembler<'_, S>,
    nodes: &[Kv3Value],
) -> Result<()> {
    let mut model_names = BTreeSet::<String>::new();
    let mut material_names = BTreeSet::<String>::new();
    for node in nodes {
        let layers = items(node, "m_layerNames")?
            .iter()
            .map(Kv3Value::string)
            .collect::<Result<Vec<_>>>()?;
        let is_hidden = |layer: Option<&Kv3Value>| -> bool {
            layer
                .and_then(|v| v.index().ok())
                .and_then(|idx| layers.get(idx))
                .is_some_and(|name| *name != BASE_LAYER)
        };
        let object_layers = items(node, "m_sceneObjectLayerIndices")?;
        for (ordinal, object) in items(node, "m_sceneObjects")?.iter().enumerate() {
            if is_hidden(object_layers.get(ordinal)) {
                continue;
            }
            if let Ok(name) = text(object, "m_renderableModel")
                && !name.is_empty()
            {
                model_names.insert(name.to_owned());
            }
        }
        for aggregate in items(node, "m_aggregateSceneObjects")? {
            if is_hidden(aggregate.get("m_nLayer")) {
                continue;
            }
            if let Ok(name) = text(aggregate, "m_renderableModel")
                && !name.is_empty()
            {
                model_names.insert(name.to_owned());
            }
        }
        for clutter in items(node, "m_clutterSceneObjects")? {
            if is_hidden(clutter.get("m_nLayer")) {
                continue;
            }
            if let Ok(name) = text(clutter, "m_renderableModel")
                && !name.is_empty()
            {
                model_names.insert(name.to_owned());
            }
        }
        for replacement in items(node, "m_materialOverrides")? {
            if let Ok(name) = text(replacement, "m_pMaterial")
                && !name.is_empty()
            {
                material_names.insert(name.to_owned());
            }
        }
    }
    let model_list: Vec<String> = model_names.into_iter().collect();
    if let Some(decoded_models) = assembler.source.prefetch_models(&model_list) {
        for (name, res) in decoded_models {
            let model = res?.map(Rc::new);
            if let Some(m) = &model {
                for mesh in m.meshes.iter().filter(|mesh| mesh.shown) {
                    for draw in &mesh.draws {
                        if !draw.material.is_empty() {
                            material_names.insert(draw.material.clone());
                        }
                    }
                }
                for (_, group) in &m.material_groups {
                    for mat in group {
                        if !mat.is_empty() {
                            material_names.insert(mat.clone());
                        }
                    }
                }
            }
            assembler.models.insert(name, model);
        }
    }
    let mat_list: Vec<String> = material_names.into_iter().collect();
    if let Some(decoded_mats) = assembler.source.prefetch_materials(&mat_list) {
        for (name, res) in decoded_mats {
            let mat = res?;
            assembler.materials.insert(name, Rc::new(mat));
        }
    }
    Ok(())
}
