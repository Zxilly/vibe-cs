//! CS2 #23 Player Visibility Stencil Proxy (`player_visibility_stencil_proxy:9a0fd817`) and
//! Screen-Space Silhouette Contrast Pass (`player_visibility:1e023bb5`).

use bytemuck::{Pod, Zeroable};

use crate::{
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    shadows_gpu::ShadowCosmeticDraw,
};

use super::ActorVertexFull;

/// Official CS2 default for `g_flPlayerVisStrength` (`player_visibility_vulkan_50_ps.vcs`).
pub const DEFAULT_PLAYER_VIS_STRENGTH: f32 = 0.8;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PlayerVisUniforms {
    inv_size_and_strength: [f32; 4],
}

/// GPU pipeline set for CS2's player visibility stencil mask and contrast resolve.
pub struct PlayerVisibilityPass {
    proxy_pipeline: wgpu::RenderPipeline,
    contrast_pipeline: wgpu::RenderPipeline,
    contrast_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    sampler_linear: wgpu::Sampler,
}

impl std::fmt::Debug for PlayerVisibilityPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlayerVisibilityPass")
            .finish_non_exhaustive()
    }
}

impl PlayerVisibilityPass {
    /// Creates both `player_visibility_stencil_proxy` (`Rgba8Unorm` mask) and
    /// `player_visibility` (`HDR_FORMAT` contrast resolve) pipelines.
    pub fn new(
        device: &wgpu::Device,
        actor_frame_bgl: &wgpu::BindGroupLayout,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("player-visibility-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/player_visibility.wgsl").into(),
            ),
        });

        let proxy_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("player-visibility-proxy-pl"),
            bind_group_layouts: &[Some(actor_frame_bgl)],
            immediate_size: 0,
        });
        let proxy_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("player-visibility-stencil-proxy"),
            layout: Some(&proxy_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_stencil_proxy"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(ActorVertexFull::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count.max(1),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_stencil_proxy"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let contrast_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("player-visibility-contrast-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let contrast_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("player-visibility-contrast-pl"),
            bind_group_layouts: &[Some(&contrast_bgl)],
            immediate_size: 0,
        });
        let contrast_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("player-visibility-contrast-pipeline"),
            layout: Some(&contrast_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_contrast"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_contrast"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("player-visibility-uniforms"),
            size: std::mem::size_of::<PlayerVisUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("player-visibility-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            proxy_pipeline,
            contrast_pipeline,
            contrast_bgl,
            uniform_buf,
            sampler_linear,
        }
    }

    /// Renders player coverage into the `g_tDataColor` mask (`player_visibility_stencil_proxy:9a0fd817`).
    pub fn encode_stencil_proxy<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        actor_frame_bg: &'a wgpu::BindGroup,
        draws: &'a [ShadowCosmeticDraw<'a>],
    ) {
        if draws.is_empty() {
            return;
        }
        pass.set_pipeline(&self.proxy_pipeline);
        pass.set_bind_group(0, actor_frame_bg, &[]);
        for queued in draws {
            let model = queued.model;
            pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
            pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for draw in &model.draws {
                if draw.additive
                    || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend
                {
                    continue;
                }
                pass.draw_indexed(
                    draw.first_index..draw.first_index + draw.index_count,
                    0,
                    queued.base_slot..queued.base_slot + 1,
                );
            }
        }
    }

    /// Runs the 4x4 neighborhood silhouette contrast pass (`player_visibility:1e023bb5`).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_contrast(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inv_render_size: [f32; 2],
        strength: f32,
        with_players_view: &wgpu::TextureView,
        data_color_view: &wgpu::TextureView,
        output_view: &wgpu::TextureView,
    ) {
        let u = PlayerVisUniforms {
            inv_size_and_strength: [inv_render_size[0], inv_render_size[1], strength, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));

        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("player-visibility-contrast-bg"),
            layout: &self.contrast_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(with_players_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(data_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler_linear),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("player-visibility-contrast-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&self.contrast_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{actor_cosmetics_gpu::ActorPbrPipelines, gpu::GpuContext};

    #[test]
    fn player_visibility_passes_compile_and_encode_on_vulkan() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        let vis = PlayerVisibilityPass::new(&gpu.device, &actor_pipes.frame_bgl, 1);

        let make_tex = |label: &str, format: wgpu::TextureFormat| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 16,
                    height: 16,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let with_players = make_tex("vis-src", HDR_FORMAT)
            .create_view(&wgpu::TextureViewDescriptor::default());
        let data_color = make_tex("vis-data", wgpu::TextureFormat::Rgba8Unorm)
            .create_view(&wgpu::TextureViewDescriptor::default());
        let output = make_tex("vis-out", HDR_FORMAT)
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        vis.encode_contrast(
            &gpu.device,
            &gpu.queue,
            &mut enc,
            [1.0 / 16.0, 1.0 / 16.0],
            DEFAULT_PLAYER_VIS_STRENGTH,
            &with_players,
            &data_color,
            &output,
        );
        gpu.queue.submit(Some(enc.finish()));
    }
}
