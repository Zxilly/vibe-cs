//! World-node scene object and material assembly.
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use crate::{
    Kv3Value, Result, SkipReason,
    map_scene::{MapMaterialResponse, bounds},
    material::{self as base_material, ResolvedMaterial},
};

use super::{
    AssetSource, BatchKey, Placement, Transform, invalid, is_overlay, items, text,
    super::{
        BASE_LAYER, MapRenderBatch, MapRenderReport, ModelSkip, SkippedModel, WorldVisibility,
        material,
        model::Model,
        streams::{self, Override, Painted, Tally},
        visibility,
    },
};

pub(in crate::map_render) struct Assembler<'s, S> {
    pub(in crate::map_render) source: &'s mut S,
    pub(in crate::map_render) models: HashMap<String, Option<Rc<Model>>>,
    pub(in crate::map_render) materials:
        HashMap<String, Rc<(ResolvedMaterial, MapMaterialResponse<String>)>>,
    /// Batches separate overlay state, lightmap use and authored normals.
    pub(in crate::map_render) batches: BTreeMap<BatchKey, MapRenderBatch>,
    pub(in crate::map_render) triangles: usize,
    /// The scene has a lightmap that lightmapped draws can use.
    pub(in crate::map_render) lightmapped: bool,
    /// This world is a 3D skybox.
    pub(in crate::map_render) sky: bool,
    pub(in crate::map_render) report: MapRenderReport,
}

impl<S: AssetSource> Assembler<'_, S> {
    pub(in crate::map_render) fn node(&mut self, node: &Kv3Value) -> Result<()> {
        self.node_with_visibility(node, None)
    }

    pub(in crate::map_render) fn node_with_visibility(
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

    pub(in crate::map_render) fn model(&mut self, name: &str) -> Result<Option<Rc<Model>>> {
        if !self.models.contains_key(name) {
            let model = self.source.model(name)?.map(Rc::new);
            self.models.insert(name.to_owned(), model);
        }
        Ok(self.models[name].clone())
    }

    pub(in crate::map_render) fn skip_model(&mut self, name: &str, reason: ModelSkip, placements: u64) {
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
    pub(super) fn placed_model(&mut self, name: &str, placements: u64) -> Result<Option<Rc<Model>>> {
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
    pub(super) fn place_meshes(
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

    pub(in crate::map_render) fn material(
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
}

pub(super) fn transform_clusters<'a>(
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

/// The material replacements a named skin makes. Unknown names, like the
/// default ones, keep the model's own materials.
pub(in crate::map_render) fn skin<'a>(model: &'a Model, name: &str) -> HashMap<&'a str, &'a str> {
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
