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

use std::collections::VecDeque;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    Encoding, NativeAlphaMode, NativeMapScene, NativeMaterial, NativeTexture, NativeUtilitySprites,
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
/// Maximum persistent HE & molotov scorch decals kept per round.
pub const MAX_SCORCH_DECALS: usize = 32;

const MAX_TOTAL_DECALS: usize = MAX_BULLET_DECALS + MAX_BLOOD_DECALS + MAX_SCORCH_DECALS;
const BVH_LEAF_TRIS: usize = 8;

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

/// Persistent round-scoped GPU World Decal System.
pub struct WorldDecalSystem {
    pipeline: wgpu::RenderPipeline,
    frame_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,

    bullet_ring: VecDeque<ProjectedDecal>,
    blood_ring: VecDeque<ProjectedDecal>,
    scorch_ring: VecDeque<ProjectedDecal>,
    dirty: bool,
    uploaded_indices: u32,
    cpu_vertices: Vec<DecalVertex>,
    cpu_indices: Vec<u32>,
}

impl std::fmt::Debug for WorldDecalSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldDecalSystem")
            .field("bullets", &self.bullet_ring.len())
            .field("blood", &self.blood_ring.len())
            .field("scorches", &self.scorch_ring.len())
            .finish_non_exhaustive()
    }
}

impl WorldDecalSystem {
    /// Creates the decal renderer uploading CS2 decal textures from `NativeUtilitySprites`.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let concrete = upload_decal_tex(device, queue, &sprites.concrete_decal, true, gpu.has_bc_compression);
        let wood = upload_decal_tex(device, queue, &sprites.wood_decal, true, gpu.has_bc_compression);
        let metal = upload_decal_tex(device, queue, &sprites.metal_decal, true, gpu.has_bc_compression);
        let he_scorch = upload_decal_tex(device, queue, &sprites.he_scorch, true, gpu.has_bc_compression);
        let molo_scorch = upload_decal_tex(device, queue, &sprites.molotov_scorch, true, gpu.has_bc_compression);
        let blood_albedo = upload_decal_tex(device, queue, &sprites.blood_decal_albedo, true, gpu.has_bc_compression);
        let blood_normal = upload_decal_tex(device, queue, &sprites.blood_decal_normal, false, gpu.has_bc_compression);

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
        )
    }

    /// Creates a decal renderer with procedural fallback textures (for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let bullet_rgba = make_radial_rgba(32, [45, 42, 40], 255);
        let scorch_rgba = make_radial_rgba(32, [28, 25, 23], 220);
        let blood_rgba = make_radial_rgba(32, [190, 22, 18], 240);
        let flat_norm = [128u8, 128, 255, 255].repeat(32 * 32);

        let concrete = upload_rgba_2d(device, queue, 32, 32, &bullet_rgba, true);
        let wood = upload_rgba_2d(device, queue, 32, 32, &bullet_rgba, true);
        let metal = upload_rgba_2d(device, queue, 32, 32, &bullet_rgba, true);
        let he_scorch = upload_rgba_2d(device, queue, 32, 32, &scorch_rgba, true);
        let molo_scorch = upload_rgba_2d(device, queue, 32, 32, &scorch_rgba, true);
        let blood_albedo = upload_rgba_2d(device, queue, 32, 32, &blood_rgba, true);
        let blood_normal = upload_rgba_2d(device, queue, 32, 32, &flat_norm, false);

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
        )
    }

    fn from_views(
        gpu: &GpuContext,
        sample_count: u32,
        views: &[wgpu::TextureView; 7],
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

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("decals-pipeline"),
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
                // Hardware polygon offset prevents z-fighting on coplanar map surfaces.
                bias: wgpu::DepthBiasState {
                    constant: -2,
                    slope_scale: -1.5,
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
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });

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
            size: (MAX_TOTAL_DECALS * 4 * std::mem::size_of::<DecalVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decals-ib"),
            size: (MAX_TOTAL_DECALS * 6 * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            frame_buf,
            bind_group,
            vertex_buf,
            index_buf,
            bullet_ring: VecDeque::with_capacity(MAX_BULLET_DECALS),
            blood_ring: VecDeque::with_capacity(MAX_BLOOD_DECALS),
            scorch_ring: VecDeque::with_capacity(MAX_SCORCH_DECALS),
            dirty: false,
            uploaded_indices: 0,
            cpu_vertices: Vec::with_capacity(MAX_TOTAL_DECALS * 4),
            cpu_indices: Vec::with_capacity(MAX_TOTAL_DECALS * 6),
        }
    }

    /// Clears all persistent decals cleanly on round change or backward replay seek.
    pub fn reset_round(&mut self) {
        self.bullet_ring.clear();
        self.blood_ring.clear();
        self.scorch_ring.clear();
        self.uploaded_indices = 0;
        self.dirty = true;
    }

    /// Current counts `(bullets, blood, scorches)`.
    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        (
            self.bullet_ring.len(),
            self.blood_ring.len(),
            self.scorch_ring.len(),
        )
    }

    /// Projects a POM bullet-hole decal onto map geometry along `start_world -> end_world`.
    /// Returns the projected decal if a non-water solid surface was struck.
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
        // Trace slightly before and past the recorded impact point to handle demo quantization.
        let probe_start = end_world - dir * len.min(10.0);
        let probe_end = end_world + dir * 6.0;
        let hit = bvh.segment_cast(probe_start, probe_end)?;
        let mat = material_hint.unwrap_or(hit.material);
        if mat == SurfaceMaterialKind::Water {
            return None;
        }

        let angle = hash_f32(seed) * std::f32::consts::TAU;
        let tangent = rotated_surface_tangent(hit.normal, angle);
        let half = match mat {
            SurfaceMaterialKind::Metal => 3.2 + hash_f32(seed ^ 0x55) * 1.4,
            SurfaceMaterialKind::Wood => 3.8 + hash_f32(seed ^ 0x55) * 1.6,
            SurfaceMaterialKind::Glass => 6.0 + hash_f32(seed ^ 0x55) * 2.5,
            _ => 4.2 + hash_f32(seed ^ 0x55) * 1.8,
        };
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * 0.35,
            normal: hit.normal,
            tangent,
            half_width: half,
            half_height: half,
            slot: mat.decal_slot(),
            opacity: 0.94,
            pom_or_wet: match mat {
                SurfaceMaterialKind::Concrete | SurfaceMaterialKind::Dirt => 0.085,
                SurfaceMaterialKind::Wood => 0.065,
                SurfaceMaterialKind::Metal => 0.045,
                _ => 0.02,
            },
            variant: hash_f32(seed ^ 0xA5A5),
        };
        push_ring(&mut self.bullet_ring, MAX_BULLET_DECALS, decal);
        self.dirty = true;
        Some(decal)
    }

    /// Projects directional normal-mapped blood splatters onto walls behind the hit target
    /// (and/or floor pools underneath) matching CS2 blood spray geometry.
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
        let dir = shot_dir_world.normalize_or_zero();
        let mut added = 0usize;
        let spray_count = if lethal || headshot { 3 } else { 2 };
        let max_trace = 160.0;

        let (cone_right, cone_up) = orthonormal_basis(if dir.length_squared() > 0.5 {
            dir
        } else {
            Vec3::X
        });

        let mut wall_hit = None;
        for i in 0..spray_count {
            let s = seed.wrapping_add((i as u32) * 0x9E37_79B9);
            let angle = hash_f32(s) * std::f32::consts::TAU;
            let spread = (0.06 + 0.12 * hash_f32(s ^ 0x1337)) * if i == 0 { 0.3 } else { 1.0 };
            let ray_dir = if dir.length_squared() > 0.5 {
                (dir + cone_right * (angle.cos() * spread) + cone_up * (angle.sin() * spread))
                    .normalize()
            } else {
                Vec3::NEG_Y
            };

            if let Some(hit) = bvh.raycast(hit_pos_world, ray_dir, max_trace) {
                if hit.material == SurfaceMaterialKind::Water {
                    continue;
                }
                if hit.normal.y.abs() < 0.65 && wall_hit.is_none() {
                    wall_hit = Some(hit);
                }
                let travel = ((hit.t - 18.0) / 90.0).clamp(0.0, 1.0);
                let base_size = if lethal || headshot {
                    20.0 + 16.0 * (0.35 * hash_f32(s ^ 0x22) + 0.65 * travel)
                } else {
                    13.0 + 11.0 * (damage / 70.0).clamp(0.25, 1.2)
                };
                // Align longest blood streak axis with the projected shot direction on the wall.
                let proj = (ray_dir - hit.normal * ray_dir.dot(hit.normal)).normalize_or_zero();
                let tangent = if proj.length_squared() > 0.25 {
                    proj
                } else {
                    rotated_surface_tangent(hit.normal, angle)
                };
                let decal = ProjectedDecal {
                    center: hit.point + hit.normal * (0.40 + 0.05 * i as f32),
                    normal: hit.normal,
                    tangent,
                    half_width: base_size * 0.78,
                    half_height: base_size,
                    slot: 5.0,
                    opacity: if lethal { 0.92 } else { 0.78 },
                    pom_or_wet: 0.85,
                    variant: hash_f32(s ^ 0x77),
                };
                push_ring(&mut self.blood_ring, MAX_BLOOD_DECALS, decal);
                added += 1;
            }
        }

        // Always try to deposit a floor blood pool beneath the victim if lethal or no wall was hit.
        if (lethal || wall_hit.is_none())
            && let Some(floor) = bvh.ground_below(hit_pos_world, 8.0, 140.0)
            && floor.material != SurfaceMaterialKind::Water
        {
            let size = if lethal { 22.0 } else { 14.0 } + 8.0 * hash_f32(seed ^ 0xF00D);
            let tangent = rotated_surface_tangent(floor.normal, hash_f32(seed ^ 0xBEEF) * std::f32::consts::TAU);
            let decal = ProjectedDecal {
                center: floor.point + floor.normal * 0.42,
                normal: floor.normal,
                tangent,
                half_width: size * 0.85,
                half_height: size,
                slot: 5.0,
                opacity: if lethal { 0.94 } else { 0.72 },
                pom_or_wet: 0.95,
                variant: hash_f32(seed ^ 0xC0DE),
            };
            push_ring(&mut self.blood_ring, MAX_BLOOD_DECALS, decal);
            added += 1;
        }

        if added > 0 {
            self.dirty = true;
        }
        added
    }

    /// Projects an HE grenade explosion scorch mark onto nearby floor or wall geometry.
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
        let half = radius.clamp(28.0, 96.0);
        let tangent = rotated_surface_tangent(hit.normal, hash_f32(seed) * std::f32::consts::TAU);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * 0.50,
            normal: hit.normal,
            tangent,
            half_width: half,
            half_height: half,
            slot: 3.0,
            opacity: 0.88,
            pom_or_wet: 0.0,
            variant: hash_f32(seed ^ 0x33),
        };
        push_ring(&mut self.scorch_ring, MAX_SCORCH_DECALS, decal);
        self.dirty = true;
        Some(decal)
    }

    /// Projects a molotov / incendiary char scorch decal onto the floor surface.
    pub fn add_molotov_scorch(
        &mut self,
        bvh: &WorldCollisionBvh,
        pos_world: Vec3,
        radius: f32,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let hit = bvh.ground_below(pos_world, 16.0, 72.0)?;
        if hit.material == SurfaceMaterialKind::Water {
            return None;
        }
        let half = radius.clamp(22.0, 72.0);
        let tangent = rotated_surface_tangent(hit.normal, hash_f32(seed) * std::f32::consts::TAU);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * 0.46,
            normal: hit.normal,
            tangent,
            half_width: half,
            half_height: half,
            slot: 4.0,
            opacity: 0.72,
            pom_or_wet: 0.0,
            variant: hash_f32(seed ^ 0x44),
        };
        push_ring(&mut self.scorch_ring, MAX_SCORCH_DECALS, decal);
        self.dirty = true;
        Some(decal)
    }

    /// Uploads modified decal quads and updates per-frame uniforms.
    pub fn prepare(&mut self, queue: &wgpu::Queue, params: &DecalRenderParams) {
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
                params.time_sec,
            ],
            sun_color: [params.sun_color.x, params.sun_color.y, params.sun_color.z, 0.0],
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

        // Draw scorches first, then bullet holes, then wet blood on top.
        for decal in self
            .scorch_ring
            .iter()
            .chain(self.bullet_ring.iter())
            .chain(self.blood_ring.iter())
        {
            append_decal_quad(&mut self.cpu_vertices, &mut self.cpu_indices, decal);
        }

        self.uploaded_indices = self.cpu_indices.len() as u32;
        if !self.cpu_vertices.is_empty() {
            queue.write_buffer(&self.vertex_buf, 0, bytemuck::cast_slice(&self.cpu_vertices));
            queue.write_buffer(&self.index_buf, 0, bytemuck::cast_slice(&self.cpu_indices));
        }
    }

    /// Draws all active persistent world decals into an active HDR scene render pass (with scene depth bound).
    pub fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.uploaded_indices == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.uploaded_indices, 0, 0..1);
    }
}

fn push_ring<T>(ring: &mut VecDeque<T>, capacity: usize, item: T) {
    if ring.len() >= capacity {
        ring.pop_front();
    }
    ring.push_back(item);
}

fn append_decal_quad(verts: &mut Vec<DecalVertex>, indices: &mut Vec<u32>, decal: &ProjectedDecal) {
    let normal = decal.normal.normalize_or_zero();
    let tangent = (decal.tangent - normal * decal.tangent.dot(normal)).normalize_or_zero();
    let bitangent = normal.cross(tangent).normalize_or_zero();
    if tangent.length_squared() < 0.25 || bitangent.length_squared() < 0.25 {
        return;
    }

    let base = verts.len() as u32;
    let corners = [
        (-decal.half_width, -decal.half_height, [0.0, 1.0]),
        (decal.half_width, -decal.half_height, [1.0, 1.0]),
        (decal.half_width, decal.half_height, [1.0, 0.0]),
        (-decal.half_width, decal.half_height, [0.0, 0.0]),
    ];
    let params = [decal.slot, decal.opacity, decal.pom_or_wet, decal.variant];
    for (u_off, v_off, uv) in corners {
        let pos = decal.center + tangent * u_off + bitangent * v_off;
        verts.push(DecalVertex {
            pos: pos.to_array(),
            normal: normal.to_array(),
            tangent: tangent.to_array(),
            uv,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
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
) -> wgpu::TextureView {
    upload_native_texture_2d(device, queue, tex_desc, srgb, has_bc).unwrap_or_else(|| {
        let fallback = if srgb {
            make_radial_rgba(16, [80, 80, 80], 220)
        } else {
            [128u8, 128, 255, 255].repeat(16 * 16)
        };
        upload_rgba_2d(device, queue, 16, 16, &fallback, srgb)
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
}
