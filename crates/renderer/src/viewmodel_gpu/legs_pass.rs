//! First-person legs use the local agent's skinned body in two passes. The first
//! masks by eye distance and bind-pose cone, leaving a dark interior where the
//! near surface fades. The second shades surviving front faces like world actors.

use crate::{
    actor_cosmetics_gpu::{ActorPbrPipelines, ActorVertexFull},
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    shadows_gpu::ShadowCosmeticDraw,
};

#[derive(Debug, Clone, Copy)]
pub struct FirstPersonLegsParams {
    pub fade: f32,
    pub distortion: f32,
}

impl FirstPersonLegsParams {
    /// Renderer Y is Source Z. client.dll 0xc99dcb..0xc99df0 remaps the
    /// normalized look vector before writing FirstpersonLegsFade at 0xc9aa22.
    pub fn new(forward_y: f32, fade_override: Option<f32>, disable_distortion: bool) -> Self {
        let down = (-forward_y).clamp(0.0, 1.0);
        let fade =
            fade_override.unwrap_or_else(|| 38.0 + 12.0 * ((down - 0.85) / 0.1).clamp(0.0, 1.0));
        Self {
            fade,
            distortion: if fade > 0.0 && !disable_distortion {
                down * down
            } else {
                0.0
            },
        }
    }
}

/// FirstpersonLegsPass1 and FirstpersonLegsPass2 (client.dll 0x11dbebe / 0x11dc0e7).
#[derive(Debug)]
pub struct FirstPersonLegsPass {
    depth: wgpu::RenderPipeline,
    forward: wgpu::RenderPipeline,
    noise_layout: wgpu::BindGroupLayout,
    noise: wgpu::BindGroup,
}

impl FirstPersonLegsPass {
    pub fn new(
        gpu: &GpuContext,
        actors: &ActorPbrPipelines,
        samples: u32,
        blue_noise: Option<&wgpu::TextureView>,
    ) -> Self {
        let device = &gpu.device;
        let noise_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("legs-depth-noise-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let depth_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("legs-depth-pl"),
            bind_group_layouts: &[
                Some(&actors.frame_bgl),
                Some(&noise_layout),
                Some(&actors.material_bgl),
            ],
            immediate_size: 0,
        });
        let create = |depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if depth { "legs-depth" } else { "legs-forward" }),
                layout: Some(if depth {
                    &depth_layout
                } else {
                    &actors.pipeline_layout
                }),
                vertex: wgpu::VertexState {
                    module: &actors.shader,
                    entry_point: Some("vs_legs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                primitive: wgpu::PrimitiveState {
                    // A crouched viewer can see through dithered front faces.
                    // Keep the far surface in the prepass as the dark lining.
                    cull_mode: (!depth).then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth),
                    depth_compare: Some(if depth {
                        wgpu::CompareFunction::LessEqual
                    } else {
                        wgpu::CompareFunction::Equal
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &actors.shader,
                    entry_point: Some(if depth { "fs_legs_depth" } else { "fs_main" }),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: gpu.pipeline_cache.as_ref(),
            })
        };
        Self {
            depth: create(true),
            forward: create(false),
            noise: Self::noise_group(gpu, &noise_layout, blue_noise),
            noise_layout,
        }
    }

    fn noise_group(
        gpu: &GpuContext,
        layout: &wgpu::BindGroupLayout,
        blue_noise: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        let fallback;
        let view = match blue_noise {
            Some(view) => view,
            None => {
                fallback = crate::gpu::upload_blue_noise(gpu, None);
                &fallback
            }
        };
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("legs-depth-noise-bg"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(view),
            }],
        })
    }

    pub fn set_blue_noise(&mut self, gpu: &GpuContext, blue_noise: Option<&wgpu::TextureView>) {
        self.noise = Self::noise_group(gpu, &self.noise_layout, blue_noise);
    }

    pub fn render(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &wgpu::BindGroup,
        lighting: &wgpu::BindGroup,
        shadows: &wgpu::BindGroup,
        draws: &[ShadowCosmeticDraw<'_>],
    ) {
        pass.set_bind_group(0, frame, &[]);
        pass.set_pipeline(&self.depth);
        pass.set_bind_group(1, &self.noise, &[]);
        Self::draw_body(pass, draws);
        pass.set_pipeline(&self.forward);
        pass.set_bind_group(1, lighting, &[]);
        pass.set_bind_group(3, shadows, &[]);
        Self::draw_body(pass, draws);
    }

    fn draw_body(pass: &mut wgpu::RenderPass<'_>, draws: &[ShadowCosmeticDraw<'_>]) {
        for queued in draws {
            let model = queued.model;
            pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
            pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for draw in &model.draws {
                if draw.additive || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend
                {
                    continue;
                }
                pass.set_bind_group(2, &draw.material_bg, &[]);
                pass.draw_indexed(
                    draw.first_index..draw.first_index + draw.index_count,
                    0,
                    queued.base_slot..queued.base_slot + 1,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_person_legs_fade_tracks_downward_look() {
        let automatic = |y| FirstPersonLegsParams::new(y, None, false);
        assert_eq!(automatic(0.5).distortion, 0.0);
        assert_eq!(automatic(-0.6).fade, 38.0);
        assert!((automatic(-0.6).distortion - 0.36).abs() < 1e-6);
        assert!((automatic(-0.9).fade - 44.0).abs() < 1e-5);
        assert_eq!(automatic(-1.0).fade, 50.0);
        assert_eq!(FirstPersonLegsParams::new(-1.0, None, true).distortion, 0.0);
        assert_eq!(
            FirstPersonLegsParams::new(-1.0, Some(0.0), false).distortion,
            0.0
        );
    }

    #[test]
    fn first_person_legs_prepass_pipeline_compiles_on_vulkan() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let actors = ActorPbrPipelines::new_uncompiled(&gpu, &shadow_bgl);
        let _legs = FirstPersonLegsPass::new(&gpu, &actors, 1, None);
    }
}
