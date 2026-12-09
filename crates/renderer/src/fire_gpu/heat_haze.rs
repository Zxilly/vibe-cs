use bytemuck::{Pod, Zeroable};

use super::{
    GroundFireSystem,
    gpu_types::FireFrameUniforms,
    types::{ActiveFireField, INFERNO_MAX_SITES, MAX_ACTIVE_FIRE_FIELDS},
};
use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

const MAX_HAZE_INSTANCES: usize = MAX_ACTIVE_FIRE_FIELDS * INFERNO_MAX_SITES;

const SINGLE_DEPTH: &str = r"
@group(0) @binding(2) var depth_tex: texture_depth_2d;

fn load_scene_depth(pixel: vec2<i32>) -> f32 {
    return textureLoad(depth_tex, pixel, 0);
}
";

const MULTISAMPLED_DEPTH: &str = r"
@group(0) @binding(2) var depth_tex: texture_depth_multisampled_2d;

fn load_scene_depth(pixel: vec2<i32>) -> f32 {
    var nearest = 1.0;
    for (var i = 0u; i < textureNumSamples(depth_tex); i++) {
        nearest = min(nearest, textureLoad(depth_tex, pixel, i32(i)));
    }
    return nearest;
}
";

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct HazeInstance {
    pub(super) origin: [f32; 3],
    pub(super) strength: f32,
    pub(super) size: [f32; 2],
}

pub(super) struct FireHeatHaze {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    vertex_buffer: wgpu::Buffer,
    binding: Option<HazeBinding>,
    pub(super) instances: Vec<HazeInstance>,
}

struct HazeBinding {
    opaque_color: wgpu::TextureView,
    scene_depth: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

impl FireHeatHaze {
    pub(super) fn new(gpu: &GpuContext, samples: u32) -> Self {
        let device = &gpu.device;
        let multisampled = samples > 1;
        let depth_source = if multisampled {
            MULTISAMPLED_DEPTH
        } else {
            SINGLE_DEPTH
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fire-haze-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                (include_str!("../shaders/fire_haze.wgsl").to_owned() + depth_source).into(),
            ),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-haze-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<FireFrameUniforms>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fire-haze-pl"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fire-heat-haze"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_haze"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<HazeInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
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
                count: samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_haze"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: gpu.pipeline_cache.as_ref(),
        });
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-haze-instances"),
            size: (MAX_HAZE_INSTANCES * std::mem::size_of::<HazeInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            vertex_buffer,
            binding: None,
            instances: Vec::with_capacity(MAX_HAZE_INSTANCES),
        }
    }

    pub(super) fn clear_instances(&mut self) {
        self.instances.clear();
    }

    fn collect_instances(&mut self, fields: &[ActiveFireField]) {
        self.instances.clear();
        for field in fields {
            // Thermal plumes extend above the flame tongues and warm origin sheets.
            let size = if field.is_incendiary {
                [27.0, 104.0]
            } else {
                [30.0, 116.0]
            };
            for &[x, y, z, _] in &field.sites {
                self.instances.push(HazeInstance {
                    origin: [x, y, z],
                    strength: field.strength,
                    size,
                });
            }
        }
    }
}

impl GroundFireSystem {
    /// Whether the current update contains ground fire sites that need an opaque HDR copy.
    #[must_use]
    pub fn has_heat_haze(&self) -> bool {
        !self.active_fields.is_empty()
    }

    /// Stages the heat haze after the current frame's fire preparation.
    ///
    /// Use the single-sample opaque HDR copy and the Pass 3 depth attachment, including
    /// its MSAA samples. Both views must cover the same framebuffer pixel coordinates.
    pub fn prepare_heat_haze(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        opaque_color_view: &wgpu::TextureView,
        scene_depth_view: &wgpu::TextureView,
    ) {
        let haze = &mut self.heat_haze;
        haze.collect_instances(&self.active_fields);
        if haze.instances.is_empty() {
            return;
        }

        if !haze.binding.as_ref().is_some_and(|binding| {
            &binding.opaque_color == opaque_color_view && &binding.scene_depth == scene_depth_view
        }) {
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("fire-haze-bg"),
                layout: &haze.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.frame_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(opaque_color_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(scene_depth_view),
                    },
                ],
            });
            haze.binding = Some(HazeBinding {
                opaque_color: opaque_color_view.clone(),
                scene_depth: scene_depth_view.clone(),
                bind_group,
            });
        }
        queue.write_buffer(
            &haze.vertex_buffer,
            0,
            bytemuck::cast_slice(&haze.instances),
        );
    }

    /// Composites heat haze onto HDR at the start of Pass 3 with read-only scene depth.
    pub fn render_heat_haze(&self, pass: &mut wgpu::RenderPass<'_>) {
        let haze = &self.heat_haze;
        if haze.instances.is_empty() {
            return;
        }
        let binding = haze.binding.as_ref().expect("prepared fire heat haze");
        pass.set_pipeline(&haze.pipeline);
        pass.set_bind_group(0, &binding.bind_group, &[]);
        pass.set_vertex_buffer(0, haze.vertex_buffer.slice(..));
        pass.draw(0..4, 0..haze.instances.len() as u32);
    }
}
