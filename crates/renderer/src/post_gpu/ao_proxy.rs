//! Bone-local AO ellipsoids, scenesystem.dll 0x51bed..0x5214e and 0x5271f..0x52c25.
use super::{pass_helpers::prepend_depth_helpers, targets::TexturePair};
use crate::{gpu::GpuContext, shadows_gpu::ShadowSystem};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeAoCapsule, NativeAoLut};
use wgpu::util::DeviceExt;

#[derive(Default)]
pub(crate) struct AoProxies {
    lut: Option<wgpu::TextureView>,
    bounds: Vec<Bounds>,
    transforms: Vec<[[f32; 4]; 3]>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Bounds {
    min: [f32; 3],
    start: u32,
    max: [f32; 3],
    end: u32,
}

impl AoProxies {
    pub(crate) fn new(gpu: &GpuContext, lut: Option<&NativeAoLut>) -> Self {
        let Some(lut) = lut else {
            return Self::default();
        };
        let [width, height, depth_or_array_layers] = lut.dims;
        let texture = gpu.device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("ao-cone-lut"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &lut.red,
        );
        Self {
            lut: Some(texture.create_view(&wgpu::TextureViewDescriptor::default())),
            ..Default::default()
        }
    }

    pub(crate) fn clear(&mut self) {
        self.bounds.clear();
        self.transforms.clear();
    }

    pub(crate) fn push(&mut self, capsules: &[NativeAoCapsule], root: Mat4, bones: &[Mat4]) {
        if capsules.is_empty() || self.lut.is_none() {
            return;
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let start = self.transforms.len() as u32;
        for capsule in capsules {
            let [a, b] = capsule.points.map(Vec3::from_array);
            let axis = (b - a).try_normalize().unwrap_or(Vec3::Z);
            // VectorVectors, 0x49c4b9..0x49c581 (including the pole branch).
            let (side, up) = if axis.x.abs() < 0.001 && axis.y.abs() < 0.001 {
                (Vec3::Y, -axis.z * Vec3::X)
            } else {
                let side = Vec3::Z.cross(axis).normalize();
                (side, axis.cross(side).normalize())
            };
            let r = capsule.radius;
            let world = root
                * bones[capsule.bone]
                * Mat4::from_cols(
                    (axis * (r + 0.5 * a.distance(b))).extend(0.),
                    (side * r).extend(0.),
                    (up * r).extend(0.),
                    ((a + b) * 0.5).extend(1.),
                );
            // 0x2ba7 r_aoproxy_min_dist scales the transformed unit box, not its radius.
            let extent =
                3.0 * (world.x_axis.abs() + world.y_axis.abs() + world.z_axis.abs()).truncate();
            min = min.min(world.w_axis.truncate() - extent);
            max = max.max(world.w_axis.truncate() + extent);
            let inv = world.inverse();
            self.transforms
                .push(std::array::from_fn(|i| inv.row(i).to_array()));
        }
        self.bounds.push(Bounds {
            min: min.to_array(),
            max: max.to_array(),
            start,
            end: self.transforms.len() as u32,
        });
    }
}

pub(super) struct ProxyPass {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    inputs: Option<wgpu::BindGroup>,
    visibility: TexturePair,
    depth: TexturePair,
    lighting: wgpu::BindGroup,
}

impl ProxyPass {
    pub(super) fn new(
        device: &wgpu::Device,
        shadows: &ShadowSystem,
        scene: &wgpu::TextureView,
        sao: &wgpu::TextureView,
    ) -> Self {
        let size = scene.texture().size();
        let source = prepend_depth_helpers(
            1,
            scene.texture().sample_count() > 1,
            concat!(
                include_str!("../shaders/ao_lights.wgsl"),
                "\n",
                include_str!("../shaders/ao_proxy.wgsl")
            ),
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("aoproxy-splat"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let visibility = TexturePair::new(
            device,
            "dynamic-ambient-occlusion",
            size.width,
            size.height,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let depth = TexturePair::new(
            device,
            "ambient-occlusion-depth",
            size.width,
            size.height,
            wgpu::TextureFormat::R32Float,
        );
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("aoproxy-splat"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[
                    Some(visibility.tex.format().into()),
                    Some(depth.tex.format().into()),
                ],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            min_filter: wgpu::FilterMode::Linear,
            mag_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let lighting = shadows.bind_group_with_ao_proxy(device, sao, &visibility.view, &depth.view);
        Self {
            pipeline,
            sampler,
            inputs: None,
            visibility,
            depth,
            lighting,
        }
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        scene: &wgpu::TextureView,
        proxies: &AoProxies,
        view_proj: Mat4,
        viewport: [u32; 4],
    ) {
        self.inputs = None;
        if proxies.bounds.is_empty() {
            return;
        }
        let camera = [
            view_proj.inverse().to_cols_array().as_slice(),
            &viewport.map(|x| x as f32),
        ]
        .concat();
        let buffer = |label, usage, contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                usage,
                contents,
            })
        };
        let camera = buffer(
            "ao-camera",
            wgpu::BufferUsages::UNIFORM,
            bytemuck::cast_slice(&camera),
        );
        let objects = buffer(
            "ao-bounds",
            wgpu::BufferUsages::STORAGE,
            bytemuck::cast_slice(&proxies.bounds),
        );
        let matrices = buffer(
            "ao-transforms",
            wgpu::BufferUsages::STORAGE,
            bytemuck::cast_slice(&proxies.transforms),
        );
        self.inputs = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ao-proxy-inputs"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(proxies.lut.as_ref().unwrap()),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: objects.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: matrices.as_entire_binding(),
                },
            ],
        }));
    }

    pub(super) fn encode(&self, encoder: &mut wgpu::CommandEncoder) -> Option<&wgpu::BindGroup> {
        let inputs = self.inputs.as_ref()?;
        let attachments = [&self.visibility.view, &self.depth.view].map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dynamic-ambient-occlusion"),
            color_attachments: &attachments,
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, inputs, &[]);
        pass.draw(0..3, 0..1);
        Some(&self.lighting)
    }
}
