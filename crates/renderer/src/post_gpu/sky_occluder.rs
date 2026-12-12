//! client.dll 11dede4 -> 11f14a0 (mark + slam), 11dee53 (optional
//! PreSkyboxDepth for SkyboxBlur), 11df061 -> 11f18c0 (restore geometry).

use crate::pipelines::{DEPTH_FORMAT, MapVertex};
use wgpu::util::DeviceExt;

/// Authored sky occluders, in the same viewport and projection as the world Z pass.
#[derive(Debug)]
pub struct SkyOccluderDraw<'a> {
    pub clip_from_local: glam::Mat4,
    pub viewport_px: [u32; 4],
    pub vertices: &'a wgpu::Buffer,
    pub indices: &'a wgpu::Buffer,
    pub ranges: &'a [std::ops::Range<u32>],
}

#[derive(Debug)]
pub struct SkyOccluderPass {
    mark: wgpu::RenderPipeline,
    slam: wgpu::RenderPipeline,
    restore: wgpu::RenderPipeline,
    copy: DepthCopy,
    mask: wgpu::TextureView,
    mask_group: wgpu::BindGroup,
}

const MASK: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

fn pipeline(
    device: &wgpu::Device,
    samples: u32,
    label: &str,
    geometry: bool,
    fragment: Option<&str>,
    marking: bool,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/sky_occluder.wgsl").into()),
    });
    let buffers = [Some(MapVertex::LAYOUT)];
    let targets = [Some(MASK.into())];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(if geometry { "geometry" } else { "fullscreen" }),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: if geometry { &buffers } else { &[] },
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: geometry.then_some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(!marking),
            depth_compare: Some(if geometry {
                wgpu::CompareFunction::LessEqual
            } else {
                wgpu::CompareFunction::Always
            }),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: fragment.map(|entry| wgpu::FragmentState {
            module: &shader,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: if marking { &targets } else { &[] },
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn bind_view(
    device: &wgpu::Device,
    pipe: &wgpu::RenderPipeline,
    binding: u32,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("depth-source"),
        layout: &pipe.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

pub(super) fn depth_attachment(
    view: &wgpu::TextureView,
) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Load,
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

fn fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    pipe: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
    depth: &wgpu::TextureView,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        depth_stencil_attachment: Some(depth_attachment(depth)),
        ..Default::default()
    });
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

/// D32F snapshots for both sky blur and opaque refraction. Keep each MSAA
/// sample, including silhouettes; the scene Z target need not be COPY_SRC.
#[derive(Debug)]
pub(super) struct DepthCopy {
    pipe: wgpu::RenderPipeline,
    binding: u32,
}

impl DepthCopy {
    pub(super) fn new(device: &wgpu::Device, samples: u32) -> Self {
        let (entry, binding) = if samples == 1 {
            ("copy_depth", 3)
        } else {
            ("copy_depth_ms", 4)
        };
        Self {
            pipe: pipeline(device, samples, "depth-copy", false, Some(entry), false),
            binding,
        }
    }

    pub(super) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let group = bind_view(device, &self.pipe, self.binding, source);
        fullscreen(encoder, label, &self.pipe, &group, target);
    }
}

impl SkyOccluderPass {
    /// Recreate for a new render extent or sample count.
    pub fn new(device: &wgpu::Device, width: u32, height: u32, samples: u32) -> Self {
        let mask = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("SkyOccluderMark"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: MASK,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let (entry, binding) = if samples == 1 {
            ("slam", 1)
        } else {
            ("slam_ms", 2)
        };
        let slam = pipeline(
            device,
            samples,
            "SkyOccluderSlamDepth",
            false,
            Some(entry),
            false,
        );
        Self {
            mark: pipeline(device, samples, "SkyOccluderMark", true, Some("mark"), true),
            restore: pipeline(
                device,
                samples,
                "SkyOccluderRestoreDepth",
                true,
                None,
                false,
            ),
            copy: DepthCopy::new(device, samples),
            mask_group: bind_view(device, &slam, binding, &mask),
            mask,
            slam,
        }
    }

    /// D0 depth-tests without writing Z. D1 writes far depth only where marked.
    pub fn slam_sky_depth(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        draw: &SkyOccluderDraw<'_>,
    ) {
        let mask = [Some(wgpu::RenderPassColorAttachment {
            view: &self.mask,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })];
        draw.encode(device, encoder, depth, &self.mark, &mask, "SkyOccluderMark");
        fullscreen(
            encoder,
            "SkyOccluderSlamDepth",
            &self.slam,
            &self.mask_group,
            depth,
        );
    }

    /// Optional snapshot after slam and before drawing sky. The destination
    /// is a separate D32F attachment with the same extent and sample count.
    pub fn preserve_depth(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        snapshot: &wgpu::TextureView,
    ) {
        self.copy
            .encode(device, encoder, "PreSkyboxDepth", depth, snapshot);
    }

    /// D2 redraws the same geometry with LessEqual and no stencil test.
    /// The optional blur snapshot is not a full-screen restore source.
    pub fn restore_depth(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        draw: &SkyOccluderDraw<'_>,
    ) {
        draw.encode(
            device,
            encoder,
            depth,
            &self.restore,
            &[],
            "SkyOccluderRestoreDepth",
        );
    }
}

impl SkyOccluderDraw<'_> {
    fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        pipe: &wgpu::RenderPipeline,
        colors: &[Option<wgpu::RenderPassColorAttachment<'_>>],
        label: &str,
    ) {
        let transform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::bytes_of(&self.clip_from_local.to_cols_array()),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &pipe.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: transform.as_entire_binding(),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: colors,
            depth_stencil_attachment: Some(depth_attachment(depth)),
            ..Default::default()
        });
        let [x, y, w, h] = self.viewport_px.map(|v| v as f32);
        pass.set_viewport(x, y, w, h, 0.0, 1.0);
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for range in self.ranges {
            pass.draw_indexed(range.clone(), 0, 0..1);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        gpu::GpuContext,
        post_gpu::{
            pass_helpers::run_fs_pass,
            tests::readback_rgba8,
            tests_sao::{HEIGHT, TRIANGLE, WIDTH, depth_fixture},
        },
    };
    use bytemuck::Zeroable;

    pub(in crate::post_gpu) fn triangle(device: &wgpu::Device) -> (wgpu::Buffer, wgpu::Buffer) {
        let verts = [[-1., -1.], [3., -1.], [-1., 3.]].map(|[x, y]| MapVertex {
            pos: [x, y, 0.625],
            uv: [f32::midpoint(x, 1.), f32::midpoint(1., -y)],
            vcolor: [255, 0, 255, 255],
            ..MapVertex::zeroed()
        });
        let upload = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        (
            upload(bytemuck::cast_slice(&verts), wgpu::BufferUsages::VERTEX),
            upload(
                bytemuck::cast_slice(&[0u32, 1, 2]),
                wgpu::BufferUsages::INDEX,
            ),
        )
    }

    fn read_depth(gpu: &GpuContext, depth: &wgpu::TextureView, sample: u32) -> Vec<f32> {
        let device = &gpu.device;
        let ty = if depth.texture().sample_count() == 1 {
            "texture_depth_2d"
        } else {
            "texture_depth_multisampled_2d"
        };
        let src = format!("{TRIANGLE}
            @group(0) @binding(0) var depth: {ty};
            @vertex fn vs_main(@builtin(vertex_index) i:u32) -> @builtin(position) vec4<f32> {{ return triangle(i,0.0); }}
            @fragment fn fs(@builtin(position) p:vec4<f32>) -> @location(0) f32 {{ return textureLoad(depth,vec2<i32>(p.xy),{sample}); }}");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let format = wgpu::TextureFormat::R32Float;
        let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: None,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: None,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let out = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: depth.texture().size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        run_fs_pass(
            &mut encoder,
            "read-depth",
            &out.create_view(&wgpu::TextureViewDescriptor::default()),
            &pipe,
            &[&bind_view(device, &pipe, 0, depth)],
        );
        gpu.queue.submit([encoder.finish()]);
        readback_rgba8(gpu, &out, WIDTH, HEIGHT)
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(f32::from_ne_bytes)
            .collect()
    }

    #[test]
    fn sky_slam_preserves_foreground_and_restores_only_visible_geometry() {
        let gpu = GpuContext::new(None).unwrap();
        let device = &gpu.device;
        let (vertices, indices) = triangle(device);
        let ranges = std::array::from_fn::<_, 1, _>(|_| 0..3);
        let draw = SkyOccluderDraw {
            vertices: &vertices,
            indices: &indices,
            ranges: &ranges,
            clip_from_local: glam::Mat4::IDENTITY,
            viewport_px: [59, 32, 4, 32],
        };
        for samples in [1, 4]
            .into_iter()
            .filter(|&n| gpu.resolve_sample_count(n) == n)
        {
            let pass = SkyOccluderPass::new(device, WIDTH, HEIGHT, samples);
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            let mut fixture = || depth_fixture(&gpu, &mut enc, samples, [1., 16.], [4., 2.], 60);
            let depth = fixture();
            let snapshot = fixture();
            pass.slam_sky_depth(device, &mut enc, &depth, &draw);
            pass.preserve_depth(device, &mut enc, &depth, &snapshot);
            pass.restore_depth(device, &mut enc, &depth, &draw);
            gpu.queue.submit([enc.finish()]);
            let i = (WIDTH * 48 + 59) as usize;
            for sample in 0..samples {
                let saved = read_depth(&gpu, &snapshot, sample);
                let restored = read_depth(&gpu, &depth, sample);
                assert_eq!(saved[i], 1.0);
                assert_eq!(restored[i], 0.625);
                assert_eq!(saved[i - 1], 0.8);
                assert_eq!(saved[i + 1], 8.0 / 15.0);
                assert_eq!(saved[i - 1], restored[i - 1]);
                assert_eq!(saved[i + 1], restored[i + 1]);
            }
        }
    }
}
