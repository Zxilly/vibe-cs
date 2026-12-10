//! Shared texture formats, vertex layouts, and uniform structs for core native pipelines.

use bytemuck::{Pod, Zeroable};

pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const OPAQUE_DEPTH_COPY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct MapVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub uv2: [f32; 2],
    pub lm_uv: [f32; 2],
    pub tint: [u8; 4],
    pub vlight: [u8; 4],
    pub paint: [u8; 4],
    pub vcolor: [u8; 4],
    /// Authored tangent in renderer Y-up space as `Snorm8x4` `[tx, ty, tz, sign]`
    /// (bitangent `cross(N, T) * sign`); all zero when the vertex has no authored tangent.
    pub tangent: [i8; 4],
}

impl MapVertex {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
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
                format: wgpu::VertexFormat::Float32x2,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 32,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 40,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 48,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 52,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 56,
                shader_location: 7,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 60,
                shader_location: 8,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Snorm8x4,
                offset: 64,
                shader_location: 9,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PrimVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 4],
    pub extra: [f32; 2],
}

impl PrimVertex {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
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
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 40,
                shader_location: 3,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SkyUniforms {
    pub inv_view_proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub intensity: [f32; 4],
    pub sky_fallback: [f32; 4],
    pub ground_fallback: [f32; 4],
    pub params: [f32; 4],
    /// World gradient fog `[-start/span, 1/span, max_opacity, exponent]`.
    pub grad_fog: [f32; 4],
    /// World gradient height band `[end/span, -1/span, exponent, horizon_fog_dist]`.
    pub grad_fog_height: [f32; 4],
    /// World gradient fog linear RGB, `w = has_fog_cube (0/1)`.
    pub grad_fog_color: [f32; 4],
    /// World cubemap fog `[-start/span, 1/span, exponent, max_opacity]`.
    pub cube_fog: [f32; 4],
    /// World cubemap height band `[end/span, -1/span, exponent, lod]`.
    pub cube_fog_height: [f32; 4],
    /// World cubemap fog intensity RGB, `w = max_lod`.
    pub cube_fog_intensity: [f32; 4],
    /// World-to-fog-cube 3x3 rows (matching `LightingUniforms::fog_cube_r0..r2`).
    pub fog_cube_r0: [f32; 4],
    pub fog_cube_r1: [f32; 4],
    pub fog_cube_r2: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PrimitiveFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub sky_color: [f32; 4],
    pub ground_color: [f32; 4],
    pub clip_plane: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PostUniforms {
    /// `[p, q, r, s]` of the CS2 filmic tonemap rational curve.
    pub tone_curve: [f32; 4],
    /// `[u, scale * exposure_bias, white, gain]`.
    pub tone_range: [f32; 4],
    /// `[aperture_x0, aperture_y0, aperture_x1, aperture_y1]`.
    pub aperture: [f32; 4],
    /// `[letterbox_enabled, 0.0, 0.0, 0.0]`.
    pub post_flags: [f32; 4],
}
