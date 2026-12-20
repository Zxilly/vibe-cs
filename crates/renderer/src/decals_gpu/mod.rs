//! Persistent round-scoped World Decal System (`WorldDecalSystem`) and fast map collision BVH
//! (`WorldCollisionBvh`).
//!
//! Features:
//! - Lightweight SAH/midpoint BVH built from `NativeMapScene` static opaque and glass triangles
//!   in milliseconds for fast raycast surface-normal & material queries (also shared with
//!   `GroundFireSystem` and `CombatFxSystem` physics!).
//! - Bounded ring-buffers per decal category:
//!   - 256 POM bullet holes (concrete, wood, metal, and glass profiles)
//!   - 128 normal-mapped blood splatters (floor pools + directional wall sprays behind hit target)
//!   - 32 HE explosion & molotov scorch marks
//! - Clean round reset (`reset_round`) and polygon-offset depth bias to prevent z-fighting.

mod bvh;
mod character_decals;
mod clip_and_probes;
mod emit_blood;
mod emit_impacts;
mod pipeline;
mod reconstruct_normals;
mod render;
mod textures;
mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_routing;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use glam::Vec3;
use vibe_cs_source_assets::NativeActorProbes;

use types::{ClippedDecalEntry, DecalVertex, DrawRange};

pub(crate) use bvh::ShotHit;
pub use bvh::WorldCollisionBvh;
pub use character_decals::{CharacterDecalMesh, CharacterDecalParams, CharacterDecalProjector};
pub use clip_and_probes::sample_actor_probes_directional;
pub use emit_blood::eval_blood_coverage;
pub use reconstruct_normals::{DepthNormalReconstructor, ReconstructNormalsParams};
pub(crate) use textures::upload_native_texture_2d;
pub use types::{
    CollisionTriangle, DecalRenderParams, MAX_BLOOD_DECALS, MAX_BULLET_DECALS, MAX_BURN_DECALS,
    MAX_SCORCH_DECALS, ProjectedDecal, SurfaceHit, SurfaceMaterialKind,
};

/// Persistent round-scoped GPU World Decal System matching `968dc392:worldDecals.ts`.
pub struct WorldDecalSystem {
    pipeline_alpha: wgpu::RenderPipeline,
    pipeline_bullet_multiply: wgpu::RenderPipeline,
    pipeline_scorch_modulate2x: wgpu::RenderPipeline,
    frame_buf: wgpu::Buffer,
    map_fog: [[f32; 4]; 3],
    bind_group: wgpu::BindGroup,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    has_blood_normal: bool,

    bullet_ring: VecDeque<ClippedDecalEntry>,
    bullet_keys: HashSet<([i32; 3], [i32; 3])>,
    blood_ring: VecDeque<ClippedDecalEntry>,
    prev_blood_wall_hits: HashMap<String, (f32, Vec3)>,
    scorch_ring: VecDeque<ClippedDecalEntry>,
    burn_ring: VecDeque<ClippedDecalEntry>,
    burn_cells: HashSet<(i32, i32, i32)>,

    actor_probes: Option<Arc<NativeActorProbes>>,
    decal_time_sec: Option<f32>,
    rebuilding: bool,
    dirty: bool,

    scorch_range: DrawRange,
    burn_range: DrawRange,
    mod_bullet_range: DrawRange,
    alpha_bullet_range: DrawRange,
    translucent_bullet_range: DrawRange,
    blood_range: DrawRange,
    cpu_vertices: Vec<DecalVertex>,
    cpu_indices: Vec<u32>,
}

impl std::fmt::Debug for WorldDecalSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldDecalSystem")
            .field("bullets", &self.bullet_ring.len())
            .field("blood", &self.blood_ring.len())
            .field("scorches", &self.scorch_ring.len())
            .field("burns", &self.burn_ring.len())
            .field("has_blood_normal", &self.has_blood_normal)
            .finish_non_exhaustive()
    }
}

impl WorldDecalSystem {
    /// Sets the map's 6-face actor light probes for shadowed blood lighting (P1-4).
    pub fn set_actor_probes(&mut self, probes: Option<&Arc<NativeActorProbes>>) {
        self.actor_probes = probes.map(Arc::clone);
    }

    /// Sets the round-relative decal clock (in seconds) driving blood drying/spread and burn fade.
    /// Active map gradient fog packed as `[grad_fog, grad_fog_height, grad_fog_color]` from the map's
    /// `LightingUniforms` (all zero = no fog).
    pub fn set_map_fog(&mut self, fog: [[f32; 4]; 3]) {
        self.map_fog = fog;
    }

    pub fn set_decal_time(&mut self, time_sec: f32) {
        self.decal_time_sec = Some(time_sec.max(0.0));
    }

    /// Begins a deterministic tick-ordered round decal rebuild (e.g. after replay seek).
    pub fn begin_round_rebuild(&mut self) {
        self.reset_round();
        self.rebuilding = true;
    }

    /// Completes a round decal rebuild and marks GPU buffers for upload on the next `prepare`.
    pub fn end_round_rebuild(&mut self) {
        self.rebuilding = false;
        self.dirty = true;
    }

    /// Clears all persistent decals cleanly on round change or backward replay seek.
    pub fn reset_round(&mut self) {
        self.bullet_ring.clear();
        self.bullet_keys.clear();
        self.blood_ring.clear();
        self.prev_blood_wall_hits.clear();
        self.scorch_ring.clear();
        self.burn_ring.clear();
        self.burn_cells.clear();
        self.scorch_range = DrawRange::default();
        self.burn_range = DrawRange::default();
        self.mod_bullet_range = DrawRange::default();
        self.alpha_bullet_range = DrawRange::default();
        self.translucent_bullet_range = DrawRange::default();
        self.blood_range = DrawRange::default();
        self.dirty = true;
    }

    /// Current counts `(bullets, blood, scorches + burns)`.
    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        (
            self.bullet_ring.len(),
            self.blood_ring.len(),
            self.scorch_ring.len() + self.burn_ring.len(),
        )
    }

    /// Current per-category counts `(bullets, blood, he_scorches, molotov_burns)`.
    #[must_use]
    pub fn detailed_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.bullet_ring.len(),
            self.blood_ring.len(),
            self.scorch_ring.len(),
            self.burn_ring.len(),
        )
    }
}
