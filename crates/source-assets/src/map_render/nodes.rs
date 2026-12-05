//! What the world nodes place: scene objects with their material overrides and
//! vertex streams, aggregate fragments and clutter, skipping layers that game
//! logic toggles.
use std::collections::HashMap;

use super::{
    Assembler, AssetSource, ModelSkip, Placement, Transform, invalid, items,
    model::{Model, in_lowest_level},
    streams::{self, Override, Painted, Tally},
    text,
};
use crate::{Kv3Value, Result};

// Layers other than this one are toggled by game logic.
const BASE_LAYER: &str = "world_layer_base";
const OVERLAY_FLAG: u64 = 0x2000;
const OVERLAY_NAME: &str = "OBJECT_TYPE_OVERLAY";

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
pub(super) fn word(value: i64) -> Result<u32> {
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

impl<S: AssetSource> Assembler<'_, S> {
    pub(super) fn node(&mut self, node: &Kv3Value) -> Result<()> {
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
            self.scene_object(object, replacements, painted)?;
        }
        for aggregate in items(node, "m_aggregateSceneObjects")? {
            if hidden(aggregate.get("m_nLayer"))? {
                self.report.hidden_layer_objects += 1;
                continue;
            }
            self.aggregate(aggregate)?;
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

    fn scene_object(
        &mut self,
        object: &Kv3Value,
        replacements: &[&Kv3Value],
        streams: &[Override],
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
            tint,
            material: "",
            overlay: is_overlay(object.get("m_nObjectTypeFlags"))?,
            overlay_order: i32::try_from(overlay_order)
                .map_err(|_| invalid("overlay render order"))?,
        };
        let skin = skin(&model, text(object, "m_skin")?);
        self.place_meshes(&model, &placement, &skin, replacements, streams)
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
    ) -> Result<()> {
        for mesh in &model.meshes {
            for (ordinal, draw) in mesh.draws.iter().enumerate() {
                let material = match replacement(replacements, mesh.index, ordinal)? {
                    Some(material) => material,
                    None => skin
                        .get(draw.material.as_str())
                        .copied()
                        .unwrap_or(&draw.material),
                };
                self.place(
                    draw,
                    &Placement {
                        material,
                        ..*placement
                    },
                    &Painted::replaced(draw, streams, mesh.index, ordinal),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn clutter<'a>(&mut self, clutter: &'a Kv3Value) -> Result<()> {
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
        let instance = |values: &'a [Kv3Value], index: usize| {
            values
                .get(index)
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
                tint: byte_tint(instance(tints, index)?)?,
                material: "",
                overlay,
                overlay_order: 0,
            };
            self.place_meshes(&model, &placement, &skin, &[], &[])?;
            self.report.clutter_instances += 1;
        }
        Ok(())
    }

    fn aggregate(&mut self, aggregate: &Kv3Value) -> Result<()> {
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
        let [mesh] = model.meshes.as_slice() else {
            return Err(invalid(format!(
                "{name}: aggregate model has {} meshes, expected one",
                model.meshes.len()
            )));
        };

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
            self.place(
                draw,
                &Placement {
                    transform,
                    tint: fragment
                        .get("m_vTintColor")
                        .map_or(Ok([1.0; 4]), byte_tint)?,
                    material: &draw.material,
                    overlay: is_overlay(fragment.get("m_objectFlags"))?,
                    overlay_order: 0,
                },
                &Painted::of(draw),
            )?;
        }
        Ok(())
    }
}

/// The material replacements a named skin makes. Unknown names, like the
/// default ones, keep the model's own materials.
pub(super) fn skin<'a>(model: &'a Model, name: &str) -> HashMap<&'a str, &'a str> {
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
