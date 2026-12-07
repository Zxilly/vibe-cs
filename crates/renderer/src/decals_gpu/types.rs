use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::NativeMaterial;

/// Maximum persistent bullet-hole decals kept per round.
pub const MAX_BULLET_DECALS: usize = 256;
/// Maximum persistent normal-mapped blood decals kept per round.
pub const MAX_BLOOD_DECALS: usize = 128;
/// Maximum persistent HE scorch decals kept per round.
pub const MAX_SCORCH_DECALS: usize = 64;
/// Maximum persistent Molotov/Incendiary per-cell burn decals kept per round.
pub const MAX_BURN_DECALS: usize = 384;

pub(super) const MAX_DECAL_VERTICES: usize = 49_152;
pub(super) const MAX_DECAL_INDICES: usize = 98_304;
pub(super) const BVH_LEAF_TRIS: usize = 8;

pub(super) const DECAL_NORMAL_OFFSET: f32 = 0.14;
pub(super) const DECAL_RECEIVER_DEPTH: f32 = 1.0;
pub(super) const TRIANGLE_NORMAL_DOT_MIN: f32 = 0.94;
pub(super) const BLOOD_TRACE_DISTANCE: f32 = 168.0;
pub(super) const WALL_NORMAL_Y_THRESHOLD: f32 = 0.55;
pub(super) const INFERNO_CELL_SIZE: f32 = 15.0;
pub(super) const INFERNO_FADE_SECONDS: f32 = 34.0;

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

    pub(super) const fn decal_slot(self) -> f32 {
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

    pub(super) fn bounds(&self) -> (Vec3, Vec3) {
        let min = self.a.min(self.b).min(self.c);
        let max = self.a.max(self.b).max(self.c);
        (min, max)
    }

    pub(super) fn centroid(&self) -> Vec3 {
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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct DecalFrameUniforms {
    pub(super) view_proj: [[f32; 4]; 4],
    pub(super) eye_pos: [f32; 4],
    pub(super) sun_dir: [f32; 4],
    pub(super) sun_color: [f32; 4],
    pub(super) sky_color: [f32; 4],
    pub(super) ground_color: [f32; 4],
    pub(super) clip_plane: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct DecalVertex {
    pub(super) pos: [f32; 3],
    pub(super) normal: [f32; 3],
    pub(super) tangent: [f32; 3],
    pub(super) uv: [f32; 2],
    pub(super) params: [f32; 4],
    pub(super) proj_aux: [f32; 4],
    pub(super) probe_light: [f32; 4],
}

impl DecalVertex {
    pub(super) const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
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
pub(super) struct ClippedDecalEntry {
    pub(super) decal: ProjectedDecal,
    pub(super) vertices: Vec<DecalVertex>,
    pub(super) indices: Vec<u32>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct DrawRange {
    pub(super) start: u32,
    pub(super) count: u32,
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
