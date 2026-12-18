//! CS2 player visibility data and screen-space silhouette contrast.

use bytemuck::{Pod, Zeroable};

use crate::{
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    replay_store::MAX_PLAYERS,
    shadows_gpu::ShadowCosmeticDraw,
};

use super::ActorVertexFull;

/// CS2's r_player_visibility_strength at runtime, before map-specific overrides.
pub const DEFAULT_PLAYER_VIS_STRENGTH: f32 = 1.1;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VisibilityInstance {
    origin: [f32; 3],
    base_slot: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PlayerVisUniforms {
    inv_size_and_strength: [f32; 4],
}

/// GPU pipeline set for CS2's player visibility data mask and contrast resolve.
pub struct PlayerVisibilityPass {
    data_pipeline: wgpu::RenderPipeline,
    instances: wgpu::Buffer,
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
    /// Creates both `player_visibility_data` (`Rgba8Unorm` mask) and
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

        let data_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("player-visibility-data-pl"),
            bind_group_layouts: &[Some(actor_frame_bgl)],
            immediate_size: 0,
        });
        let data_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("player-visibility-data"),
            layout: Some(&data_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_player_data"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[
                    Some(ActorVertexFull::LAYOUT),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<VisibilityInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![9 => Float32x3, 10 => Uint32],
                    }),
                ],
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
                entry_point: Some("fs_player_data"),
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
                    // The shader returns a candidate colour and a coverage weight.
                    // Replacing HDR here would box-filter even zero-coverage pixels.
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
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
            data_pipeline,
            instances: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("visibility-player-instances"),
                size: std::mem::size_of::<[VisibilityInstance; MAX_PLAYERS]>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            contrast_pipeline,
            contrast_bgl,
            uniform_buf,
            sampler_linear,
        }
    }

    /// Only the third-person meshes of live players contribute to the data mask.
    pub(crate) fn encode_data<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        actor_frame_bg: &'a wgpu::BindGroup,
        draws: &'a [ShadowCosmeticDraw<'a>],
    ) {
        let players = draws
            .iter()
            .filter_map(|draw| draw.live_player_origin.map(|origin| (draw, origin)))
            .take(MAX_PLAYERS);
        let mut instances = [VisibilityInstance::zeroed(); MAX_PLAYERS];
        let mut count = 0;
        for (draw, origin) in players.clone() {
            instances[count] = VisibilityInstance {
                origin,
                base_slot: draw.base_slot,
            };
            count += 1;
        }
        queue.write_buffer(
            &self.instances,
            0,
            bytemuck::cast_slice(&instances[..count]),
        );
        pass.set_pipeline(&self.data_pipeline);
        pass.set_bind_group(0, actor_frame_bg, &[]);
        pass.set_vertex_buffer(1, self.instances.slice(..));
        for (index, (queued, _)) in players.enumerate() {
            let model = queued.model;
            pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
            pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for draw in &model.draws {
                if draw.additive || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend
                {
                    continue;
                }
                pass.draw_indexed(
                    draw.first_index..draw.first_index + draw.index_count,
                    0,
                    index as u32..index as u32 + 1,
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
        if strength <= 0.0 {
            return;
        }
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
mod tests;
