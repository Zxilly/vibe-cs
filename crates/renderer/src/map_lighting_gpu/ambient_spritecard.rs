use std::collections::BTreeMap;

use vibe_cs_source_assets::NativeAmbient;
use wgpu::util::DeviceExt;

use crate::{
    camera::source_to_world,
    decals_gpu::upload_native_texture_2d,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

use super::ambient_particle_vpcf::parse_particle_playback;

const SHADER: &str = concat!(
    include_str!("../shaders/ambient_trail.wgsl"),
    "\n",
    include_str!("../shaders/ambient_spritecard.wgsl"),
);

mod simulation;
mod trails;
pub(super) use trails::Trails;

#[cfg(test)]
mod tests;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct GlowInstance {
    center_radius: [f32; 4],
    color: [f32; 4],
    light_feather: [f32; 3],
}

fn glow_instances(ambient: &NativeAmbient) -> BTreeMap<(String, bool), Vec<GlowInstance>> {
    let mut batches: BTreeMap<(String, bool), Vec<GlowInstance>> = BTreeMap::new();
    for emitter in ambient.emitters.iter().filter(|e| e.start_active) {
        let Some(glow) = parse_particle_playback(emitter).glow else {
            continue;
        };
        // The instantaneous single constant-radius graph needs no particle simulation.
        // Random-radius graphs require their initial particle state before drawing.
        let [radius, upper_radius] = glow.radius;
        if radius < upper_radius {
            continue;
        }
        let center = source_to_world(emitter.position);
        let [r, g, b] = glow.color;
        for renderer in glow.renderers {
            batches
                .entry((renderer.texture, renderer.effects_bloom))
                .or_default()
                .push(GlowInstance {
                    center_radius: [center.x, center.y, center.z, radius * renderer.radius_scale],
                    color: [r, g, b, glow.alpha * renderer.alpha_scale],
                    light_feather: [
                        renderer.self_illum,
                        renderer.overbright,
                        renderer.feathering_max_distance,
                    ],
                });
        }
    }
    batches
}

pub(super) struct SpritecardPipelines {
    layout: wgpu::BindGroupLayout,
    shader: wgpu::ShaderModule,
    samplers: [wgpu::Sampler; 3],
}

#[derive(Debug)]
pub(super) struct SpritecardVariant {
    pub(super) scene: wgpu::RenderPipeline,
    bloom: wgpu::RenderPipeline,
    trail_scene: wgpu::RenderPipeline,
    trail_bloom: wgpu::RenderPipeline,
    depth_layout: wgpu::BindGroupLayout,
    multisampled: bool,
}

impl SpritecardVariant {
    pub(super) fn render(
        &self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        depth: &wgpu::TextureView,
        bloom_to_scene: [f32; 4],
        (batches, trails): (&[GlowBatch], &Trails),
        bloom: bool,
    ) {
        if batches.is_empty() && !trails.has_pass(bloom) {
            return;
        }
        let viewport = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-effects-bloom-viewport"),
            contents: bytemuck::bytes_of(&bloom_to_scene),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let depth_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ambient-effects-bloom-depth"),
            layout: &self.depth_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: viewport.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: if self.multisampled { 2 } else { 1 },
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        });
        pass.set_pipeline(if bloom { &self.bloom } else { &self.scene });
        pass.set_bind_group(1, &depth_group, &[]);
        for batch in batches {
            batch.render(pass);
        }
        if trails.has_pass(bloom) {
            pass.set_pipeline(if bloom {
                &self.trail_bloom
            } else {
                &self.trail_scene
            });
            trails.draw(pass, bloom);
        }
    }
}

impl SpritecardPipelines {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        use wgpu::AddressMode::{ClampToEdge, Repeat};
        let sampler_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ambient-spritecard"),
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
                sampler_entry(2),
                sampler_entry(3),
                sampler_entry(4),
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ambient-spritecard"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let samplers = [
            (ClampToEdge, ClampToEdge),
            (Repeat, ClampToEdge),
            (Repeat, Repeat),
        ]
        .map(|(address_mode_u, address_mode_v)| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("ambient-spritecard-linear"),
                address_mode_u,
                address_mode_v,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            })
        });
        Self {
            layout,
            shader,
            samplers,
        }
    }

    fn binding(
        &self,
        gpu: &GpuContext,
        frame: &wgpu::Buffer,
        ambient: &NativeAmbient,
        path: &str,
    ) -> Option<wgpu::BindGroup> {
        let sprite = ambient.spritecards.get(path)?;
        let texture = upload_native_texture_2d(
            &gpu.device,
            &gpu.queue,
            &sprite.texture,
            !sprite.texture.linear,
            gpu.has_bc_compression,
        )?;
        let sampler = |index: usize| wgpu::BindGroupEntry {
            binding: 2 + index as u32,
            resource: wgpu::BindingResource::Sampler(&self.samplers[index]),
        };
        Some(gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(path),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&texture),
                },
                sampler(0),
                sampler(1),
                sampler(2),
            ],
        }))
    }

    pub(super) fn create(&self, device: &wgpu::Device, samples: u32) -> SpritecardVariant {
        let multisampled = samples > 1;
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ambient-effects-bloom-depth"),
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
                    binding: if multisampled { 2 } else { 1 },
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
            label: Some("ambient-spritecard-depth"),
            bind_group_layouts: &[Some(&self.layout), Some(&depth_layout)],
            immediate_size: 0,
        });
        let fragment = if multisampled {
            "fs_glow_bloom_msaa"
        } else {
            "fs_glow_bloom"
        };
        SpritecardVariant {
            scene: self.create_pipeline(
                device,
                &pipeline_layout,
                samples,
                if multisampled {
                    "fs_glow_msaa"
                } else {
                    "fs_glow"
                },
                true,
                false,
            ),
            bloom: self.create_pipeline(device, &pipeline_layout, 1, fragment, false, false),
            trail_scene: self.create_pipeline(
                device,
                &pipeline_layout,
                samples,
                if multisampled {
                    "fs_trail_msaa"
                } else {
                    "fs_trail"
                },
                true,
                true,
            ),
            trail_bloom: self.create_pipeline(
                device,
                &pipeline_layout,
                1,
                if multisampled {
                    "fs_trail_bloom_msaa"
                } else {
                    "fs_trail_bloom"
                },
                false,
                true,
            ),
            depth_layout,
            multisampled,
        }
    }

    fn create_pipeline(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        samples: u32,
        fragment: &str,
        depth_test: bool,
        trail: bool,
    ) -> wgpu::RenderPipeline {
        const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x3];
        const TRAIL: [wgpu::VertexAttribute; 9] = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4];
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(fragment),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some(if trail { "vs_trail" } else { "vs_glow" }),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: if trail {
                        size_of::<simulation::TrailInstance>()
                    } else {
                        size_of::<GlowInstance>()
                    } as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: if trail { &TRAIL } else { &ATTRIBUTES },
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some(fragment),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: if trail {
                                wgpu::BlendFactor::OneMinusSrcAlpha
                            } else {
                                wgpu::BlendFactor::One
                            },
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: depth_test.then_some(wgpu::DepthStencilState {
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
            multiview_mask: None,
            cache: None,
        })
    }
}

#[derive(Debug)]
pub(super) struct GlowBatch {
    vertices: wgpu::Buffer,
    binding: wgpu::BindGroup,
    count: u32,
    pub(super) effects_bloom: bool,
}

impl GlowBatch {
    pub(super) fn upload(
        gpu: &GpuContext,
        pipelines: &SpritecardPipelines,
        ambient: &NativeAmbient,
        frame: &wgpu::Buffer,
    ) -> Vec<Self> {
        let device = &gpu.device;
        glow_instances(ambient)
            .into_iter()
            .filter_map(|((path, effects_bloom), instances)| {
                let binding = pipelines.binding(gpu, frame, ambient, &path)?;
                let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ambient-glow-instances"),
                    contents: bytemuck::cast_slice(&instances),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                Some(Self {
                    vertices,
                    binding,
                    count: instances.len() as u32,
                    effects_bloom,
                })
            })
            .collect()
    }

    pub(super) fn render(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_bind_group(0, &self.binding, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..6, 0..self.count);
    }
}
