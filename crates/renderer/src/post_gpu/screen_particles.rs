//! client.dll 11e2038..11e2384: halfResTranslucentScreenSpace, clear, draw, combine.

use wgpu::BindingResource::{Sampler, TextureView};

use super::{TexturePair, draw_overlay, overlay_blend, overlay_group, overlay_pipeline};
use crate::{gpu::GpuContext, pipelines::HDR_FORMAT};

#[derive(Debug)]
pub struct ScreenParticlesCombinePass {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    target: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

impl ScreenParticlesCombinePass {
    /// Use the particle producer's filterable RGBA render format. The client
    /// selects the layer format from the active scene format at 11e2000.
    pub fn new(gpu: &GpuContext, format: wgpu::TextureFormat) -> Self {
        let shader = gpu.device.create_shader_module(wgpu::include_wgsl!(
            "../shaders/screen_particles_combine.wgsl"
        ));
        let pipeline = overlay_pipeline(
            gpu,
            &shader,
            "fs_screen_particles",
            wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend: Some(overlay_blend(wgpu::BlendFactor::One)),
                write_mask: wgpu::ColorWrites::ALL,
            },
        );
        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("screen-particles-bilinear-clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            sampler,
            format,
            target: None,
        }
    }

    /// After viewmodel rendering, draw premultiplied particles into a cleared
    /// half-size target, then blend it into the single-sample HDR scene.
    pub fn encode(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        draw: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView),
    ) {
        let width = (scene.texture().width() / 2).max(1);
        let height = (scene.texture().height() / 2).max(1);
        if self.target.as_ref().is_some_and(|(view, _)| {
            (view.texture().width(), view.texture().height()) != (width, height)
        }) {
            self.target = None;
        }
        let (view, group) = self.target.get_or_insert_with(|| {
            let layer = TexturePair::new(
                &gpu.device,
                "halfResTranslucentScreenSpace",
                width,
                height,
                self.format,
            );
            let group = overlay_group(
                &gpu.device,
                &self.pipeline,
                [(0, TextureView(&layer.view)), (1, Sampler(&self.sampler))],
            );
            (layer.view, group)
        });
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ClearSmokeTargets"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        draw(encoder, view);
        draw_overlay(
            encoder,
            "ScreenParticleCombine",
            scene,
            &self.pipeline,
            group,
        );
    }
}
