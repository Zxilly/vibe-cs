//! client.dll 11e2408 -> 11fd680: scene resolve, quarter X/Y and alpha composite.
//! The generic filter builder receives 13 weights (11fd966), but the material
//! registered at 1295f9 reads no FilterTaps_t. Only the final one-tap
//! generalfilter_alphablended material (129631) uses that buffer.

use wgpu::{
    BindingResource::{Sampler, TextureView},
    util::DeviceExt,
};

use super::{
    TexturePair, draw_overlay, overlay_blend, overlay_group, overlay_pipeline,
    pass_helpers::run_fs_pass,
};
use crate::{gpu::GpuContext, pipelines::HDR_FORMAT};

#[derive(Debug)]
struct Quarter {
    first: wgpu::TextureView,
    second: wgpu::TextureView,
    x: wgpu::BindGroup,
    y: wgpu::BindGroup,
}

#[derive(Debug)]
pub struct IronSightBlurPass {
    resolve: wgpu::RenderPipeline,
    x: wgpu::RenderPipeline,
    y: wgpu::RenderPipeline,
    screen: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    quarter: Option<Quarter>,
}

impl IronSightBlurPass {
    pub fn new(gpu: &GpuContext) -> Self {
        let shader = gpu
            .device
            .create_shader_module(wgpu::include_wgsl!("../shaders/iron_sight_blur.wgsl"));
        let screen = wgpu::ColorTargetState {
            format: HDR_FORMAT,
            blend: Some(overlay_blend(wgpu::BlendFactor::SrcAlpha)),
            write_mask: wgpu::ColorWrites::ALL,
        };
        Self {
            resolve: overlay_pipeline(gpu, &shader, "fs_sight_resolve", HDR_FORMAT.into()),
            x: overlay_pipeline(gpu, &shader, "fs_sight_x", HDR_FORMAT.into()),
            y: overlay_pipeline(gpu, &shader, "fs_sight_y", HDR_FORMAT.into()),
            screen: overlay_pipeline(gpu, &shader, "fs_sight_screen", screen),
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("sight-bilinear-clamp"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            quarter: None,
        }
    }

    /// Run after screen particles on the resolved, sampleable HDR scene.
    /// Supply the full-size unsigned stencil plane (e.g. R8Uint) and the
    /// active view's iron-sight amount. The caller owns the view enable gate.
    pub fn encode(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        stencil: &wgpu::TextureView,
        amount: f32,
    ) {
        let t = amount.clamp(0.0, 1.0);
        if t == 0.0 {
            return;
        }
        // Identity color matrix with just M[3][3] replaced by Bias(t, 0.2)
        // (11fe432..11fe46f; 173e8a0..173e8f3).
        let alpha = t / ((1.0 / 0.2 - 2.0) * (1.0 - t) + 1.0);
        let opacity = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sight-filter-alpha"),
                contents: bytemuck::bytes_of(&alpha),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let width = (scene.texture().width() / 4).max(1);
        let height = (scene.texture().height() / 4).max(1);
        let bind = |pipeline, view: &wgpu::TextureView| {
            overlay_group(
                &gpu.device,
                pipeline,
                [(0, TextureView(view)), (1, Sampler(&self.sampler))],
            )
        };
        if self.quarter.as_ref().is_some_and(|q| {
            (q.first.texture().width(), q.first.texture().height()) != (width, height)
        }) {
            self.quarter = None;
        }
        let q = self.quarter.get_or_insert_with(|| {
            let [first, second] = ["IronSightQuarterRes1", "IronSightQuarterRes2"]
                .map(|name| TexturePair::new(&gpu.device, name, width, height, HDR_FORMAT).view);
            let x = bind(&self.x, &first);
            let y = bind(&self.y, &second);
            Quarter {
                first,
                second,
                x,
                y,
            }
        });
        let resolve = bind(&self.resolve, scene);
        run_fs_pass(
            encoder,
            "IronSightResolve",
            &q.first,
            &self.resolve,
            &[&resolve],
        );
        run_fs_pass(encoder, "IronSight: Blur X", &q.second, &self.x, &[&q.x]);
        run_fs_pass(encoder, "IronSight: Blur Y", &q.first, &self.y, &[&q.y]);
        let screen = overlay_group(
            &gpu.device,
            &self.screen,
            [
                (0, TextureView(&q.first)),
                (1, Sampler(&self.sampler)),
                (2, TextureView(stencil)),
                (3, opacity.as_entire_binding()),
            ],
        );
        draw_overlay(encoder, "IronSightToScreen", scene, &self.screen, &screen);
    }
}
