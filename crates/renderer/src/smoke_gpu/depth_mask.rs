//! Single-sample scene Z pyramid and independent smoke geometry Z.
//! The latter is not the logarithmic interval exported by the MBOIT producer.
use super::{draw, fullscreen, inputs, surface, uniform};
use crate::pipelines::DEPTH_FORMAT;
use bytemuck::{Pod, Zeroable};
use wgpu::{
    BindingResource::{Sampler, TextureView as Tex},
    TextureFormat::R32Float,
    TextureUsages as Usage,
};

#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SmokeDepthParams {
    /// PerView c4, column-major, for the mask's per-pixel reconstruction.
    pub inverse_view_projection: [[f32; 4]; 4],
    pub eye: [f32; 4],
    pub forward: [f32; 4],
    /// PerView c23.xy and c16.zw, respectively.
    pub depth: [f32; 4],
    /// Camera-to-far-plane rays at clip (-1,-1), (3,-1), (-1,3).
    pub rays: [[f32; 4]; 3],
    /// SmokeConstantBaseBuffer c0, c16, c32. min[0].w = count, origin.w = slot.
    pub min: [[f32; 4]; 16],
    pub max: [[f32; 4]; 16],
    pub origin: [[f32; 4]; 16],
    /// core downsample_depth D16 (0) or D17 min/max checker (1).
    pub checker: u32,
    pub padding: [u32; 3],
}

#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SmokeVolumeDepthParams {
    /// Matrix for row-vector multiplication in smoke_volume_depth PS D0.
    pub projection: [[f32; 4]; 4],
    pub translation: [f32; 4],
    pub near_origins: [[f32; 4]; 3],
    pub eye_rays: [[f32; 4]; 3],
    /// SmokeConstantBuffer m3: age, field interpolation, growth, affected-bit index.
    pub state: [[f32; 4]; 16],
    pub wave: [f32; 4],
    pub cavities: [[f32; 4]; 5],
    pub affected: [[u32; 4]; 2],
    pub clock: f32,
    pub cavity_count: u32,
    pub time: f32,
    pub bias: f32,
    pub noise_mask: [u32; 2],
    pub animate_edge: u32,
    pub padding: u32,
}

#[derive(Debug)]
pub struct SmokeDepthLevel {
    pub raw: wgpu::TextureView,
    /// Distance along the normalized view ray, not axial Z.
    pub linear: wgpu::TextureView,
    /// Float-encoded OR of the visible volume bits.
    pub mask: wgpu::TextureView,
}

#[derive(Debug)]
pub struct SmokeDepthMaskPass {
    pub linear_full: wgpu::TextureView,
    pub half: SmokeDepthLevel,
    pub quarter: SmokeDepthLevel,
    linear: wgpu::RenderPipeline,
    reduce: wgpu::RenderPipeline,
    volume: wgpu::RenderPipeline,
    clamp: wgpu::Sampler,
}

impl SmokeDepthMaskPass {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let shader =
            device.create_shader_module(wgpu::include_wgsl!("../shaders/smoke_depth_mask.wgsl"));
        let level = |div| {
            let dims = size.map(|n| n.div_ceil(div));
            SmokeDepthLevel {
                raw: surface(
                    device,
                    "scaled-z",
                    dims,
                    DEPTH_FORMAT,
                    Usage::RENDER_ATTACHMENT,
                ),
                linear: surface(
                    device,
                    "scaled-linear",
                    dims,
                    R32Float,
                    Usage::RENDER_ATTACHMENT,
                ),
                mask: surface(
                    device,
                    "smoke-coverage",
                    dims,
                    R32Float,
                    Usage::RENDER_ATTACHMENT,
                ),
            }
        };
        Self {
            linear_full: surface(
                device,
                "full-linear",
                size,
                R32Float,
                Usage::RENDER_ATTACHMENT,
            ),
            half: level(2),
            quarter: level(4),
            linear: fullscreen(
                device,
                &shader,
                "vs_scene",
                "linear_depth",
                &[R32Float],
                false,
            ),
            reduce: fullscreen(
                device,
                &shader,
                "vs_scene",
                "scaled_depth_mask",
                &[R32Float; 2],
                true,
            ),
            volume: fullscreen(device, &shader, "vs_volume", "volume_depth", &[], true),
            clamp: device.create_sampler(&wgpu::SamplerDescriptor {
                min_filter: wgpu::FilterMode::Linear,
                mag_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        view: &SmokeDepthParams,
        scene: &wgpu::TextureView,
        atlas: &wgpu::TextureView,
    ) {
        let p = uniform(device, view);
        let group = inputs(
            device,
            &self.linear.get_bind_group_layout(0),
            &[(0, p.as_entire_binding()), (1, Tex(scene))],
        );
        draw(encoder, &self.linear, &group, &[&self.linear_full], None);
        for (source, level) in [(scene, &self.half), (&self.half.raw, &self.quarter)] {
            let group = inputs(
                device,
                &self.reduce.get_bind_group_layout(0),
                &[
                    (0, p.as_entire_binding()),
                    (1, Tex(source)),
                    (2, Tex(atlas)),
                    (3, Sampler(&self.clamp)),
                ],
            );
            draw(
                encoder,
                &self.reduce,
                &group,
                &[&level.linear, &level.mask],
                Some(&level.raw),
            );
        }
    }

    /// Draw D0 to a dedicated D32F target; rejected samples stay at clear depth.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_volume_depth(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        view: &SmokeDepthParams,
        volume: &SmokeVolumeDepthParams,
        atlas: &wgpu::TextureView,
        noise: &wgpu::TextureView,
        output: &wgpu::TextureView,
    ) {
        let group = inputs(
            device,
            &self.volume.get_bind_group_layout(0),
            &[
                (0, uniform(device, view).as_entire_binding()),
                (2, Tex(atlas)),
                (3, Sampler(&self.clamp)),
                (4, uniform(device, volume).as_entire_binding()),
                (5, Tex(noise)),
            ],
        );
        draw(encoder, &self.volume, &group, &[], Some(output));
    }
}
