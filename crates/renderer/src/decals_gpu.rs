//! Persistent round-scoped World Decal System (`WorldDecalSystem`) and fast map collision BVH
//! (`WorldCollisionBvh`).
//!
//! Features:
//! - Lightweight SAH/midpoint BVH built directly from `NativeMapScene` static opaque triangles
//!   in milliseconds for fast raycast surface-normal & material queries (also shared with
//!   `GroundFireSystem` and `CombatFxSystem` physics!).
//! - Bounded ring-buffers per decal category:
//!   - 256 POM bullet holes (per material: concrete, wood, metal, glass, dirt)
//!   - 128 normal-mapped blood splatters (floor pools + directional wall sprays behind hit target)
//!   - 32 HE explosion & molotov scorch marks
//! - Clean round reset (`reset_round`) and polygon-offset depth bias to prevent z-fighting.

use std::collections::{HashSet, VecDeque};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    Encoding, NativeActorProbes, NativeAlphaMode, NativeMapScene, NativeMaterial, NativeTexture,
    NativeUtilitySprites,
};

use crate::{
    camera::source_to_world,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

/// Maximum persistent bullet-hole decals kept per round.
pub const MAX_BULLET_DECALS: usize = 256;
/// Maximum persistent normal-mapped blood decals kept per round.
pub const MAX_BLOOD_DECALS: usize = 128;
/// Maximum persistent HE scorch decals kept per round.
pub const MAX_SCORCH_DECALS: usize = 64;
/// Maximum persistent Molotov/Incendiary per-cell burn decals kept per round.
pub const MAX_BURN_DECALS: usize = 384;

const MAX_DECAL_VERTICES: usize = 49_152;
const MAX_DECAL_INDICES: usize = 98_304;
const BVH_LEAF_TRIS: usize = 8;

const DECAL_NORMAL_OFFSET: f32 = 0.14;
const DECAL_RECEIVER_DEPTH: f32 = 1.0;
const TRIANGLE_NORMAL_DOT_MIN: f32 = 0.94;
const BLOOD_TRACE_DISTANCE: f32 = 168.0;
const WALL_NORMAL_Y_THRESHOLD: f32 = 0.55;
const INFERNO_CELL_SIZE: f32 = 15.0;
const INFERNO_FADE_SECONDS: f32 = 34.0;

/// Surface material category used by decals, bullet impacts, and collision queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfaceMaterialKind {
    #[default]
    Concrete,
    Metal,
    Wood,
    Glass,
    Dirt,
    Water,
}

impl SurfaceMaterialKind {
    /// Classifies a Source 2 [`NativeMaterial`] into a combat/decal surface material.
    #[must_use]
    pub fn from_native_material(mat: &NativeMaterial) -> Self {
        if mat.is_water || mat.water.is_some() {
            return Self::Water;
        }
        if mat.glass.is_some() {
            return Self::Glass;
        }
        let lower = mat.shader.to_ascii_lowercase();
        if lower.contains("glass") {
            return Self::Glass;
        }
        if lower.contains("water") {
            return Self::Water;
        }
        if mat.metalness >= 0.45 || lower.contains("metal") {
            return Self::Metal;
        }
        if lower.contains("wood") || lower.contains("plank") || lower.contains("crate") {
            return Self::Wood;
        }
        if lower.contains("dirt")
            || lower.contains("sand")
            || lower.contains("mud")
            || lower.contains("grass")
            || lower.contains("foliage")
        {
            return Self::Dirt;
        }
        Self::Concrete
    }

    const fn decal_slot(self) -> f32 {
        match self {
            Self::Concrete | Self::Water => 0.0,
            Self::Wood => 1.0,
            Self::Metal => 2.0,
            Self::Glass => 6.0,
            Self::Dirt => 7.0,
        }
    }
}

/// One static collision triangle in renderer Y-up world space.
#[derive(Debug, Clone, Copy)]
pub struct CollisionTriangle {
    pub a: Vec3,
    pub b: Vec3,
    pub c: Vec3,
    pub normal: Vec3,
    pub two_sided: bool,
    pub material: SurfaceMaterialKind,
}

impl CollisionTriangle {
    /// Constructs a collision triangle from 3 world-space vertices.
    #[must_use]
    pub fn new(
        a: Vec3,
        b: Vec3,
        c: Vec3,
        two_sided: bool,
        material: SurfaceMaterialKind,
    ) -> Self {
        let normal = (b - a).cross(c - a).normalize_or_zero();
        Self {
            a,
            b,
            c,
            normal,
            two_sided,
            material,
        }
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let min = self.a.min(self.b).min(self.c);
        let max = self.a.max(self.b).max(self.c);
        (min, max)
    }

    fn centroid(&self) -> Vec3 {
        (self.a + self.b + self.c) * (1.0 / 3.0)
    }
}

/// Result of a world surface raycast or ground probe against [`WorldCollisionBvh`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    pub point: Vec3,
    /// Unit outward-facing surface normal in renderer Y-up world space.
    pub normal: Vec3,
    /// Distance along the cast ray.
    pub t: f32,
    pub material: SurfaceMaterialKind,
}

#[derive(Debug, Clone)]
struct BvhNode {
    bmin: Vec3,
    bmax: Vec3,
    /// If `count > 0`, leaf range `start..start+count` in `triangles`; otherwise `start` is left child index and `start+1` is right child.
    start: u32,
    count: u32,
}

/// Fast lightweight BVH spatial index over static map geometry for decal projection,
/// fire climbing/landing, and 60Hz/90Hz rigid-body physics bounces.
#[derive(Debug, Clone, Default)]
pub struct WorldCollisionBvh {
    triangles: Vec<CollisionTriangle>,
    nodes: Vec<BvhNode>,
}

impl WorldCollisionBvh {
    /// Builds a collision BVH directly from [`NativeMapScene`] static solid triangles.
    #[must_use]
    pub fn from_map_scene(scene: &NativeMapScene) -> Self {
        let mut tris = Vec::new();
        for batch in &scene.batches {
            if batch.overlay {
                continue;
            }
            let Some(mat) = scene.materials.get(batch.material) else {
                continue;
            };
            if mat.alpha != NativeAlphaMode::Opaque && mat.glass.is_none() {
                continue;
            }
            let surf_mat = SurfaceMaterialKind::from_native_material(mat);
            for tri in batch.indices.as_chunks::<3>().0 {
                let (Some(&pa), Some(&pb), Some(&pc)) = (
                    batch.positions.get(tri[0] as usize),
                    batch.positions.get(tri[1] as usize),
                    batch.positions.get(tri[2] as usize),
                ) else {
                    continue;
                };
                let a = source_to_world(pa);
                let b = source_to_world(pb);
                let c = source_to_world(pc);
                let cross = (b - a).cross(c - a);
                if cross.length_squared() <= 1e-4 {
                    continue;
                }
                tris.push(CollisionTriangle {
                    a,
                    b,
                    c,
                    normal: cross.normalize(),
                    two_sided: mat.two_sided,
                    material: surf_mat,
                });
            }
        }
        Self::from_triangles(tris)
    }

    /// Builds a BVH from an arbitrary list of world-space collision triangles.
    #[must_use]
    pub fn from_triangles(mut triangles: Vec<CollisionTriangle>) -> Self {
        if triangles.is_empty() {
            return Self::default();
        }
        let mut nodes = Vec::with_capacity(triangles.len() / 2 + 1);
        let len = triangles.len();
        build_bvh_node(&mut triangles, &mut nodes, 0, len);
        Self { triangles, nodes }
    }

    /// Number of indexed collision triangles.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// Whether the BVH contains no triangles.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// Casts a world-space ray from `origin` along unit `dir` up to `max_dist`.
    #[must_use]
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<SurfaceHit> {
        if self.nodes.is_empty() || max_dist <= 0.0 {
            return None;
        }
        let dir = dir.normalize_or_zero();
        if dir.length_squared() < 0.5 {
            return None;
        }
        let inv_dir = Vec3::new(
            if dir.x.abs() > 1e-8 { 1.0 / dir.x } else { 1e9 },
            if dir.y.abs() > 1e-8 { 1.0 / dir.y } else { 1e9 },
            if dir.z.abs() > 1e-8 { 1.0 / dir.z } else { 1e9 },
        );

        let mut best_t = max_dist;
        let mut best_hit: Option<SurfaceHit> = None;

        let mut stack = [0usize; 64];
        let mut sp = 0usize;
        stack[sp] = 0;
        sp += 1;

        while sp > 0 {
            sp -= 1;
            let node_idx = stack[sp];
            let node = &self.nodes[node_idx];
            if !ray_aabb_hit(origin, inv_dir, node.bmin, node.bmax, best_t) {
                continue;
            }
            if node.count > 0 {
                let start = node.start as usize;
                let end = start + node.count as usize;
                for tri in &self.triangles[start..end] {
                    if let Some((t, normal)) = intersect_triangle(origin, dir, tri, best_t) {
                        best_t = t;
                        best_hit = Some(SurfaceHit {
                            point: origin + dir * t,
                            normal,
                            t,
                            material: tri.material,
                        });
                    }
                }
            } else {
                let left = node.start as usize;
                let right = left + 1;
                if sp + 2 <= stack.len() {
                    stack[sp] = right;
                    stack[sp + 1] = left;
                    sp += 2;
                }
            }
        }
        best_hit
    }

    /// Traces a finite world-space segment from `from` to `to`.
    #[must_use]
    pub fn segment_cast(&self, from: Vec3, to: Vec3) -> Option<SurfaceHit> {
        let delta = to - from;
        let len = delta.length();
        if len <= 1e-4 {
            return None;
        }
        self.raycast(from, delta / len, len)
    }

    /// Probes downward (`-Y`) from `pos + Y * lift` up to `max_drop` to find walkable ground.
    #[must_use]
    pub fn ground_below(&self, pos: Vec3, lift: f32, max_drop: f32) -> Option<SurfaceHit> {
        let origin = pos + Vec3::Y * lift;
        let hit = self.raycast(origin, Vec3::NEG_Y, lift + max_drop)?;
        (hit.normal.y >= 0.45).then_some(hit)
    }

    /// Visits every indexed collision triangle whose AABB overlaps `[min, max]`.
    ///
    /// Matches `968dc392:worldDecals.ts::MapDecalSurface::visitTriangles` so decals can clip
    /// accurately to coplanar receiver geometry without overhanging stair risers or ledges.
    pub fn visit_triangles<F>(&self, min: Vec3, max: Vec3, mut f: F)
    where
        F: FnMut(&CollisionTriangle),
    {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = [0usize; 64];
        let mut sp = 0usize;
        stack[sp] = 0;
        sp += 1;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp]];
            if !aabb_intersects(node.bmin, node.bmax, min, max) {
                continue;
            }
            if node.count > 0 {
                let start = node.start as usize;
                let end = start + node.count as usize;
                for tri in &self.triangles[start..end] {
                    let (tmin, tmax) = tri.bounds();
                    if aabb_intersects(tmin, tmax, min, max) {
                        f(tri);
                    }
                }
            } else {
                let left = node.start as usize;
                let right = left + 1;
                if sp + 2 <= stack.len() {
                    stack[sp] = right;
                    stack[sp + 1] = left;
                    sp += 2;
                }
            }
        }
    }
}

#[inline]
fn aabb_intersects(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    a_min.x <= b_max.x
        && a_max.x >= b_min.x
        && a_min.y <= b_max.y
        && a_max.y >= b_min.y
        && a_min.z <= b_max.z
        && a_max.z >= b_min.z
}

fn build_bvh_node(
    tris: &mut [CollisionTriangle],
    nodes: &mut Vec<BvhNode>,
    start: usize,
    end: usize,
) -> usize {
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    let mut cmin = Vec3::splat(f32::INFINITY);
    let mut cmax = Vec3::splat(f32::NEG_INFINITY);

    for tri in &tris[start..end] {
        let (tmin, tmax) = tri.bounds();
        bmin = bmin.min(tmin);
        bmax = bmax.max(tmax);
        let c = tri.centroid();
        cmin = cmin.min(c);
        cmax = cmax.max(c);
    }

    let count = end - start;
    let my_idx = nodes.len();
    nodes.push(BvhNode {
        bmin,
        bmax,
        start: start as u32,
        count: count as u32,
    });

    if count <= BVH_LEAF_TRIS {
        return my_idx;
    }

    let extent = cmax - cmin;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    let axis_span = extent[axis];
    if axis_span <= 1e-4 {
        return my_idx;
    }

    let mid_val = f32::midpoint(cmin[axis], cmax[axis]);
    let mut split = start;
    for i in start..end {
        if tris[i].centroid()[axis] < mid_val {
            tris.swap(i, split);
            split += 1;
        }
    }
    if split == start || split == end {
        split = start + count / 2;
    }

    // Reserve two contiguous child slots so `left = start`, `right = start + 1`.
    let left_idx = nodes.len();
    nodes.push(BvhNode {
        bmin: Vec3::ZERO,
        bmax: Vec3::ZERO,
        start: 0,
        count: 0,
    });
    let right_idx = nodes.len();
    nodes.push(BvhNode {
        bmin: Vec3::ZERO,
        bmax: Vec3::ZERO,
        start: 0,
        count: 0,
    });

    nodes[my_idx].start = left_idx as u32;
    nodes[my_idx].count = 0;

    build_bvh_into(tris, nodes, left_idx, start, split);
    build_bvh_into(tris, nodes, right_idx, split, end);
    my_idx
}

fn build_bvh_into(
    tris: &mut [CollisionTriangle],
    nodes: &mut Vec<BvhNode>,
    node_idx: usize,
    start: usize,
    end: usize,
) {
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    let mut cmin = Vec3::splat(f32::INFINITY);
    let mut cmax = Vec3::splat(f32::NEG_INFINITY);

    for tri in &tris[start..end] {
        let (tmin, tmax) = tri.bounds();
        bmin = bmin.min(tmin);
        bmax = bmax.max(tmax);
        let c = tri.centroid();
        cmin = cmin.min(c);
        cmax = cmax.max(c);
    }

    let count = end - start;
    nodes[node_idx] = BvhNode {
        bmin,
        bmax,
        start: start as u32,
        count: count as u32,
    };
    if count <= BVH_LEAF_TRIS {
        return;
    }

    let extent = cmax - cmin;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    if extent[axis] <= 1e-4 {
        return;
    }

    let mid_val = f32::midpoint(cmin[axis], cmax[axis]);
    let mut split = start;
    for i in start..end {
        if tris[i].centroid()[axis] < mid_val {
            tris.swap(i, split);
            split += 1;
        }
    }
    if split == start || split == end {
        split = start + count / 2;
    }

    let left_idx = nodes.len();
    nodes.push(BvhNode {
        bmin: Vec3::ZERO,
        bmax: Vec3::ZERO,
        start: 0,
        count: 0,
    });
    let right_idx = nodes.len();
    nodes.push(BvhNode {
        bmin: Vec3::ZERO,
        bmax: Vec3::ZERO,
        start: 0,
        count: 0,
    });
    nodes[node_idx].start = left_idx as u32;
    nodes[node_idx].count = 0;

    build_bvh_into(tris, nodes, left_idx, start, split);
    build_bvh_into(tris, nodes, right_idx, split, end);
}

fn ray_aabb_hit(origin: Vec3, inv_dir: Vec3, bmin: Vec3, bmax: Vec3, max_t: f32) -> bool {
    let t0 = (bmin - origin) * inv_dir;
    let t1 = (bmax - origin) * inv_dir;
    let tmin = t0.min(t1);
    let tmax = t0.max(t1);
    let enter = tmin.x.max(tmin.y).max(tmin.z).max(0.0);
    let exit = tmax.x.min(tmax.y).min(tmax.z).min(max_t);
    exit >= enter
}

fn intersect_triangle(
    origin: Vec3,
    dir: Vec3,
    tri: &CollisionTriangle,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let e1 = tri.b - tri.a;
    let e2 = tri.c - tri.a;
    let pvec = dir.cross(e2);
    let det = e1.dot(pvec);
    if !tri.two_sided && det < 1e-6 {
        // Check if normal faces ray (accept front faces regardless of winding if dot < 0).
        if det.abs() < 1e-6 {
            return None;
        }
    } else if det.abs() < 1e-6 {
        return None;
    }

    let inv_det = 1.0 / det;
    let tvec = origin - tri.a;
    let u = tvec.dot(pvec) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qvec = tvec.cross(e1);
    let v = dir.dot(qvec) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(qvec) * inv_det;
    if t <= 1e-4 || t >= max_t {
        return None;
    }

    // Flip normal so it always faces toward the incoming ray.
    let mut n = tri.normal;
    if n.dot(dir) > 0.0 {
        n = -n;
    }
    Some((t, n))
}

// ── GPU World Decal System ──────────────────────────────────────────────────────────────────────

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DecalFrameUniforms {
    view_proj: [[f32; 4]; 4],
    eye_pos: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    sky_color: [f32; 4],
    ground_color: [f32; 4],
    clip_plane: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DecalVertex {
    pos: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 3],
    uv: [f32; 2],
    params: [f32; 4],
    proj_aux: [f32; 4],
    probe_light: [f32; 4],
}

impl DecalVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 36,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 44,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 60,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 76,
                shader_location: 6,
            },
        ],
    };
}

/// One projected world decal stored in a bounded category ring-buffer.
#[derive(Debug, Clone, Copy)]
pub struct ProjectedDecal {
    pub center: Vec3,
    pub normal: Vec3,
    pub tangent: Vec3,
    pub half_width: f32,
    pub half_height: f32,
    pub slot: f32,
    pub opacity: f32,
    pub pom_or_wet: f32,
    pub variant: f32,
}

#[derive(Debug, Clone)]
struct ClippedDecalEntry {
    decal: ProjectedDecal,
    vertices: Vec<DecalVertex>,
    indices: Vec<u32>,
}

#[derive(Debug, Clone, Copy, Default)]
struct DrawRange {
    start: u32,
    count: u32,
}

/// Camera & lighting frame inputs for [`WorldDecalSystem::render`].
#[derive(Debug, Clone, Copy)]
pub struct DecalRenderParams {
    pub view_proj: Mat4,
    pub eye_pos: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    pub clip_plane: [f32; 4],
    pub pom_strength: f32,
    pub time_sec: f32,
}

/// Persistent round-scoped GPU World Decal System matching `968dc392:worldDecals.ts`.
pub struct WorldDecalSystem {
    pipeline_alpha: wgpu::RenderPipeline,
    pipeline_bullet_multiply: wgpu::RenderPipeline,
    pipeline_scorch_modulate2x: wgpu::RenderPipeline,
    frame_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    has_blood_normal: bool,

    bullet_ring: VecDeque<ClippedDecalEntry>,
    blood_ring: VecDeque<ClippedDecalEntry>,
    scorch_ring: VecDeque<ClippedDecalEntry>,
    burn_ring: VecDeque<ClippedDecalEntry>,
    burn_cells: HashSet<(i32, i32, i32)>,

    actor_probes: Option<NativeActorProbes>,
    decal_time_sec: Option<f32>,
    rebuilding: bool,
    dirty: bool,

    scorch_range: DrawRange,
    burn_range: DrawRange,
    mod_bullet_range: DrawRange,
    alpha_bullet_range: DrawRange,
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
    /// Creates the decal renderer uploading CS2 decal textures from `NativeUtilitySprites`.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        // Concrete and wood `csgo_decalmodulate` textures author neutral gray at linear byte 128.
        let concrete = upload_decal_tex(
            device,
            queue,
            &sprites.concrete_decal,
            false,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateBullet,
        );
        let wood = upload_decal_tex(
            device,
            queue,
            &sprites.wood_decal,
            false,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateBullet,
        );
        let metal = upload_decal_tex(
            device,
            queue,
            &sprites.metal_decal,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::AlphaBullet,
        );
        let he_scorch = upload_decal_tex(
            device,
            queue,
            &sprites.he_scorch,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateScorch,
        );
        let molo_scorch = upload_decal_tex(
            device,
            queue,
            &sprites.molotov_scorch,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::ModulateScorch,
        );
        let blood_albedo = upload_decal_tex(
            device,
            queue,
            &sprites.blood_decal_albedo,
            true,
            gpu.has_bc_compression,
            FallbackDecalTex::BloodAlbedo,
        );
        let (blood_normal, has_blood_normal) = match upload_native_texture_2d(
            device,
            queue,
            &sprites.blood_decal_normal,
            false,
            gpu.has_bc_compression,
        ) {
            Some(view) => (view, true),
            None => (
                upload_rgba_2d(
                    device,
                    queue,
                    16,
                    16,
                    &[128u8, 128, 38, 255].repeat(16 * 16),
                    false,
                ),
                false,
            ),
        };

        Self::from_views(
            gpu,
            sample_count,
            &[
                concrete,
                wood,
                metal,
                he_scorch,
                molo_scorch,
                blood_albedo,
                blood_normal,
            ],
            has_blood_normal,
        )
    }

    /// Creates a decal renderer with procedural fallback textures (for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let mod_bullet_rgba = make_modulate_bullet_rgba(32);
        let alpha_bullet_rgba = make_radial_rgba(32, [58, 60, 64], 225);
        let scorch_rgba = make_modulate_scorch_rgba(32);
        let blood_rgba = make_blood_fallback_rgba(32, [110, 12, 10]);
        let flat_oct_norm = [128u8, 128, 38, 255].repeat(32 * 32);

        let concrete = upload_rgba_2d(device, queue, 32, 32, &mod_bullet_rgba, false);
        let wood = upload_rgba_2d(device, queue, 32, 32, &mod_bullet_rgba, false);
        let metal = upload_rgba_2d(device, queue, 32, 32, &alpha_bullet_rgba, true);
        let he_scorch = upload_rgba_2d(device, queue, 32, 32, &scorch_rgba, true);
        let molo_scorch = upload_rgba_2d(device, queue, 32, 32, &scorch_rgba, true);
        let blood_albedo = upload_rgba_2d(device, queue, 32, 32, &blood_rgba, true);
        let blood_normal = upload_rgba_2d(device, queue, 32, 32, &flat_oct_norm, false);

        Self::from_views(
            gpu,
            sample_count,
            &[
                concrete,
                wood,
                metal,
                he_scorch,
                molo_scorch,
                blood_albedo,
                blood_normal,
            ],
            false,
        )
    }

    fn from_views(
        gpu: &GpuContext,
        sample_count: u32,
        views: &[wgpu::TextureView; 7],
        has_blood_normal: bool,
    ) -> Self {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("decals-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/decals.wgsl").into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("decals-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex_2d_entry(1),
                tex_2d_entry(2),
                tex_2d_entry(3),
                tex_2d_entry(4),
                tex_2d_entry(5),
                tex_2d_entry(6),
                tex_2d_entry(7),
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("decals-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let make_pipeline = |label: &str, blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(DecalVertex::LAYOUT)],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: -1,
                        slope_scale: -1.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState {
                    count: resolved_samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };

        // 1) Alpha-blended pipeline (blood coverage + metal/glass bullets).
        let pipeline_alpha = make_pipeline("decals-alpha-pipeline", wgpu::BlendState::ALPHA_BLENDING);

        // 2) Multiply pipeline (`src = Dst, dst = Zero`) for concrete/wood/dirt `csgo_decalmodulate` bullets.
        let pipeline_bullet_multiply = make_pipeline(
            "decals-bullet-multiply-pipeline",
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
        );

        // 3) 2x Modulate pipeline (`src = Dst, dst = Src`) for HE scorches & Molotov burns (neutral gray 0.5).
        let pipeline_scorch_modulate2x = make_pipeline(
            "decals-scorch-modulate2x-pipeline",
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Src,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
        );

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decals-frame-uniforms"),
            size: std::mem::size_of::<DecalFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("decals-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 4,
            ..Default::default()
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("decals-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&views[3]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&views[4]),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&views[5]),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&views[6]),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decals-vb"),
            size: (MAX_DECAL_VERTICES * std::mem::size_of::<DecalVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decals-ib"),
            size: (MAX_DECAL_INDICES * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline_alpha,
            pipeline_bullet_multiply,
            pipeline_scorch_modulate2x,
            frame_buf,
            bind_group,
            vertex_buf,
            index_buf,
            has_blood_normal,
            bullet_ring: VecDeque::with_capacity(MAX_BULLET_DECALS),
            blood_ring: VecDeque::with_capacity(MAX_BLOOD_DECALS),
            scorch_ring: VecDeque::with_capacity(MAX_SCORCH_DECALS),
            burn_ring: VecDeque::with_capacity(MAX_BURN_DECALS),
            burn_cells: HashSet::new(),
            actor_probes: None,
            decal_time_sec: None,
            rebuilding: false,
            dirty: false,
            scorch_range: DrawRange::default(),
            burn_range: DrawRange::default(),
            mod_bullet_range: DrawRange::default(),
            alpha_bullet_range: DrawRange::default(),
            blood_range: DrawRange::default(),
            cpu_vertices: Vec::with_capacity(4096),
            cpu_indices: Vec::with_capacity(8192),
        }
    }

    /// Sets the map's 6-face actor light probes for shadowed blood lighting (P1-4).
    pub fn set_actor_probes(&mut self, probes: Option<&NativeActorProbes>) {
        self.actor_probes = probes.cloned();
    }

    /// Sets the round-relative decal clock (in seconds) driving blood drying/spread and burn fade.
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
        self.blood_ring.clear();
        self.scorch_ring.clear();
        self.burn_ring.clear();
        self.burn_cells.clear();
        self.scorch_range = DrawRange::default();
        self.burn_range = DrawRange::default();
        self.mod_bullet_range = DrawRange::default();
        self.alpha_bullet_range = DrawRange::default();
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

    /// Projects a triangle-clipped POM bullet-hole decal onto map geometry along
    /// `start_world -> end_world` matching `968dc392:worldDecals.ts::bulletMarks`.
    pub fn add_bullet_impact(
        &mut self,
        bvh: &WorldCollisionBvh,
        start_world: Vec3,
        end_world: Vec3,
        material_hint: Option<SurfaceMaterialKind>,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let delta = end_world - start_world;
        let len = delta.length();
        if len < 1e-3 {
            return None;
        }
        let dir = delta / len;
        let probe_start = end_world - dir * len.min(10.0);
        let probe_end = end_world + dir * 6.0;
        let hit = bvh.segment_cast(probe_start, probe_end)?;
        let mat = material_hint.unwrap_or(hit.material);
        if mat == SurfaceMaterialKind::Water {
            return None;
        }

        let j = hash_f32(seed ^ 0x55);
        let angle = hash_f32(seed) * std::f32::consts::TAU;
        let tangent = rotated_surface_tangent(hit.normal, angle);
        // Exact `968dc392:worldDecals.ts::DECAL_CONFIG.bulletSize`:
        // full width = (wood ? 5.6 : 3.5) + j * 1.8, full height = 3.1 + j * 1.6, opacity = 0.88.
        let base_w = if mat == SurfaceMaterialKind::Wood {
            5.6
        } else {
            3.5
        };
        let half_width = f32::midpoint(base_w, j * 1.8);
        let half_height = f32::midpoint(3.1, j * 1.6);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: mat.decal_slot(),
            opacity: 0.88,
            pom_or_wet: 1.0,
            variant: hash_f32(seed ^ 0xA5A5),
        };
        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            hit.point,
            hit.normal,
            tangent,
            half_width,
            half_height,
            false,
            [decal.slot, decal.opacity, decal.pom_or_wet, decal.variant],
            [0.0; 4],
            None,
        );
        if indices.is_empty() {
            return None;
        }
        push_ring(
            &mut self.bullet_ring,
            MAX_BULLET_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        if !self.rebuilding {
            self.dirty = true;
        }
        Some(decal)
    }

    /// Projects directional triangle-clipped normal-mapped blood splatters onto walls behind
    /// the hit target (or floor pools underneath when no wall is struck), matching
    /// `968dc392:worldDecals.ts::bloodMarks`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_blood_splatter(
        &mut self,
        bvh: &WorldCollisionBvh,
        hit_pos_world: Vec3,
        shot_dir_world: Vec3,
        damage: f32,
        headshot: bool,
        lethal: bool,
        seed: u32,
    ) -> usize {
        let birth = self.decal_time_sec.unwrap_or(0.0);
        self.add_blood_splatter_at_time(
            bvh,
            hit_pos_world,
            shot_dir_world,
            damage,
            headshot,
            lethal,
            birth,
            seed,
        )
    }

    /// Projects directional triangle-clipped blood splatters stamped with an explicit `birth_sec`
    /// for exact CS2 spread/drying animation and deterministic round rebuilds on replay seek.
    #[allow(clippy::too_many_arguments)]
    pub fn add_blood_splatter_at_time(
        &mut self,
        bvh: &WorldCollisionBvh,
        hit_pos_world: Vec3,
        shot_dir_world: Vec3,
        damage: f32,
        headshot: bool,
        lethal: bool,
        birth_sec: f32,
        seed: u32,
    ) -> usize {
        let dir = shot_dir_world.normalize_or_zero();
        let count = if lethal {
            (if headshot { 3 } else { 2 }) + usize::from(hash_f32(seed) >= 0.5)
        } else if headshot || damage >= 35.0 {
            2
        } else {
            1
        };

        let (cone_right, cone_up) = if dir.length_squared() > 0.5 {
            let mut r = dir.cross(Vec3::Y);
            if r.length_squared() < 1e-3 {
                r = Vec3::X;
            }
            let r = r.normalize();
            let u = r.cross(dir).normalize();
            (r, u)
        } else {
            (Vec3::X, Vec3::Z)
        };

        let azimuth_base = hash_f32(seed ^ 0x1A2B_3C4D);
        let mut rays = Vec::with_capacity(count);
        let mut hits: Vec<Option<SurfaceHit>> = Vec::with_capacity(count);
        for index in 0..count {
            let angle = (azimuth_base + index as f32 / count as f32) * std::f32::consts::TAU;
            let spread_deg = 4.0 + 6.0 * hash_f32(seed.wrapping_add((index as u32 + 1) * 0x9E37_79B9));
            let spread = spread_deg.to_radians().tan();
            let ray = if dir.length_squared() <= 0.5 {
                Vec3::NEG_Y
            } else if index == 0 {
                dir
            } else {
                (dir + cone_right * (angle.cos() * spread) + cone_up * (angle.sin() * spread))
                    .normalize()
            };
            rays.push(ray);
            let hit = if dir.length_squared() > 0.5 {
                bvh.raycast(hit_pos_world, ray, BLOOD_TRACE_DISTANCE)
                    .filter(|h| h.material != SurfaceMaterialKind::Water)
            } else {
                None
            };
            hits.push(hit);
        }

        let wall = hits
            .iter()
            .flatten()
            .copied()
            .find(|h| h.normal.y.abs() < WALL_NORMAL_Y_THRESHOLD);
        let floor = if wall.is_none() {
            hits.iter()
                .flatten()
                .copied()
                .find(|h| h.normal.y >= WALL_NORMAL_Y_THRESHOLD)
                .or_else(|| {
                    bvh.ground_below(hit_pos_world, 8.0, BLOOD_TRACE_DISTANCE)
                        .filter(|h| h.material != SurfaceMaterialKind::Water)
                })
        } else {
            None
        };

        let arterial = wall.is_some() && (lethal || headshot || damage >= 35.0);
        let mut added = 0usize;

        for (index, &ray) in rays.iter().enumerate() {
            let var_seed = seed.wrapping_add((index as u32).wrapping_mul(0x85EB_CA6B) ^ 0x4F1B_BCDC);
            let s = hash_f32(var_seed);
            let hit = hits[index];
            let receive = match hit {
                Some(h) if h.normal.y.abs() < WALL_NORMAL_Y_THRESHOLD => Some(h),
                _ => wall.or(floor),
            };
            let Some(receive) = receive else {
                continue;
            };

            let mut centre = receive.point;
            let dist = centre.distance(hit_pos_world);
            let travel = smoothstep(24.0, 100.0, dist);
            // Exact `worldDecals.ts::bloodMarks` sizing (drops `|| headshot` from lethal branch).
            let size = if lethal {
                36.0 + 28.0 * (0.25 * s + 0.75 * travel)
            } else {
                20.0 + 16.0 * (damage / 65.0).clamp(0.0, 1.0) * s
                    + if arterial { 14.0 } else { 0.0 }
            };

            let same_as_hit = hit.is_some_and(|h| (h.point - receive.point).length_squared() < 1e-4);
            if index > 0 && !same_as_hit {
                let mut offset = ray - dir;
                offset -= receive.normal * offset.dot(receive.normal);
                if offset.length_squared() < 1e-6 {
                    let a = s * std::f32::consts::TAU;
                    let fallback = Vec3::new(a.cos(), 0.0, a.sin());
                    offset = fallback - receive.normal * fallback.dot(receive.normal);
                }
                if offset.length_squared() > 1e-6 {
                    centre += offset.normalize() * (size * 0.22);
                }
            }

            let on_floor = floor.is_some();
            let angle = (s - 0.5) * if index == 0 { 0.8 } else { 2.0 } - std::f32::consts::FRAC_PI_2;
            let opacity = if lethal {
                if index == 0 {
                    0.96
                } else {
                    0.42 + 0.52 * travel
                }
            } else {
                0.76
            };
            let spray_size = if arterial {
                size * (1.0 + if index == 0 { 0.12 } else { 0.06 } * travel)
            } else {
                size
            };
            let full_w = spray_size * if on_floor { 0.62 } else { 0.82 };
            let full_h = spray_size * if on_floor { 0.76 } else { 1.0 };
            let mirror = hash_f32(var_seed ^ 0x5A5A) >= 0.5;

            if self.push_clipped_blood(
                bvh,
                centre,
                receive.normal,
                dir,
                angle,
                0.5 * full_w,
                0.5 * full_h,
                mirror,
                opacity,
                if arterial { 0.55 } else { 0.0 },
                birth_sec,
            ) {
                added += 1;
            }

            if !arterial {
                continue;
            }
            let turn = (s - 0.5) * 1.3;
            if (index == 0 || travel > 0.35)
                && self.push_clipped_blood(
                    bvh,
                    centre,
                    receive.normal,
                    dir,
                    angle + std::f32::consts::PI + turn,
                    0.5 * size * 0.92,
                    0.5 * size * 0.95,
                    true,
                    0.48 + 0.48 * travel,
                    1.0,
                    birth_sec,
                )
            {
                added += 1;
            }
            if index == 0 && lethal {
                let mut imprint_centre = centre;
                if headshot && travel < 0.35 {
                    let mut on_wall = hit_pos_world - centre;
                    on_wall -= receive.normal * on_wall.dot(receive.normal);
                    imprint_centre += on_wall * 0.72;
                }
                if self.push_clipped_blood(
                    bvh,
                    imprint_centre,
                    receive.normal,
                    dir,
                    angle - std::f32::consts::FRAC_PI_2 + turn,
                    0.5 * size * 0.89,
                    0.5 * size * 0.90,
                    false,
                    0.56 + 0.31 * travel,
                    1.0,
                    birth_sec,
                ) {
                    added += 1;
                }
            }
        }

        if added > 0 && !self.rebuilding {
            self.dirty = true;
        }
        added
    }

    #[allow(clippy::too_many_arguments)]
    fn push_clipped_blood(
        &mut self,
        bvh: &WorldCollisionBvh,
        centre: Vec3,
        normal: Vec3,
        direction: Vec3,
        angle: f32,
        half_width: f32,
        half_height: f32,
        mirror: bool,
        opacity: f32,
        density: f32,
        birth_sec: f32,
    ) -> bool {
        let tangent = blood_surface_tangent(normal, direction, angle);
        let bitangent = normal.cross(tangent).normalize_or_zero();
        if tangent.length_squared() < 0.25 || bitangent.length_squared() < 0.25 {
            return false;
        }
        let width = (half_width * 2.0).max(1e-3);
        let height = (half_height * 2.0).max(1e-3);
        let mirror_sign = if mirror { -1.0 } else { 1.0 };
        let proj_base = [-tangent.y / width, bitangent.y / height, 0.5, mirror_sign];

        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            centre,
            normal,
            tangent,
            half_width,
            half_height,
            mirror,
            [5.0, opacity, birth_sec, density],
            proj_base,
            self.actor_probes.as_ref(),
        );
        if indices.is_empty() {
            return false;
        }
        let decal = ProjectedDecal {
            center: centre + normal * DECAL_NORMAL_OFFSET,
            normal,
            tangent,
            half_width,
            half_height,
            slot: 5.0,
            opacity,
            pom_or_wet: birth_sec,
            variant: density,
        };
        push_ring(
            &mut self.blood_ring,
            MAX_BLOOD_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        true
    }

    /// Projects a triangle-clipped HE grenade explosion scorch mark onto nearby floor or wall
    /// geometry matching `968dc392:worldDecals.ts::DECAL_CONFIG.scorchSize`.
    pub fn add_he_scorch(
        &mut self,
        bvh: &WorldCollisionBvh,
        blast_pos_world: Vec3,
        radius: f32,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let hit = bvh
            .ground_below(blast_pos_world, 24.0, 128.0)
            .or_else(|| nearest_cardinal_hit(bvh, blast_pos_world, 96.0))?;
        if hit.material == SurfaceMaterialKind::Water {
            return None;
        }
        let j = hash_f32(seed ^ 0x33);
        // Exact `DECAL_CONFIG.scorchSize`: full `(58 + 18j) x (55 + 15j)`, opacity `0.65`.
        // Scale gently if caller passes a larger C4 blast radius (> 80).
        let blast_scale = if radius > 80.0 {
            (radius / 64.0).clamp(1.0, 1.5)
        } else {
            1.0
        };
        let half_width = f32::midpoint(58.0, 18.0 * j) * blast_scale;
        let half_height = f32::midpoint(55.0, 15.0 * j) * blast_scale;
        let tangent = rotated_surface_tangent(hit.normal, hash_f32(seed) * std::f32::consts::TAU);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: 3.0,
            opacity: 0.65,
            pom_or_wet: 0.0,
            variant: j,
        };
        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            hit.point,
            hit.normal,
            tangent,
            half_width,
            half_height,
            false,
            [decal.slot, decal.opacity, 0.0, decal.variant],
            [-1.0, 0.0, 0.0, 0.0],
            None,
        );
        if indices.is_empty() {
            return None;
        }
        push_ring(
            &mut self.scorch_ring,
            MAX_SCORCH_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        if !self.rebuilding {
            self.dirty = true;
        }
        Some(decal)
    }

    /// Projects a triangle-clipped per-cell Molotov/Incendiary burn mark snapped to CS2's 15u
    /// grid (`half = 0.5*(37+14j) x 0.5*(38+12j)`, opacity `0.36`, 34s fade after extinguish).
    pub fn add_molotov_burn_cell(
        &mut self,
        bvh: &WorldCollisionBvh,
        pos_world: Vec3,
        _birth_sec: f32,
        extinguished_sec: Option<f32>,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let cell_key = (
            (pos_world.x / INFERNO_CELL_SIZE).round() as i32,
            (pos_world.y / INFERNO_CELL_SIZE).round() as i32,
            (pos_world.z / INFERNO_CELL_SIZE).round() as i32,
        );
        if !self.burn_cells.insert(cell_key) {
            return None;
        }

        let hit = bvh.ground_below(pos_world, 16.0, 72.0)?;
        if hit.material == SurfaceMaterialKind::Water {
            return None;
        }
        let j = hash_f32(seed ^ 0x44);
        let half_width = f32::midpoint(37.0, 14.0 * j);
        let half_height = f32::midpoint(38.0, 12.0 * j);
        let tangent = rotated_surface_tangent(hit.normal, hash_f32(seed) * std::f32::consts::TAU);
        let ext_sec = extinguished_sec.unwrap_or(-1.0);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: 4.0,
            opacity: 0.36,
            pom_or_wet: 0.0,
            variant: j,
        };
        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            hit.point,
            hit.normal,
            tangent,
            half_width,
            half_height,
            false,
            [decal.slot, decal.opacity, 0.0, decal.variant],
            [ext_sec, INFERNO_FADE_SECONDS, 0.0, 0.0],
            None,
        );
        if indices.is_empty() {
            return None;
        }
        push_ring(
            &mut self.burn_ring,
            MAX_BURN_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        if !self.rebuilding {
            self.dirty = true;
        }
        Some(decal)
    }

    /// Projects a molotov / incendiary char burn decal onto the floor surface.
    pub fn add_molotov_scorch(
        &mut self,
        bvh: &WorldCollisionBvh,
        pos_world: Vec3,
        _radius: f32,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let now = self.decal_time_sec.unwrap_or(0.0);
        self.add_molotov_burn_cell(bvh, pos_world, now, Some(now + 7.0), seed)
    }

    /// Uploads modified triangle-clipped decal meshes grouped in CS2 blend order and updates
    /// per-frame uniforms.
    pub fn prepare(&mut self, queue: &wgpu::Queue, params: &DecalRenderParams) {
        let decal_time = self.decal_time_sec.unwrap_or(params.time_sec);
        let u = DecalFrameUniforms {
            view_proj: params.view_proj.to_cols_array_2d(),
            eye_pos: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.pom_strength.clamp(0.0, 1.0),
            ],
            sun_dir: [
                params.sun_dir.x,
                params.sun_dir.y,
                params.sun_dir.z,
                decal_time,
            ],
            sun_color: [
                params.sun_color.x,
                params.sun_color.y,
                params.sun_color.z,
                if self.has_blood_normal { 1.0 } else { 0.0 },
            ],
            sky_color: [params.sky_color.x, params.sky_color.y, params.sky_color.z, 0.0],
            ground_color: [
                params.ground_color.x,
                params.ground_color.y,
                params.ground_color.z,
                0.0,
            ],
            clip_plane: params.clip_plane,
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&u));

        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.cpu_vertices.clear();
        self.cpu_indices.clear();

        // Pack in exact CS2 render order:
        // 1) HE scorches (2x modulate)
        // 2) Molotov per-cell burns (2x modulate)
        // 3) Modulated concrete/wood/dirt bullets (multiply)
        // 4) Alpha-blended metal/glass bullets (alpha)
        // 5) Blood splatters (alpha)
        self.scorch_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.scorch_ring.iter(),
        );
        self.burn_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.burn_ring.iter(),
        );
        self.mod_bullet_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.bullet_ring
                .iter()
                .filter(|e| is_modulated_bullet_slot(e.decal.slot)),
        );
        self.alpha_bullet_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.bullet_ring
                .iter()
                .filter(|e| !is_modulated_bullet_slot(e.decal.slot)),
        );
        self.blood_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.blood_ring.iter(),
        );

        if !self.cpu_vertices.is_empty() && !self.cpu_indices.is_empty() {
            queue.write_buffer(
                &self.vertex_buf,
                0,
                bytemuck::cast_slice(&self.cpu_vertices),
            );
            queue.write_buffer(&self.index_buf, 0, bytemuck::cast_slice(&self.cpu_indices));
        }
    }

    /// Draws all active persistent world decals in authentic CS2 blend order:
    /// `scorch -> burn -> modulated bullets -> bullets -> blood`.
    pub fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let total = self.scorch_range.count
            + self.burn_range.count
            + self.mod_bullet_range.count
            + self.alpha_bullet_range.count
            + self.blood_range.count;
        if total == 0 {
            return;
        }
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);

        if self.scorch_range.count > 0 || self.burn_range.count > 0 {
            pass.set_pipeline(&self.pipeline_scorch_modulate2x);
            if self.scorch_range.count > 0 {
                pass.draw_indexed(
                    self.scorch_range.start..(self.scorch_range.start + self.scorch_range.count),
                    0,
                    0..1,
                );
            }
            if self.burn_range.count > 0 {
                pass.draw_indexed(
                    self.burn_range.start..(self.burn_range.start + self.burn_range.count),
                    0,
                    0..1,
                );
            }
        }

        if self.mod_bullet_range.count > 0 {
            pass.set_pipeline(&self.pipeline_bullet_multiply);
            pass.draw_indexed(
                self.mod_bullet_range.start
                    ..(self.mod_bullet_range.start + self.mod_bullet_range.count),
                0,
                0..1,
            );
        }

        if self.alpha_bullet_range.count > 0 || self.blood_range.count > 0 {
            pass.set_pipeline(&self.pipeline_alpha);
            if self.alpha_bullet_range.count > 0 {
                pass.draw_indexed(
                    self.alpha_bullet_range.start
                        ..(self.alpha_bullet_range.start + self.alpha_bullet_range.count),
                    0,
                    0..1,
                );
            }
            if self.blood_range.count > 0 {
                pass.draw_indexed(
                    self.blood_range.start..(self.blood_range.start + self.blood_range.count),
                    0,
                    0..1,
                );
            }
        }
    }
}

fn is_modulated_bullet_slot(slot: f32) -> bool {
    let s = (slot + 0.5) as u32;
    s == 0 || s == 1 || s == 7
}

fn append_ring_entries<'a>(
    verts: &mut Vec<DecalVertex>,
    indices: &mut Vec<u32>,
    entries: impl Iterator<Item = &'a ClippedDecalEntry>,
) -> DrawRange {
    let start = indices.len() as u32;
    for entry in entries {
        if verts.len() + entry.vertices.len() > MAX_DECAL_VERTICES
            || indices.len() + entry.indices.len() > MAX_DECAL_INDICES
        {
            break;
        }
        let base = verts.len() as u32;
        verts.extend_from_slice(&entry.vertices);
        for &idx in &entry.indices {
            indices.push(base + idx);
        }
    }
    let count = indices.len() as u32 - start;
    DrawRange { start, count }
}

fn push_ring<T>(ring: &mut VecDeque<T>, capacity: usize, item: T) {
    if ring.len() >= capacity {
        ring.pop_front();
    }
    ring.push_back(item);
}

/// Evaluates the exact CS2 blood coverage threshold & aging/spread/drying curve matching
/// `968dc392:worldDecals.ts::createBloodDecalMaterial` and `shaders/decals.wgsl`.
#[must_use]
pub fn eval_blood_coverage(alpha: f32, age_sec: f32, opacity: f32, radial_uv_dist: f32) -> f32 {
    let a = alpha.clamp(0.0, 1.0);
    if a < 1.0 / 255.0 {
        return 0.0;
    }
    let age = age_sec.max(0.0);
    let aging = age < 10.0 || opacity < 0.98;
    if !aging {
        let steady = ((a - 0.86) * 6.25).clamp(0.0, 1.0);
        return steady * steady;
    }
    let spread = (age * (25.0 / 3.0) + (a.powf(0.2) - 1.0) * 24.0 - radial_uv_dist * 2.0)
        .clamp(0.0, 1.0);
    let dry_t = ((age - 2.0) * 0.125 - a + 1.0).clamp(0.0, 1.0);
    let dry_val = smoothstep(0.0, 1.0, dry_t) * (1.0 + (1.0 - opacity.clamp(0.0, 1.0)) * 0.2);
    let wet_lo = ((a - 1.0 + spread) / (spread + 0.01)).clamp(0.0, 1.0);
    let wet = wet_lo + (a - wet_lo) * spread;
    let cov_base = ((wet - (dry_val * 0.86).clamp(0.0, 1.0))
        / (1.01 - (dry_val * 0.85).clamp(0.0, 1.0)))
    .clamp(0.0, 1.0);
    cov_base * cov_base
}

/// Clips a convex polygon in decal-local `(x, y, z)` space against one axis-aligned half-space
/// `sign * (p[axis] - limit) >= 0`, matching `968dc392:worldDecals.ts::clipBloodPolygon`.
fn clip_decal_polygon(polygon: &[Vec3], axis: usize, limit: f32, sign: f32) -> Vec<Vec3> {
    if polygon.is_empty() {
        return Vec::new();
    }
    let mut clipped = Vec::with_capacity(polygon.len() + 2);
    let mut previous = *polygon.last().expect("non-empty polygon");
    for &point in polygon {
        let before = sign * (previous[axis] - limit);
        let after = sign * (point[axis] - limit);
        if (before < 0.0) != (after < 0.0) {
            let t = before / (before - after);
            clipped.push(previous.lerp(point, t));
        }
        if after >= 0.0 {
            clipped.push(point);
        }
        previous = point;
    }
    clipped
}

/// Clips a decal box `(centre, normal, tangent, half_width, half_height, ±1.0 depth)` against
/// coplanar receiver triangles (`dot(face_n, normal) >= 0.94`) in `bvh`, emitting clipped world
/// vertices offset by `normal * 0.14`.
#[allow(clippy::too_many_arguments)]
fn clip_decal_to_bvh(
    bvh: &WorldCollisionBvh,
    centre: Vec3,
    normal: Vec3,
    tangent: Vec3,
    half_width: f32,
    half_height: f32,
    mirror: bool,
    params: [f32; 4],
    proj_base: [f32; 4],
    actor_probes: Option<&NativeActorProbes>,
) -> (Vec<DecalVertex>, Vec<u32>) {
    let unit_n = normal.normalize_or_zero();
    let unit_t = (tangent - unit_n * tangent.dot(unit_n)).normalize_or_zero();
    let unit_b = unit_n.cross(unit_t).normalize_or_zero();
    if unit_t.length_squared() < 0.25 || unit_b.length_squared() < 0.25 {
        return (Vec::new(), Vec::new());
    }

    let width = (half_width * 2.0).max(1e-3);
    let height = (half_height * 2.0).max(1e-3);
    let extent = Vec3::new(
        unit_t.x.abs() * half_width + unit_b.x.abs() * half_height + DECAL_RECEIVER_DEPTH,
        unit_t.y.abs() * half_width + unit_b.y.abs() * half_height + DECAL_RECEIVER_DEPTH,
        unit_t.z.abs() * half_width + unit_b.z.abs() * half_height + DECAL_RECEIVER_DEPTH,
    );
    let bmin = centre - extent;
    let bmax = centre + extent;

    let mut verts = Vec::new();
    let mut indices = Vec::new();

    let to_local = |p: Vec3| -> Vec3 {
        let rel = p - centre;
        Vec3::new(rel.dot(unit_t), rel.dot(unit_b), rel.dot(unit_n))
    };

    let mut push_vert = |local: Vec3| -> u32 {
        let world_pos = centre
            + unit_t * local.x
            + unit_b * local.y
            + unit_n * (local.z + DECAL_NORMAL_OFFSET);
        let uv_u = 0.5 + (if mirror { -local.x } else { local.x }) / width;
        // Top of texture is v = 0 (+bitangent), bottom is v = 1 (-bitangent).
        let uv_v = 0.5 - local.y / height;
        let mut proj_aux = proj_base;
        if (params[0] + 0.5) as u32 == 5 {
            proj_aux[2] = 0.5 + local.z / 10.0;
        }
        let probe_light = if (params[0] + 0.5) as u32 == 5 {
            actor_probes.map_or([-1.0; 4], |probes| {
                sample_actor_probes_directional(probes, world_pos, unit_n)
            })
        } else {
            [-1.0; 4]
        };
        let idx = verts.len() as u32;
        verts.push(DecalVertex {
            pos: world_pos.to_array(),
            normal: unit_n.to_array(),
            tangent: unit_t.to_array(),
            uv: [uv_u, uv_v],
            params,
            proj_aux,
            probe_light,
        });
        idx
    };

    bvh.visit_triangles(bmin, bmax, |tri| {
        let alignment = tri.normal.dot(unit_n);
        if alignment < TRIANGLE_NORMAL_DOT_MIN
            && (!tri.two_sided || alignment > -TRIANGLE_NORMAL_DOT_MIN)
        {
            return;
        }
        let mut poly = if alignment > 0.0 {
            vec![to_local(tri.a), to_local(tri.b), to_local(tri.c)]
        } else {
            vec![to_local(tri.a), to_local(tri.c), to_local(tri.b)]
        };
        poly = clip_decal_polygon(&poly, 2, -DECAL_RECEIVER_DEPTH, 1.0);
        poly = clip_decal_polygon(&poly, 2, DECAL_RECEIVER_DEPTH, -1.0);
        poly = clip_decal_polygon(&poly, 0, -half_width, 1.0);
        poly = clip_decal_polygon(&poly, 0, half_width, -1.0);
        poly = clip_decal_polygon(&poly, 1, -half_height, 1.0);
        poly = clip_decal_polygon(&poly, 1, half_height, -1.0);
        if poly.len() < 3 {
            return;
        }
        let v0 = push_vert(poly[0]);
        let mut prev = push_vert(poly[1]);
        for &p in &poly[2..] {
            let cur = push_vert(p);
            indices.extend_from_slice(&[v0, prev, cur]);
            prev = cur;
        }
    });

    (verts, indices)
}

/// Evaluates 6-face HDR irradiance and sun visibility from [`NativeActorProbes`] at a world-space
/// point & normal, matching `968dc392:worldDecals.ts::evaluateBloodDirectionalProbe`.
#[must_use]
pub fn sample_actor_probes_directional(
    probes: &NativeActorProbes,
    world_pos: Vec3,
    world_normal: Vec3,
) -> [f32; 4] {
    // Convert renderer Y-up `(x, y, z)` back to Source Z-up `(x, -z, y)`.
    let src = [world_pos.x, -world_pos.z, world_pos.y];
    let unit_n = world_normal.normalize_or_zero();
    let src_n = [unit_n.x, -unit_n.z, unit_n.y];

    if !probes.volumes.is_empty() {
        let mut selected = 0usize;
        let mut best_uv = [0.0f32; 3];
        let mut nearest_sq = f32::INFINITY;

        for (i, vol) in probes.volumes.iter().enumerate() {
            let mut q = [0.0f32; 3];
            let mut dist_sq = 0.0f32;
            let dx = src[0] - vol.origin[0];
            let dy = src[1] - vol.origin[1];
            let dz = src[2] - vol.origin[2];
            for (axis, q_axis) in q.iter_mut().enumerate() {
                let extent = ((vol.maxs[axis] - vol.mins[axis]) * vol.scales[axis]).max(1e-4);
                let row = vol.rows[axis];
                let local = (row[0] * dx + row[1] * dy + row[2] * dz
                    - vol.mins[axis] * vol.scales[axis])
                    / extent;
                *q_axis = local;
                let out = (-local).max(local - 1.0).max(0.0) * extent;
                dist_sq += out * out;
            }
            if dist_sq == 0.0 {
                selected = i;
                best_uv = q;
                break;
            }
            if dist_sq < nearest_sq {
                nearest_sq = dist_sq;
                selected = i;
                best_uv = q;
            }
        }

        let vol = &probes.volumes[selected];
        let [nx, ny, nz] = vol.dimensions;
        if nx > 0 && ny > 0 && nz > 0 {
            let nx_u = nx as usize;
            let ny_u = ny as usize;
            let nz_u = nz as usize;
            let tx = (best_uv[0] * nx as f32 - 0.5).clamp(0.0, (nx - 1) as f32);
            let ty = (best_uv[1] * ny as f32 - 0.5).clamp(0.0, (ny - 1) as f32);
            let tz = (best_uv[2] * nz as f32 - 0.5).clamp(0.0, (nz - 1) as f32);
            let x0 = tx.floor() as usize;
            let y0 = ty.floor() as usize;
            let z0 = tz.floor() as usize;
            let x1 = (x0 + 1).min(nx_u - 1);
            let y1 = (y0 + 1).min(ny_u - 1);
            let z1 = (z0 + 1).min(nz_u - 1);
            let fx = tx - x0 as f32;
            let fy = ty - y0 as f32;
            let fz = tz - z0 as f32;

            let face_x = if src_n[0] < 0.0 { 3usize } else { 0 };
            let face_y = if src_n[1] < 0.0 { 4usize } else { 1 };
            let face_z = if src_n[2] < 0.0 { 5usize } else { 2 };
            let wx_n = src_n[0] * src_n[0];
            let wy_n = src_n[1] * src_n[1];
            let wz_n = src_n[2] * src_n[2];

            let mut irr_r = 0.0f32;
            let mut irr_g = 0.0f32;
            let mut irr_b = 0.0f32;
            let mut vis = 0.0f32;

            for corner in 0..8usize {
                let weight = (if corner & 1 != 0 { fx } else { 1.0 - fx })
                    * (if corner & 2 != 0 { fy } else { 1.0 - fy })
                    * (if corner & 4 != 0 { fz } else { 1.0 - fz });
                if weight <= 0.0 {
                    continue;
                }
                let cx = if corner & 1 != 0 { x1 } else { x0 };
                let cy = if corner & 2 != 0 { y1 } else { y0 };
                let cz = if corner & 4 != 0 { z1 } else { z0 };
                let idx = cx + nx_u * (cy + ny_u * cz);
                let base_word = idx * 6;
                if base_word + 5 < vol.irradiance_rgb9e5.len() {
                    let c0 = unpack_rgb9e5(vol.irradiance_rgb9e5[base_word + face_x]);
                    let c1 = unpack_rgb9e5(vol.irradiance_rgb9e5[base_word + face_y]);
                    let c2 = unpack_rgb9e5(vol.irradiance_rgb9e5[base_word + face_z]);
                    irr_r += (c0[0] * wx_n + c1[0] * wy_n + c2[0] * wz_n) * weight;
                    irr_g += (c0[1] * wx_n + c1[1] * wy_n + c2[1] * wz_n) * weight;
                    irr_b += (c0[2] * wx_n + c1[2] * wy_n + c2[2] * wz_n) * weight;
                }
                if vol.sun.len() > 1 && idx < vol.sun.len() {
                    vis += weight * f32::from(vol.sun[idx]) / 255.0;
                }
            }
            let sun_vis = if vol.sun.len() == 1 {
                f32::from(vol.sun[0]) / 255.0
            } else if vol.sun.is_empty() {
                1.0
            } else {
                vis
            };
            return [irr_r, irr_g, irr_b, sun_vis.clamp(0.0, 1.0)];
        }
    }

    if let Some(grid) = &probes.grid {
        let [nx, ny, nz] = grid.dimensions;
        if nx > 0 && ny > 0 && nz > 0 && grid.step > 1e-4 {
            let gx = ((src[0] - grid.origin[0]) / grid.step).clamp(0.0, (nx - 1) as f32);
            let gy = ((src[1] - grid.origin[1]) / grid.step).clamp(0.0, (ny - 1) as f32);
            let gz = ((src[2] - grid.origin[2]) / grid.step).clamp(0.0, (nz - 1) as f32);
            let ix = gx.round() as usize;
            let iy = gy.round() as usize;
            let iz = gz.round() as usize;
            let idx = ix + nx as usize * (iy + ny as usize * iz);
            if let Some(&px) = grid.data.get(idx) {
                let pr = f32::from(px[0]) / 255.0;
                let pg = f32::from(px[1]) / 255.0;
                let pb = f32::from(px[2]) / 255.0;
                let pa = f32::from(px[3]) / 255.0;
                return [pr * pr * 4.0, pg * pg * 4.0, pb * pb * 4.0, pa];
            }
        }
    }

    [0.5, 0.5, 0.5, 1.0]
}

#[inline]
fn unpack_rgb9e5(word: u32) -> [f32; 3] {
    let exp = ((word >> 27) as i32) - 24;
    let scale = 2.0f32.powi(exp);
    [
        (word & 0x1ff) as f32 * scale,
        ((word >> 9) & 0x1ff) as f32 * scale,
        ((word >> 18) & 0x1ff) as f32 * scale,
    ]
}

fn blood_surface_tangent(normal: Vec3, direction: Vec3, angle: f32) -> Vec3 {
    let n = normal.normalize_or_zero();
    let mut t = direction - n * direction.dot(n);
    if t.length_squared() < 0.01 {
        t = Vec3::NEG_Y - n * Vec3::NEG_Y.dot(n);
    }
    if t.length_squared() < 0.01 {
        t = Vec3::X - n * Vec3::X.dot(n);
    }
    let t = t.normalize_or_zero();
    let b = n.cross(t).normalize_or_zero();
    (t * angle.cos() + b * angle.sin()).normalize_or_zero()
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn nearest_cardinal_hit(bvh: &WorldCollisionBvh, origin: Vec3, radius: f32) -> Option<SurfaceHit> {
    let dirs = [
        Vec3::NEG_Y,
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Z,
        Vec3::NEG_Z,
        Vec3::Y,
    ];
    let mut best: Option<SurfaceHit> = None;
    for dir in dirs {
        if let Some(hit) = bvh.raycast(origin, dir, radius)
            && best.is_none_or(|b| hit.t < b.t)
        {
            best = Some(hit);
        }
    }
    best
}

fn orthonormal_basis(n: Vec3) -> (Vec3, Vec3) {
    let up = if n.y.abs() < 0.92 { Vec3::Y } else { Vec3::X };
    let t = up.cross(n).normalize_or_zero();
    let b = n.cross(t).normalize_or_zero();
    (t, b)
}

fn rotated_surface_tangent(normal: Vec3, angle_rad: f32) -> Vec3 {
    let (t, b) = orthonormal_basis(normal);
    (t * angle_rad.cos() + b * angle_rad.sin()).normalize_or_zero()
}

fn hash_f32(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[derive(Clone, Copy)]
enum FallbackDecalTex {
    ModulateBullet,
    AlphaBullet,
    ModulateScorch,
    BloodAlbedo,
}

fn make_radial_rgba(edge: u32, rgb: [u8; 3], max_a: u8) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let a = ((1.0 - r).clamp(0.0, 1.0) * f32::from(max_a)).round() as u8;
            data.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    }
    data
}

/// Procedural blood fallback using `1.0 - r.sqrt()` alpha profile (P1-5) so CS2's 0.86 coverage
/// threshold never paints a solid red blob.
fn make_blood_fallback_rgba(edge: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let a = ((1.0 - r.sqrt()).clamp(0.0, 1.0) * 255.0).round() as u8;
            data.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    }
    data
}

/// Linear neutral-gray (128) bullet crater fallback for multiply (`Dst * Src`) decals.
fn make_modulate_bullet_rgba(edge: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let hole = (1.0 - smoothstep(0.10, 0.72, r)).clamp(0.0, 1.0);
            let v = (128.0 * (1.0 - hole * 0.82)).round().clamp(0.0, 128.0) as u8;
            data.extend_from_slice(&[v, v, v, 255]);
        }
    }
    data
}

/// Neutral-gray (128) radial scorch fallback for 2x modulate (`Dst * Src + Src * Dst`) decals.
fn make_modulate_scorch_rgba(edge: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let a = ((1.0 - smoothstep(0.15, 0.95, r)) * 230.0).round() as u8;
            data.extend_from_slice(&[38, 34, 30, a]);
        }
    }
    data
}

fn upload_rgba_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    w: u32,
    h: u32,
    rgba: &[u8],
    srgb: bool,
) -> wgpu::TextureView {
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("decal-rgba-tex"),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w.max(1) * 4),
            rows_per_image: Some(h.max(1)),
        },
        wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

pub(crate) fn upload_native_texture_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    let (format, block_dim, bytes_per_block) = match tex_desc.encoding {
        Encoding::Rgba8 => (
            if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            1u32,
            4u32,
        ),
        Encoding::R8 => (wgpu::TextureFormat::R8Unorm, 1, 1),
        Encoding::Bc1 if has_bc => (
            if srgb {
                wgpu::TextureFormat::Bc1RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc1RgbaUnorm
            },
            4,
            8,
        ),
        Encoding::Bc3 if has_bc => (
            if srgb {
                wgpu::TextureFormat::Bc3RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc3RgbaUnorm
            },
            4,
            16,
        ),
        Encoding::Bc5 if has_bc => (wgpu::TextureFormat::Bc5RgUnorm, 4, 16),
        Encoding::Bc6h if has_bc => (wgpu::TextureFormat::Bc6hRgbUfloat, 4, 16),
        Encoding::Bc7 if has_bc => (
            if srgb {
                wgpu::TextureFormat::Bc7RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc7RgbaUnorm
            },
            4,
            16,
        ),
        _ => return None,
    };

    let top = tex_desc.mips.first()?;
    if top.width == 0 || top.height == 0 {
        return None;
    }
    let width = if block_dim > 1 {
        top.width.max(4)
    } else {
        top.width
    };
    let height = if block_dim > 1 {
        top.height.max(4)
    } else {
        top.height
    };
    if block_dim > 1 && (!width.is_multiple_of(block_dim) || !height.is_multiple_of(block_dim)) {
        return None;
    }

    let blocks_w = width.div_ceil(block_dim);
    let blocks_h = height.div_ceil(block_dim);
    let expected = (blocks_w * blocks_h * bytes_per_block) as usize;
    if top.data.len() < expected {
        return None;
    }

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("native-utility-tex-2d"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &top.data[..expected],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(blocks_w * bytes_per_block),
            rows_per_image: Some(blocks_h),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    Some(tex.create_view(&wgpu::TextureViewDescriptor::default()))
}

fn upload_decal_tex(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
    fallback_kind: FallbackDecalTex,
) -> wgpu::TextureView {
    upload_native_texture_2d(device, queue, tex_desc, srgb, has_bc).unwrap_or_else(|| {
        let (fallback, fb_srgb) = match fallback_kind {
            FallbackDecalTex::ModulateBullet => (make_modulate_bullet_rgba(16), false),
            FallbackDecalTex::AlphaBullet => (make_radial_rgba(16, [58, 60, 64], 225), true),
            FallbackDecalTex::ModulateScorch => (make_modulate_scorch_rgba(16), true),
            FallbackDecalTex::BloodAlbedo => (make_blood_fallback_rgba(16, [110, 12, 10]), true),
        };
        upload_rgba_2d(device, queue, 16, 16, &fallback, fb_srgb)
    })
}

fn tex_2d_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_room_bvh() -> WorldCollisionBvh {
        // Floor at y = 0 and a back wall at z = -100 facing +Z.
        let tris = vec![
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -200.0),
                Vec3::new(-200.0, 0.0, 200.0),
                Vec3::new(200.0, 0.0, 200.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -200.0),
                Vec3::new(200.0, 0.0, 200.0),
                Vec3::new(200.0, 0.0, -200.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -100.0),
                Vec3::new(200.0, 0.0, -100.0),
                Vec3::new(200.0, 150.0, -100.0),
                false,
                SurfaceMaterialKind::Metal,
            ),
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -100.0),
                Vec3::new(200.0, 150.0, -100.0),
                Vec3::new(-200.0, 150.0, -100.0),
                false,
                SurfaceMaterialKind::Metal,
            ),
        ];
        WorldCollisionBvh::from_triangles(tris)
    }

    #[test]
    fn bvh_raycast_and_decal_ring_buffers_project_and_render_on_vulkan() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let bvh = sample_room_bvh();
        assert_eq!(bvh.triangle_count(), 4);

        // Raycast toward metal wall at z = -100.
        let wall_hit = bvh
            .raycast(Vec3::new(0.0, 50.0, 20.0), Vec3::NEG_Z, 200.0)
            .expect("hit metal wall");
        assert!((wall_hit.point.z + 100.0).abs() < 1e-3);
        assert!(wall_hit.normal.z > 0.99);
        assert_eq!(wall_hit.material, SurfaceMaterialKind::Metal);

        let mut decals = WorldDecalSystem::new_procedural(&gpu, 1);

        // Project bullet hole onto metal wall.
        let bullet = decals
            .add_bullet_impact(
                &bvh,
                Vec3::new(0.0, 50.0, 20.0),
                Vec3::new(0.0, 50.0, -100.0),
                None,
                7,
            )
            .expect("projected bullet hole");
        assert!(bullet.normal.z > 0.99);

        // Project lethal headshot blood splatter onto wall + floor.
        let blood_count = decals.add_blood_splatter(
            &bvh,
            Vec3::new(0.0, 56.0, -70.0),
            Vec3::NEG_Z,
            100.0,
            true,
            true,
            11,
        );
        assert!(blood_count >= 2, "expected wall + floor blood decals, got {blood_count}");

        // Project HE scorch onto concrete floor.
        let scorch = decals
            .add_he_scorch(&bvh, Vec3::new(10.0, 12.0, 0.0), 48.0, 19)
            .expect("projected HE scorch");
        assert!(scorch.normal.y > 0.99);

        // Verify bounded ring buffer cap for bullet holes (256).
        for i in 0..300u32 {
            decals.add_bullet_impact(
                &bvh,
                Vec3::new(0.0, 50.0, 20.0),
                Vec3::new((i % 20) as f32, 50.0, -100.0),
                None,
                i,
            );
        }
        assert_eq!(decals.counts().0, MAX_BULLET_DECALS);

        // Render decals onto headless Vulkan HDR + depth target.
        let (w, h) = (128u32, 128u32);
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-decals-hdr"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-decals-depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let view = crate::camera::look_at_rh(Vec3::new(0.0, 60.0, 80.0), Vec3::new(0.0, 40.0, -100.0), Vec3::Y);
        let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 2.0, 2000.0);
        decals.prepare(
            &gpu.queue,
            &DecalRenderParams {
                view_proj: proj * view,
                eye_pos: Vec3::new(0.0, 60.0, 80.0),
                sun_dir: Vec3::new(0.3, 0.85, 0.4).normalize(),
                sun_color: Vec3::splat(1.8),
                sky_color: Vec3::new(0.4, 0.55, 0.8),
                ground_color: Vec3::new(0.2, 0.18, 0.16),
                clip_plane: [0.0, -1.0, 0.0, 1e9],
                pom_strength: 1.0,
                time_sec: 1.0,
            },
        );

        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-decals-enc"),
        });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-decals-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            decals.render(&mut pass);
        }
        gpu.queue.submit(Some(enc.finish()));
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());

        // Round reset clears all categories cleanly.
        decals.reset_round();
        assert_eq!(decals.counts(), (0, 0, 0));
    }

    #[test]
    fn bvh_triangle_decal_clipping_never_overhangs_stair_risers() {
        // Construct a 2-step Inferno-like staircase:
        // - Upper tread: y = 16, x in [-20, 20], z in [-20, 0] (normal +Y)
        // - Vertical riser: z = 0, x in [-20, 20], y in [0, 16] (normal +Z)
        // - Lower tread: y = 0, x in [-20, 20], z in [0, 20] (normal +Y)
        let tris = vec![
            // Upper tread (+Y)
            CollisionTriangle::new(
                Vec3::new(-20.0, 16.0, -20.0),
                Vec3::new(-20.0, 16.0, 0.0),
                Vec3::new(20.0, 16.0, 0.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-20.0, 16.0, -20.0),
                Vec3::new(20.0, 16.0, 0.0),
                Vec3::new(20.0, 16.0, -20.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            // Vertical riser (+Z)
            CollisionTriangle::new(
                Vec3::new(-20.0, 0.0, 0.0),
                Vec3::new(20.0, 0.0, 0.0),
                Vec3::new(20.0, 16.0, 0.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-20.0, 0.0, 0.0),
                Vec3::new(20.0, 16.0, 0.0),
                Vec3::new(-20.0, 16.0, 0.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            // Lower tread (+Y)
            CollisionTriangle::new(
                Vec3::new(-20.0, 0.0, 0.0),
                Vec3::new(-20.0, 0.0, 20.0),
                Vec3::new(20.0, 0.0, 20.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-20.0, 0.0, 0.0),
                Vec3::new(20.0, 0.0, 20.0),
                Vec3::new(20.0, 0.0, 0.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
        ];
        let bvh = WorldCollisionBvh::from_triangles(tris);

        // Verify visit_triangles finds triangles overlapping the query AABB.
        let mut visited = 0usize;
        bvh.visit_triangles(
            Vec3::new(-10.0, 15.0, -15.0),
            Vec3::new(10.0, 17.0, 1.0),
            |_| visited += 1,
        );
        assert!(visited >= 2, "expected upper tread triangles to be visited, got {visited}");

        // Project a large 60x60 blood decal right near the edge of the upper stair tread (z = -5).
        // Without triangle clipping it would overhang z = 0..+25 over the drop; with clipping every
        // vertex MUST stay within x in [-20, 20], z in [-20, 0], and y == 16.14 (NORMAL_OFFSET).
        let (verts, indices) = clip_decal_to_bvh(
            &bvh,
            Vec3::new(0.0, 16.0, -5.0),
            Vec3::Y,
            Vec3::X,
            30.0,
            30.0,
            false,
            [5.0, 0.96, 1.0, 0.55],
            [0.0, 0.0, 0.5, 1.0],
            None,
        );
        assert!(!indices.is_empty(), "clipped upper tread should emit triangles");
        for v in &verts {
            assert!(
                (v.pos[1] - (16.0 + DECAL_NORMAL_OFFSET)).abs() < 1e-3,
                "vertex dropped off upper step: {:?}",
                v.pos
            );
            assert!(
                v.pos[2] <= 1e-3 && v.pos[2] >= -20.0 - 1e-3,
                "blood vertex overhung stair riser past z=0: {:?}",
                v.pos
            );
            assert!(
                v.pos[0] >= -20.0 - 1e-3 && v.pos[0] <= 20.0 + 1e-3,
                "blood vertex exceeded step width: {:?}",
                v.pos
            );
        }
    }

    #[test]
    fn blood_coverage_threshold_aging_and_decal_sizing_match_baseline() {
        // Steady-state (> 10s, opacity >= 0.98): alpha <= 0.86 must produce 0 coverage; 1.0 -> 1.0.
        assert_eq!(eval_blood_coverage(0.50, 15.0, 0.99, 0.0), 0.0);
        assert_eq!(eval_blood_coverage(0.86, 15.0, 0.99, 0.0), 0.0);
        let mid = eval_blood_coverage(0.94, 15.0, 0.99, 0.0);
        assert!((mid - 0.25).abs() < 1e-4, "expected (0.08*6.25)^2 = 0.25, got {mid}");
        // At alpha = 1.0: ((1.0 - 0.86) * 6.25)^2 = 0.875^2 = 0.765625.
        let peak = eval_blood_coverage(1.0, 15.0, 0.99, 0.0);
        assert!(
            (peak - 0.875_f32.powi(2)).abs() < 1e-4,
            "expected 0.875^2 = 0.765625, got {peak}"
        );

        // Fresh aging blood (< 0.15s) grows from the center (radial_dist = 0) before the outer rim.
        let center_early = eval_blood_coverage(0.92, 0.08, 0.96, 0.0);
        let rim_early = eval_blood_coverage(0.92, 0.08, 0.96, 0.45);
        assert!(
            center_early > rim_early,
            "fresh blood should spread outward from center: center={center_early} rim={rim_early}"
        );

        // Procedural blood fallback uses `1 - sqrt(r)` so outer pixels stay well below 0.86.
        let fb = make_blood_fallback_rgba(32, [110, 12, 10]);
        let corner_alpha = f32::from(fb[3]) / 255.0;
        assert!(corner_alpha < 0.1, "corner fallback alpha should be ~0, got {corner_alpha}");
        let mid_alpha = f32::from(fb[(16 * 32 + 24) * 4 + 3]) / 255.0;
        assert!(
            mid_alpha < 0.45,
            "mid-radius fallback alpha should stay below 0.86 threshold, got {mid_alpha}"
        );

        // Bullet hole sizes and molotov 15u grid cell deduplication.
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let bvh = sample_room_bvh();
        let mut decals = WorldDecalSystem::new_procedural(&gpu, 1);
        decals.set_decal_time(5.0);

        let wood_hit = decals
            .add_bullet_impact(
                &bvh,
                Vec3::new(0.0, 50.0, 20.0),
                Vec3::new(0.0, 50.0, -100.0),
                Some(SurfaceMaterialKind::Wood),
                1,
            )
            .expect("wood bullet");
        assert!(wood_hit.half_width >= 2.8 && wood_hit.half_width <= 3.7);
        assert!(wood_hit.half_height >= 1.55 && wood_hit.half_height <= 2.35);
        assert!((wood_hit.opacity - 0.88).abs() < 1e-4);

        let concrete_hit = decals
            .add_bullet_impact(
                &bvh,
                Vec3::new(10.0, 50.0, 20.0),
                Vec3::new(10.0, 50.0, -100.0),
                Some(SurfaceMaterialKind::Concrete),
                1,
            )
            .expect("concrete bullet");
        assert!(concrete_hit.half_width >= 1.75 && concrete_hit.half_width <= 2.65);

        // Per-cell Molotov burns deduplicate within the same 15u grid cell.
        let b1 = decals.add_molotov_burn_cell(&bvh, Vec3::new(3.0, 4.0, 2.0), 5.0, Some(12.0), 1);
        let b2 = decals.add_molotov_burn_cell(&bvh, Vec3::new(5.0, 4.0, 3.0), 5.0, Some(12.0), 2);
        let b3 = decals.add_molotov_burn_cell(&bvh, Vec3::new(30.0, 4.0, 2.0), 5.0, Some(12.0), 3);
        assert!(b1.is_some());
        assert!(b2.is_none(), "duplicate 15u grid cell should be skipped");
        assert!(b3.is_some());
        assert_eq!(decals.detailed_counts().3, 2);
    }
}
