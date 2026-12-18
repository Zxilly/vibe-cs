//! write_smoke_depth_water_reflection PS fc7723f4, SID 0 D0.
use super::{draw, fullscreen, inputs, uniform};
use wgpu::BindingResource::TextureView as Tex;

#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct SmokeWaterDepthParams {
    /// PerView c8, column-major.
    pub world_to_view: [[f32; 4]; 4],
    /// PerView c23: device depth range, near and far distances.
    pub depth: [f32; 4],
    pub eye: [f32; 4],
    pub forward: [f32; 4],
    /// PerView c29.xyz.
    pub coefficients: [f32; 4],
    /// PerViewCsgo c11.xy, applied to integer pixel coordinates.
    pub noise_mask: [u32; 2],
    pub force_mixed_resolution: u32,
    pub padding: u32,
}

#[derive(Debug)]
pub struct SmokeWaterDepthPass(wgpu::RenderPipeline);

impl SmokeWaterDepthPass {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader =
            device.create_shader_module(wgpu::include_wgsl!("../shaders/smoke_water_depth.wgsl"));
        Self(fullscreen(
            device,
            &shader,
            "vs_main",
            "water_depth",
            &[],
            true,
        ))
    }

    /// Write a dedicated full-size D32F surface. Half and quarter are log-space
    /// smoke intervals (empty = 2), not raw device depths or linear scene Z.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        params: &SmokeWaterDepthParams,
        zeroth: &wgpu::TextureView,
        noise: &wgpu::TextureView,
        half: &wgpu::TextureView,
        quarter: &wgpu::TextureView,
        output: &wgpu::TextureView,
    ) {
        let group = inputs(
            device,
            &self.0.get_bind_group_layout(0),
            &[
                (0, uniform(device, params).as_entire_binding()),
                (1, Tex(zeroth)),
                (2, Tex(noise)),
                (3, Tex(half)),
                (4, Tex(quarter)),
            ],
        );
        draw(encoder, &self.0, &group, &[], Some(output));
    }
}
