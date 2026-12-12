//! client.dll 11d965b/11d9704: dynamic opaque and overlap precede the
//! OpaqueRefractColor0 (11d9835) and OpaqueRefractDepth (11d9a30) copies.
//! Dynamic Opaque Refract Forward (11d9aab) redraws the refractive surfaces.

use super::sky_occluder::{DepthCopy, depth_attachment};
use crate::pipelines::{DEPTH_FORMAT, MapVertex};
use wgpu::BindingResource::{Sampler, TextureView};
use wgpu::util::DeviceExt;

/// csgo_refract:fa6fcfcc. S_USE_REFRACTED_ALPHA excludes S_BLUR and
/// bypasses both tint inputs. Fog parameters are the raw per-view constants.
#[derive(Debug, Clone, Copy)]
pub enum RefractMode<'a> {
    Tinted {
        tint: [f32; 3],
        tint_map: Option<&'a wgpu::TextureView>,
        blur: bool,
    },
    RefractedAlpha {
        eye: [f32; 3],
        color_scale: f32,
        fog_color_bias: [f32; 4],
        fog_scale_max_exponent: [f32; 3],
    },
}

/// Indexed MapVertex triangle list; supply already evaluated material UV offsets.
#[derive(Debug)]
pub struct OpaqueRefractDraw<'a> {
    pub vertices: &'a wgpu::Buffer,
    pub indices: &'a wgpu::Buffer,
    pub range: std::ops::Range<u32>,
    pub world_from_local: glam::Mat4,
    pub clip_from_world: glam::Mat4,
    pub viewport_px: [u32; 4],
    /// FrameBufferCopyRectangle, normalized (min U, min V, max U, max V).
    pub copy_rect: [f32; 4],
    pub uv_scale: [f32; 2],
    pub uv_offset: [f32; 2],
    pub normal: &'a wgpu::TextureView,
    pub secondary_normal: Option<(&'a wgpu::TextureView, [f32; 2])>,
    pub material_sampler: &'a wgpu::Sampler,
    pub refract_scale: f32,
    pub vertex_color: bool,
    pub mode: RefractMode<'a>,
}

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy)]
struct Params {
    clip_from_world: [[f32; 4]; 4],
    world_from_local: [[f32; 4]; 4],
    viewport: [f32; 4],
    rect: [f32; 4],
    uv_transform: [[f32; 2]; 2],
    secondary_scale: [f32; 2],
    refract_scale: f32,
    combos: u32,
    tint: [f32; 4],
    eye_and_scale: [f32; 4],
    fog_color_bias: [f32; 4],
    fog_params: [f32; 4],
}

#[derive(Debug)]
pub struct OpaqueRefractPass {
    pipeline: wgpu::RenderPipeline,
    copy: DepthCopy,
    sampler: wgpu::Sampler,
}

impl OpaqueRefractPass {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("csgo_refract"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/csgo_refract.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Dynamic Opaque Refract Forward"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(MapVertex::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                depth_write_enabled: Some(true),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Filter_MinMagMipLinear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            copy: DepthCopy::new(device, samples),
            sampler,
        }
    }

    /// Supply the immutable resolved color copy, the sampled opaque D32F and
    /// separate writable (loaded scene color, scratch D32F) targets. Both depth
    /// views and the color attachment share extent and sample count. Draws share
    /// the same scene snapshot and depth-test against earlier refractors.
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        opaque_color: &wgpu::TextureView,
        opaque_depth: &wgpu::TextureView,
        targets: (&wgpu::TextureView, &wgpu::TextureView),
        draws: &[OpaqueRefractDraw<'_>],
    ) {
        if draws.is_empty() {
            return;
        }
        let (color, depth) = targets;
        self.copy
            .encode(device, encoder, "OpaqueRefractDepth", opaque_depth, depth);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Dynamic Opaque Refract Forward"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(depth_attachment(depth)),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        let layout = self.pipeline.get_bind_group_layout(0);
        for draw in draws {
            let [x, y, w, h] = draw.viewport_px.map(|v| v as f32);
            let mut params = Params {
                clip_from_world: draw.clip_from_world.to_cols_array_2d(),
                world_from_local: draw.world_from_local.to_cols_array_2d(),
                viewport: [x, y, w.recip(), h.recip()],
                rect: draw.copy_rect,
                uv_transform: [draw.uv_scale, draw.uv_offset],
                refract_scale: draw.refract_scale,
                combos: u32::from(draw.vertex_color),
                ..bytemuck::Zeroable::zeroed()
            };
            // Inactive texture slots share the primary view, never sampled by
            // the inactive variant. Bit positions are the packaged static IDs.
            let mut secondary = draw.normal;
            let mut tint_view = draw.normal;
            if let Some((view, scale)) = draw.secondary_normal {
                params.combos |= 2;
                params.secondary_scale = scale;
                secondary = view;
            }
            match draw.mode {
                RefractMode::Tinted {
                    tint,
                    tint_map,
                    blur,
                } => {
                    params.tint[..3].copy_from_slice(&tint);
                    if let Some(view) = tint_map {
                        params.combos |= 4;
                        tint_view = view;
                    }
                    if blur {
                        params.combos |= 8;
                    }
                }
                RefractMode::RefractedAlpha {
                    eye,
                    color_scale,
                    fog_color_bias,
                    fog_scale_max_exponent,
                } => {
                    params.combos |= 16;
                    params.eye_and_scale = [eye[0], eye[1], eye[2], color_scale];
                    params.fog_color_bias = fog_color_bias;
                    params.fog_params[..3].copy_from_slice(&fog_scale_max_exponent);
                }
            }
            let ubo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("csgo_refract"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("csgo_refract"),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubo.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: TextureView(opaque_color),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: TextureView(draw.normal),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: TextureView(secondary),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: TextureView(tint_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: Sampler(draw.material_sampler),
                    },
                ],
            });
            pass.set_viewport(x, y, w, h, 0.0, 1.0);
            pass.set_bind_group(0, &group, &[]);
            pass.set_vertex_buffer(0, draw.vertices.slice(..));
            pass.set_index_buffer(draw.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(draw.range.clone(), 0, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        gpu::GpuContext,
        post_gpu::{
            sky_occluder::tests::triangle,
            tests::readback_rgba8,
            tests_sao::{HEIGHT, WIDTH, depth_fixture},
        },
    };

    #[test]
    fn opaque_refraction_uses_rect_normal_depth_and_rgb_only_blend() {
        let gpu = GpuContext::new(None).unwrap();
        let device = &gpu.device;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let pass = OpaqueRefractPass::new(device, format, 1);
        let (vertices, indices) = triangle(device);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let source = depth_fixture(&gpu, &mut enc, 1, [1., 16.], [4., 2.], 60);
        let depth = depth_fixture(&gpu, &mut enc, 1, [1., 16.], [2., 1.], 40);
        gpu.queue.submit([enc.finish()]);
        let desc = wgpu::TextureDescriptor {
            label: None,
            size: source.texture().size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        };
        let out = device.create_texture(&desc);
        let view = out.create_view(&wgpu::TextureViewDescriptor::default());
        let upload = |pixels: &[[u8; 4]]| {
            device
                .create_texture_with_data(
                    &gpu.queue,
                    &wgpu::TextureDescriptor {
                        size: wgpu::Extent3d {
                            width: pixels.len() as u32,
                            height: 1,
                            depth_or_array_layers: 1,
                        },
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        ..desc.clone()
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    bytemuck::cast_slice(pixels),
                )
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let scene = upload(&std::array::from_fn::<_, 8, _>(|i| {
            [32 * i as u8, 96, 128, 128]
        }));
        let normal = upload(&[[255, 0, 255, 255]]);
        let half = upload(&[[255, 0, 255, 128]]);
        let second = upload(&[[0, 255, 255, 0]]);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let draw = OpaqueRefractDraw {
            vertices: &vertices,
            indices: &indices,
            range: 0..3,
            world_from_local: glam::Mat4::IDENTITY,
            clip_from_world: glam::Mat4::IDENTITY,
            viewport_px: [56, 32, 8, 32],
            copy_rect: [0.25, 0., 0.75, 1.],
            uv_scale: [1.; 2],
            uv_offset: [0.; 2],
            normal: &normal,
            secondary_normal: None,
            material_sampler: &sampler,
            refract_scale: 0.25,
            vertex_color: false,
            mode: RefractMode::Tinted {
                tint: [1., 0.5, 1.],
                tint_map: None,
                blur: false,
            },
        };
        let render = |draws: &[OpaqueRefractDraw<'_>]| {
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.,
                            g: 0.,
                            b: 0.,
                            a: 0.25,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.encode(device, &mut enc, &scene, &source, (&view, &depth), draws);
            gpu.queue.submit([enc.finish()]);
            let pixels = readback_rgba8(&gpu, &out, WIDTH, HEIGHT);
            [57, 61, 55].map(|x| {
                let i = ((48 * WIDTH + x) * 4) as usize;
                <[u8; 4]>::try_from(&pixels[i..i + 4]).unwrap()
            })
        };
        // At x=57.5: u = .25 + .5 * (1.5/8 + .25) = .46875, texel 3.25.
        let clear = [0, 0, 0, 64];
        assert_eq!(
            render(std::slice::from_ref(&draw)),
            [[104, 48, 128, 64], clear, clear]
        );
        let mut draw = draw;
        draw.normal = &half;
        assert_eq!(render(std::slice::from_ref(&draw))[0], [44, 24, 64, 64]);
        draw.normal = &normal;
        draw.secondary_normal = Some((&second, [1.; 2]));
        draw.vertex_color = true;
        draw.mode = RefractMode::Tinted {
            tint: [0.5; 3],
            tint_map: Some(&normal),
            blur: true,
        };
        assert_eq!(render(std::slice::from_ref(&draw))[0], [72, 0, 128, 64]);
        draw.mode = RefractMode::RefractedAlpha {
            eye: [0.; 3],
            color_scale: 1.,
            fog_color_bias: [0., 0., 0., 0.5],
            fog_scale_max_exponent: [0., 1., 1.],
        };
        assert_eq!(render(&[draw])[0], [18, 24, 32, 64]);
    }
}
