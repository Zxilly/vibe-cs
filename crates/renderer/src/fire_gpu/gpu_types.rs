use bytemuck::{Pod, Zeroable};

use super::types::{INFERNO_MAX_SITES, MAX_BLOOM_SMOKE_SLOTS};
use crate::pipelines::DEPTH_FORMAT;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct FireFrameUniforms {
    pub(super) view_proj: [[f32; 4]; 4],
    pub(super) inv_view_proj: [[f32; 4]; 4],
    pub(super) eye_pos: [f32; 4],
    pub(super) depth_params: [f32; 4],
    pub(super) viewport_rect: [f32; 4],
    pub(super) clip_plane: [f32; 4],
    pub(super) molotov_radiance: [f32; 4],
    /// Spritecard per-vertex sun term (`spritecard_vulkan_50_vs.vcs` DYN=0 vfx:5884,
    /// `PerViewLightingConstantBuffer._m5 + _m9`): xyz = linear sun radiance, no N·L.
    pub(super) sprite_sun: [f32; 4],
    /// Spritecard ambient term (vfx:6153 SH L0 / probe vfx:6143 6-axis average): xyz = linear
    /// ambient, w = `m_flDiffuseAmount` of `molotov_groundfire_endcap_groundsmoke` (0.15).
    pub(super) sprite_ambient: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct BloomSmokeSlotGpu {
    pub(super) origin_opacity: [f32; 4],
    pub(super) aabb_min_slot: [f32; 4],
    pub(super) aabb_max_mix: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct FireBloomSmokeUniforms {
    pub(super) counts: [u32; 4],
    pub(super) slots: [BloomSmokeSlotGpu; MAX_BLOOM_SMOKE_SLOTS],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct InfernoFieldUniforms {
    pub(super) sites: [[f32; 4]; INFERNO_MAX_SITES],
    pub(super) params: [f32; 4],
    pub(super) tint: [f32; 4],
    pub(super) box_min: [f32; 4],
    pub(super) box_max: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct FireSpriteVertex {
    pub(super) pos: [f32; 3],
    pub(super) uv: [f32; 2],
    pub(super) color: [f32; 4],
    pub(super) params: [f32; 4],
}

impl FireSpriteVertex {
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
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 20,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 36,
                shader_location: 3,
            },
        ],
    };
}

pub(super) struct FireBatch {
    pub(super) sheet_idx: usize,
    pub(super) index_start: u32,
    pub(super) index_count: u32,
    pub(super) outline_pass: bool,
}

pub(super) fn create_fallback_views(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::TextureView, wgpu::TextureView, wgpu::TextureView) {
    let fallback_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fire-fallback-depth"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let fallback_depth_view =
        fallback_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    // 1x1x1 RG8 fallback noise matching `968dc392:groundFireField.ts` `placeholderNoiseRg: [19, 38]`.
    let fallback_noise_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fire-fallback-noise-3d"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rg8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        fallback_noise_tex.as_image_copy(),
        &[19u8, 38u8],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(2),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let fallback_noise_3d_view =
        fallback_noise_tex.create_view(&wgpu::TextureViewDescriptor::default());

    // 1x1x1 RGBA8 zero smoke volume fallback matching `968dc392:fireBloomSmoke.ts::createEmptyVolume`.
    let fallback_smoke_atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fire-fallback-smoke-atlas-3d"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    queue.write_texture(
        fallback_smoke_atlas_tex.as_image_copy(),
        &[0u8, 0, 0, 0],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let fallback_smoke_atlas_3d_view = fallback_smoke_atlas_tex.create_view(
        &wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        },
    );

    (
        fallback_depth_view,
        fallback_noise_3d_view,
        fallback_smoke_atlas_3d_view,
    )
}
