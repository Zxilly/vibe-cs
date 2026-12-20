//! Camera-in-smoke history, independent of smoke volume compositing.
//! client.dll 11e0ded..11e19a7; overlay_smoke PS CRC 1cd1c1a6.

use wgpu::{
    BindingResource::{Sampler, TextureView},
    util::DeviceExt,
};

use super::{
    TexturePair, draw_overlay, overlay_blend, overlay_group, overlay_pipeline,
    pass_helpers::run_fs_pass,
};
use crate::{gpu::GpuContext, pipelines::HDR_FORMAT};

// r_csgo_smoke_overlay_min_dt default (12677a, 1d2e4e0).
const MIN_DT: f32 = 4.0 / 255.0;
// SmokeOverlayDataA/B bind sRGB views on both writes and reads. Low-light
// steps accumulate in linear space without quantizing them to zero.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

#[derive(Debug)]
pub struct OverlaySmokePass {
    update: wgpu::RenderPipeline,
    world: wgpu::RenderPipeline,
    viewmodel: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    history: Option<[wgpu::TextureView; 2]>,
    elapsed: f32,
    explosion: bool,
}

impl OverlaySmokePass {
    pub fn new(gpu: &GpuContext) -> Self {
        let shader = gpu
            .device
            .create_shader_module(wgpu::include_wgsl!("../shaders/overlay_smoke.wgsl"));
        let target = wgpu::ColorTargetState {
            format: HDR_FORMAT,
            blend: Some(overlay_blend(wgpu::BlendFactor::SrcAlpha)),
            write_mask: wgpu::ColorWrites::ALL,
        };
        Self {
            update: overlay_pipeline(gpu, &shader, "fs_accumulate", FORMAT.into()),
            world: overlay_pipeline(gpu, &shader, "fs_world", target.clone()),
            viewmodel: overlay_pipeline(gpu, &shader, "fs_viewmodel", target),
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("smoke-overlay-bilinear-clamp"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            history: None,
            elapsed: 0.0,
            explosion: false,
        }
    }

    /// Drop both surfaces on a camera cut or seek. New wgpu textures are zero-initialized.
    pub fn reset_history(&mut self) {
        self.history = None;
        self.elapsed = 0.0;
        self.explosion = false;
    }

    /// Update the quarter-resolution history from the ray pass's half-resolution
    /// occlusion depths and premultiplied color, including while exiting the cloud.
    pub fn update(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        moments: &wgpu::TextureView,
        smoke_color: &wgpu::TextureView,
        dt_seconds: f32,
        he_explosion: bool,
    ) -> bool {
        let mut size = moments.texture().size();
        size.width = size.width.div_ceil(2);
        size.height = size.height.div_ceil(2);
        if self
            .history
            .as_ref()
            .is_some_and(|h| h[0].texture().size() != size)
        {
            self.reset_history();
        }
        let history = self.history.get_or_insert_with(|| {
            ["SmokeOverlayDataA", "SmokeOverlayDataB"].map(|name| {
                TexturePair::new(&gpu.device, name, size.width, size.height, FORMAT).view
            })
        });
        self.elapsed += dt_seconds;
        self.explosion |= he_explosion;
        if self.elapsed < MIN_DT {
            return false;
        }
        // 11e13f4..11e1405 floors the tick count; 11e1745 discards the remainder.
        let dt = (self.elapsed / MIN_DT).floor() * MIN_DT;
        let tick = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("smoke-overlay-tick"),
                contents: bytemuck::bytes_of(&[dt, f32::from(self.explosion), 0.0, 0.0]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let group = overlay_group(
            &gpu.device,
            &self.update,
            [
                (0, TextureView(&history[0])),
                (1, TextureView(moments)),
                (2, TextureView(smoke_color)),
                (3, tick.as_entire_binding()),
            ],
        );
        run_fs_pass(
            encoder,
            "OverlaySmokeUpdate",
            &history[1],
            &self.update,
            &[&group],
        );
        history.swap(0, 1);
        self.elapsed = 0.0;
        self.explosion = false;
        true
    }

    /// Blend into single-sample HDR before tonemapping. Pass PerView c21.z / c20.z
    /// (1 for a full-width viewport) to scale both corner coordinates.
    pub fn draw_world(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        width_ratio: f32,
    ) {
        self.draw(gpu, encoder, scene, width_ratio, &self.world);
    }

    /// Draw the same tick into the separate HDR viewmodel layer without advancing time.
    pub fn draw_viewmodel(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        width_ratio: f32,
    ) {
        self.draw(gpu, encoder, scene, width_ratio, &self.viewmodel);
    }

    fn draw(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        width_ratio: f32,
        pipeline: &wgpu::RenderPipeline,
    ) {
        let Some([history, _]) = &self.history else {
            return;
        };
        let ratio = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("smoke-overlay-width-ratio"),
                contents: bytemuck::bytes_of(&width_ratio),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let group = overlay_group(
            &gpu.device,
            pipeline,
            [
                (0, TextureView(history)),
                (4, Sampler(&self.sampler)),
                (5, ratio.as_entire_binding()),
            ],
        );
        draw_overlay(encoder, "OverlaySmoke", scene, pipeline, &group);
    }
}
