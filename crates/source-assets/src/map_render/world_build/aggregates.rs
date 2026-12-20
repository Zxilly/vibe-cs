//! Clutter instance and aggregate mesh fragment assembly for world nodes.
use std::collections::HashMap;

use crate::{Kv3Value, Result};

use super::{
    super::{
        ModelSkip, WorldVisibility,
        model::{in_lowest_level, material_overrides},
        streams::Painted,
    },
    Assembler, AssetSource, Placement, Transform,
    assembler::transform_clusters,
    byte_tint, invalid, is_overlay, items, text, word,
};

impl<S: AssetSource> Assembler<'_, S> {
    pub(in crate::map_render) fn clutter(&mut self, clutter: &Kv3Value) -> Result<()> {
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
        let skin = material_overrides(&model.material_groups, text(clutter, "m_materialGroup")?);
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

    pub(super) fn aggregate(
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

        // Levels are numbered within each setup, and each draw call can
        // populate a different subset of those levels.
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
        let draw_index = |fragment: &Kv3Value| fragment.field("m_nDrawCallIndex")?.index();
        let mut combined = HashMap::<(i64, usize), u64>::new();
        for fragment in fragments {
            *combined
                .entry((setup(fragment)?, draw_index(fragment)?))
                .or_default() |= mask(fragment)?;
        }

        let mut transforms = items(aggregate, "m_fragmentTransforms")?.iter();
        let mut records = Vec::with_capacity(fragments.len());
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
            let index = draw_index(fragment)?;
            records.push(LodFragment {
                setup: setup(fragment)?,
                levels: mask(fragment)?,
                bounds: mesh
                    .draws
                    .get(index)
                    .filter(|_| transform.determinant() != 0.0)
                    .and_then(|draw| world_bounds(transform, &draw.positions)),
                transform,
                index,
            });
        }
        let superseded = superseded_levels(&records);
        for ((fragment, record), superseded) in fragments.iter().zip(&records).zip(superseded) {
            let (transform, index, levels) = (record.transform, record.index, record.levels);
            if transform.determinant() == 0.0 {
                self.report.degenerate_placements += 1;
                continue;
            }
            if levels != 0
                && (superseded || !in_lowest_level(levels, combined[&(record.setup, index)]))
            {
                self.report.lod_fragments += 1;
                continue;
            }
            let draw = mesh
                .draws
                .get(index)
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
}

type Bounds = ([f32; 3], [f32; 3]);

struct LodFragment {
    setup: i64,
    levels: u64,
    transform: Transform,
    index: usize,
    /// World bounds of a drawable fragment; `None` for degenerate or invalid draws.
    bounds: Option<Bounds>,
}

fn world_bounds(transform: Transform, positions: &[[f32; 3]]) -> Option<Bounds> {
    let mut points = positions.iter().map(|&position| transform.apply(position));
    let first = points.next()?;
    Some(points.fold((first, first), |(min, max), point| {
        (
            std::array::from_fn(|axis| min[axis].min(point[axis])),
            std::array::from_fn(|axis| max[axis].max(point[axis])),
        )
    }))
}

/// Coarse LOD draws of one prop are separate draw calls occupying the prop's own space.
/// A fragment is superseded when a finer level of the same LOD setup coincides with it:
/// on every axis the bounds overlap by at least half the smaller extent. Props without a
/// coincident finer fragment keep their finest available level.
fn superseded_levels(records: &[LodFragment]) -> Vec<bool> {
    let mut by_setup = HashMap::<i64, Vec<(u32, Bounds)>>::new();
    for record in records.iter().filter(|record| record.levels != 0) {
        if let Some(bounds) = record.bounds {
            by_setup
                .entry(record.setup)
                .or_default()
                .push((record.levels.trailing_zeros(), bounds));
        }
    }
    records
        .iter()
        .map(|record| {
            let (Some(bounds), Some(group)) = (record.bounds, by_setup.get(&record.setup)) else {
                return false;
            };
            let level = record.levels.trailing_zeros();
            record.levels != 0
                && group
                    .iter()
                    .any(|&(finer, other)| finer < level && coincide(bounds, other))
        })
        .collect()
}

fn coincide((a_min, a_max): Bounds, (b_min, b_max): Bounds) -> bool {
    (0..3).all(|axis| {
        let overlap = a_max[axis].min(b_max[axis]) - a_min[axis].max(b_min[axis]);
        let extent = (a_max[axis] - a_min[axis]).min(b_max[axis] - b_min[axis]);
        overlap + 1.0 >= 0.5 * extent
    })
}
