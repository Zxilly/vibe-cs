use bytemuck::{Pod, Zeroable};

use super::types::INFERNO_MAX_SITES;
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
pub(super) struct InfernoFieldUniforms {
    pub(super) sites: [[f32; 4]; INFERNO_MAX_SITES],
    pub(super) params: [f32; 4],
    pub(super) box_min: [f32; 4],
    pub(super) box_max: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct FireSpriteVertex {
    pub(super) pos: [f32; 3],
    pub(super) uv: [f32; 4],
    pub(super) color: [f32; 4],
    pub(super) params: [f32; 4],
    pub(super) flow_uv: [f32; 4],
    pub(super) animation: [f32; 3],
}

impl FireSpriteVertex {
    pub(super) const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x3,
        ],
    };
}

pub(super) struct FireBatch {
    pub(super) sheet_idx: usize,
    pub(super) index_start: u32,
    pub(super) index_count: u32,
    pub(super) outline_pass: bool,
}

pub(super) fn fallback_depth(device: &wgpu::Device) -> wgpu::TextureView {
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
    fallback_depth_tex.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Mid-gray is neutral for both fuel edges and scorch modulation without the native mask.
pub(super) fn neutral_fire_noise(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    use wgpu::util::DeviceExt;

    let tex = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("fire-neutral-noise"),
            size: wgpu::Extent3d::default(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::default(),
        &[128, 128, 128, 255],
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}
