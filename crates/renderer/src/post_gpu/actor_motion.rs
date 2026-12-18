//! Skinned per-object motion-vector render pass (`shaders/actor_motion.wgsl`) for 3P actors,
//! weapons, and the first-person POV viewmodel.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use vibe_cs_source_assets::NativeAlphaMode;

use crate::{
    actor_cosmetics_gpu::{ActorVertexFull, GpuCosmeticModel},
    pipelines::DEPTH_FORMAT,
};

use super::fsr3_inputs::MOTION_FORMAT;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ActorMotionUniforms {
    cur_vp_jittered: [[f32; 4]; 4],
    cur_vp_unjittered: [[f32; 4]; 4],
    prev_vp_unjittered: [[f32; 4]; 4],
    aperture: [f32; 4],
    clip_plane: [f32; 4],
}

/// Parameters for one depth-tested dynamic motion-vector pass (either 3P actors or FP viewmodel).
#[derive(Debug)]
pub struct DynamicMotionPass<'a> {
    pub label: &'static str,
    pub cur_vp_jittered: Mat4,
    pub cur_vp_unjittered: Mat4,
    pub prev_vp_unjittered: Mat4,
    pub aperture: [f32; 4],
    pub clip_plane: [f32; 4],
    pub viewport_px: (u32, u32, u32, u32),
    pub cur_bones: &'a wgpu::Buffer,
    pub prev_bones: &'a wgpu::Buffer,
    pub depth_view: &'a wgpu::TextureView,
    pub motion_view: &'a wgpu::TextureView,
    pub use_vm_slot: bool,
}

/// Compiled `actor_motion.wgsl` pipeline + dual uniform slots (world actors + FP viewmodel).
pub struct ActorMotionPass {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    world_buf: wgpu::Buffer,
    vm_buf: wgpu::Buffer,
}

impl std::fmt::Debug for ActorMotionPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActorMotionPass").finish_non_exhaustive()
    }
}

impl ActorMotionPass {
    /// Builds the `actor_motion.wgsl` render pipeline and uniform buffers.
    pub fn new(device: &wgpu::Device) -> Self {
        let storage = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-motion-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1),
                storage(2),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("actor-motion-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/actor_motion.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("actor-motion-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("actor-motion-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(ActorVertexFull::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: -2,
                    slope_scale: -1.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(MOTION_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let mk_buf = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<ActorMotionUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            bgl,
            pipeline,
            world_buf: mk_buf("actor-motion-world-ubo"),
            vm_buf: mk_buf("actor-motion-vm-ubo"),
        }
    }

    /// Stamps exact per-vertex motion vectors for opaque/cutout sub-meshes of `draws` into
    /// `params.motion_view` (`LoadOp::Load`, depth-tested `LessEqual` against `params.depth_view`).
    pub fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &DynamicMotionPass<'_>,
        draws: &[(&GpuCosmeticModel, u32)],
    ) {
        if draws.is_empty() {
            return;
        }
        let u = ActorMotionUniforms {
            cur_vp_jittered: params.cur_vp_jittered.to_cols_array_2d(),
            cur_vp_unjittered: params.cur_vp_unjittered.to_cols_array_2d(),
            prev_vp_unjittered: params.prev_vp_unjittered.to_cols_array_2d(),
            aperture: params.aperture,
            clip_plane: params.clip_plane,
        };
        let ubo = if params.use_vm_slot {
            &self.vm_buf
        } else {
            &self.world_buf
        };
        queue.write_buffer(ubo, 0, bytemuck::bytes_of(&u));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(params.label),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params.cur_bones.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.prev_bones.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(params.label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.motion_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: params.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        let (vx, vy, vw, vh) = params.viewport_px;
        pass.set_viewport(vx as f32, vy as f32, vw as f32, vh as f32, 0.0, 1.0);
        pass.set_scissor_rect(vx, vy, vw, vh);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        for &(model, base_slot) in draws {
            pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
            pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for sub in &model.draws {
                if sub.alpha_mode == NativeAlphaMode::Blend || sub.additive || sub.index_count == 0
                {
                    continue;
                }
                let end = sub.first_index + sub.index_count;
                pass.draw_indexed(sub.first_index..end, 0, base_slot..(base_slot + 1));
            }
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_raw_mesh(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &DynamicMotionPass<'_>,
        vertex_buf: &wgpu::Buffer,
        index_buf: &wgpu::Buffer,
        index_count: u32,
        base_slot: u32,
    ) {
        let u = ActorMotionUniforms {
            cur_vp_jittered: params.cur_vp_jittered.to_cols_array_2d(),
            cur_vp_unjittered: params.cur_vp_unjittered.to_cols_array_2d(),
            prev_vp_unjittered: params.prev_vp_unjittered.to_cols_array_2d(),
            aperture: params.aperture,
            clip_plane: params.clip_plane,
        };
        let ubo = if params.use_vm_slot {
            &self.vm_buf
        } else {
            &self.world_buf
        };
        queue.write_buffer(ubo, 0, bytemuck::bytes_of(&u));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(params.label),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params.cur_bones.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.prev_bones.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(params.label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.motion_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: params.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        let (vx, vy, vw, vh) = params.viewport_px;
        pass.set_viewport(vx as f32, vy as f32, vw as f32, vh as f32, 0.0, 1.0);
        pass.set_scissor_rect(vx, vy, vw, vh);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.set_vertex_buffer(0, vertex_buf.slice(..));
        pass.set_index_buffer(index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..index_count, 0, base_slot..(base_slot + 1));
    }
}
