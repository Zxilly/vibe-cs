//! What assembly placed, and what it left out and why.
use std::collections::BTreeMap;

use super::LightingReport;
use crate::SkipReason;

/// What was assembled, and what was left out and why.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MapRenderReport {
    pub world_nodes: usize,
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
    /// Why fog that the map places is not drawn.
    pub fog_fallback: Option<String>,
    /// Environment maps that water would reflect but that cannot be read.
    pub capture_fallback: Option<String>,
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

impl MapRenderReport {
    /// Leaves out `triangles` of the material `name`; the first reason given
    /// for a material stands.
    pub(crate) fn skip_material(&mut self, name: &str, reason: SkipReason, triangles: u64) {
        let skipped = self
            .skipped_materials
            .entry(name.to_owned())
            .or_insert(SkippedMaterial {
                reason,
                triangles: 0,
            });
        skipped.triangles = skipped.triangles.saturating_add(triangles);
    }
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
