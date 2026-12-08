//! Scene-color refraction heat-haze pass above active infernos (`shaders/fire_haze.wgsl`).
//!
//! Zero cost when no fire burns: no columns means no opaque-color copy, bind group or draw.

use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

use super::soot::HeatHazeColumn;

/// Maximum hot-air columns refracted per frame (matches `MAX_HAZE_COLUMNS` in WGSL).
pub(super) const MAX_HAZE_COLUMNS: usize = 8;
const UNIFORM_FLOATS: usize = 16 + 4 + 4 + MAX_HAZE_COLUMNS * 8;

pub(super) struct HeatHazePass {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_buf: wgpu::Buffer,
    bind_group: Option<wgpu::BindGroup>,
    active_columns: u32,
}

impl HeatHazePass {
    pub(super) fn new(gpu: &GpuContext, samples: u32) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fire-heat-haze"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/fire_haze.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-heat-haze-bgl"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fire-heat-haze-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fire-heat-haze"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_haze"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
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
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_haze"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    // Additive refraction delta: preserves any fire/FX drawn after the opaque copy.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: gpu.pipeline_cache.as_ref(),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fire-heat-haze-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-heat-haze-uniforms"),
            size: (UNIFORM_FLOATS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            bgl,
            sampler,
            uniform_buf,
            bind_group: None,
            active_columns: 0,
        }
    }

    /// Uploads the hot-air columns; skips all work when no fire burns or no scene copy exists.
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: [[f32; 4]; 4],
        eye_time: [f32; 4],
        columns: &[HeatHazeColumn],
        opaque_color_view: Option<&wgpu::TextureView>,
    ) {
        let count = columns.len().min(MAX_HAZE_COLUMNS);
        let Some(view) = opaque_color_view.filter(|_| count > 0) else {
            self.active_columns = 0;
            self.bind_group = None;
            return;
        };
        let mut data = [0.0_f32; UNIFORM_FLOATS];
        data[..16].copy_from_slice(view_proj.as_flattened());
        data[16..20].copy_from_slice(&eye_time);
        data[20] = f32::from_bits(count as u32);
        for (i, c) in columns.iter().take(count).enumerate() {
            let o = 24 + i * 8;
            data[o..o + 6].copy_from_slice(&[
                c.center_world.x,
                c.center_world.y,
                c.center_world.z,
                c.radius,
                c.height,
                c.strength,
            ]);
        }
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::cast_slice(&data));
        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fire-heat-haze-bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        }));
        self.active_columns = count as u32;
    }

    pub(super) fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if let Some(bg) = &self.bind_group
            && self.active_columns > 0
        {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, bg, &[]);
            pass.draw(0..6, 0..self.active_columns);
        }
    }
}
