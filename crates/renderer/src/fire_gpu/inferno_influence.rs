//! Early Inferno Influence & Upscale Pass (`inferno:7acbf73d`, audit item #8).
//!
//! Scheduled right after `#6` depth prepass and `#7` Hi-Z depth pyramid (before opaque and
//! translucent color passes) to evaluate up to 64 active flame sites per field into a
//! half-resolution RGBA16F influence surface, then upscaled onto HDR color.

use super::pipeline::FIELD_BLEND;
use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

// Overlapping fields retain the strongest loss in each channel.
const MAX_LOSS: wgpu::BlendComponent = wgpu::BlendComponent {
    src_factor: wgpu::BlendFactor::One,
    dst_factor: wgpu::BlendFactor::One,
    operation: wgpu::BlendOperation::Max,
};

pub(super) struct InfernoInfluencePipelines {
    influence_1x: wgpu::RenderPipeline,
    influence_msaa: wgpu::RenderPipeline,
    upscale: wgpu::RenderPipeline,
    influence_1x_bgl: wgpu::BindGroupLayout,
    influence_msaa_bgl: wgpu::BindGroupLayout,
    upscale_bgl: wgpu::BindGroupLayout,
}

impl InfernoInfluencePipelines {
    pub(super) fn new(
        gpu: &GpuContext,
        field_bgl: &wgpu::BindGroupLayout,
        sample_count: u32,
    ) -> Self {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("inferno-influence-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../shaders/fire_environment.wgsl"),
                    include_str!("../shaders/inferno_influence.wgsl")
                )
                .into(),
            ),
        });

        let make_influence_bgl = |label, depth_binding, multisampled| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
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
                        binding: depth_binding,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled,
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
            })
        };

        let influence_1x_bgl = make_influence_bgl("inferno-influence-1x-bgl", 1, false);
        let influence_msaa_bgl = make_influence_bgl("inferno-influence-msaa-bgl", 4, true);

        let upscale_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("inferno-upscale-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let make_influence_pipe = |label, bgl: &wgpu::BindGroupLayout, entry| {
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(bgl), Some(field_bgl)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(wgpu::BlendState {
                            color: MAX_LOSS,
                            alpha: MAX_LOSS,
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };

        let influence_1x = make_influence_pipe(
            "inferno-influence-1x",
            &influence_1x_bgl,
            "fs_inferno_influence_1x",
        );
        let influence_msaa = make_influence_pipe(
            "inferno-influence-msaa",
            &influence_msaa_bgl,
            "fs_inferno_influence_msaa",
        );

        let upscale_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("inferno-upscale-pl"),
            bind_group_layouts: &[Some(&upscale_bgl)],
            immediate_size: 0,
        });
        let upscale = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("inferno-upscale"),
            layout: Some(&upscale_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: resolved_samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_inferno_upscale"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(FIELD_BLEND),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });

        Self {
            influence_1x,
            influence_msaa,
            upscale,
            influence_1x_bgl,
            influence_msaa_bgl,
            upscale_bgl,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_influence(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_buf: &wgpu::Buffer,
        scene_depth_view: &wgpu::TextureView,
        depth_multisampled: bool,
        fire_noise_view: &wgpu::TextureView,
        linear_repeat: &wgpu::Sampler,
        field_bgs: &[wgpu::BindGroup],
        active_field_count: usize,
        influence_view: &wgpu::TextureView,
        viewport: (u32, u32, u32, u32),
    ) {
        if active_field_count == 0 {
            return;
        }
        let (bgl, depth_binding, pipeline) = if depth_multisampled {
            (&self.influence_msaa_bgl, 4, &self.influence_msaa)
        } else {
            (&self.influence_1x_bgl, 1, &self.influence_1x)
        };
        let frame_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("inferno-influence-frame-bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: depth_binding,
                    resource: wgpu::BindingResource::TextureView(scene_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(fire_noise_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(linear_repeat),
                },
            ],
        });

        let (x, y, w, h) = viewport;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("inferno-influence-early-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: influence_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, w, h);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &frame_bg, &[]);
        for bg in field_bgs.iter().take(active_field_count) {
            pass.set_bind_group(1, bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    pub(super) fn create_upscale_bg(
        &self,
        device: &wgpu::Device,
        influence_view: &wgpu::TextureView,
        linear_clamp: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("inferno-upscale-bg"),
            layout: &self.upscale_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(influence_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(linear_clamp),
                },
            ],
        })
    }

    pub(super) fn render_upscale<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        upscale_bg: &'a wgpu::BindGroup,
    ) {
        pass.set_pipeline(&self.upscale);
        pass.set_bind_group(0, upscale_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl super::GroundFireSystem {
    /// True when one or more active molotov/incendiary ground fields need early inferno influence.
    #[must_use]
    pub fn has_inferno_fields(&self) -> bool {
        self.active_field_count > 0
    }

    /// Caches the upscale bind group for `influence_view` prior to frame encoding.
    pub fn prepare_inferno_upscale(
        &mut self,
        device: &wgpu::Device,
        influence_view: &wgpu::TextureView,
    ) {
        if self.active_field_count > 0 {
            self.prepared_inferno_upscale_bg = Some(self.inferno_influence.create_upscale_bg(
                device,
                influence_view,
                &self.pipelines.linear_clamp,
            ));
        } else {
            self.prepared_inferno_upscale_bg = None;
        }
    }

    /// CS2 slot #8: evaluates active inferno ground fields into the half-resolution
    /// `influence_view` right after `#6` depth prepass and `#7` Hi-Z depth pyramid.
    pub fn encode_inferno_influence(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene_depth_view: &wgpu::TextureView,
        depth_multisampled: bool,
        influence_view: &wgpu::TextureView,
        viewport: (u32, u32, u32, u32),
    ) {
        if self.active_field_count == 0 {
            return;
        }
        self.inferno_influence.encode_influence(
            device,
            encoder,
            &self.frame_buf,
            scene_depth_view,
            depth_multisampled,
            &self.pipelines.fire_noise_view,
            &self.pipelines.linear_repeat,
            &self.field_bgs,
            self.active_field_count,
            influence_view,
            viewport,
        );
    }

    /// Upscales and composites the precomputed half-resolution inferno influence onto HDR color.
    pub fn render_inferno_upscale<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.active_field_count == 0 {
            return;
        }
        if let Some(bg) = &self.prepared_inferno_upscale_bg {
            self.inferno_influence.render_upscale(pass, bg);
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use crate::{
        camera::{look_at_rh, perspective_rh},
        fire_gpu::{FireKind, GroundFireInput, GroundFireSystem},
        fx_gpu::FxRenderParams,
        gpu::{
            GpuContext, pollster_block_on,
            test_textures::{read_texture, texture},
        },
        pipelines::{DEPTH_FORMAT, HDR_FORMAT},
        smoke_gpu::f16_to_f32,
    };

    #[test]
    fn early_inferno_scales_ground_colors_and_preserves_alpha() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let device = &gpu.device;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut fire = GroundFireSystem::new_procedural(&gpu, 1);
        let age = 0.35;
        fire.update(
            &[GroundFireInput {
                id: 1,
                kind: FireKind::Molotov,
                origin_source: [0.0, 0.0, 0.0],
                impact_velocity: None,
                flames_source: [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0]]
                    .into_iter()
                    .map(|position| crate::RenderFireCell {
                        position,
                        birth_sec: 0.0,
                    })
                    .collect(),
                radius: 95.0,
                age_sec: age,
                duration_sec: 7.0,
                alpha: 1.0,
            }],
            None,
            age,
        );
        let (rw, rh) = (32u32, 32u32);
        let mk_tex = |label, w, h, format, usage| {
            texture(&gpu, label, [w, h], 1, format, usage)
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let rt_bind = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let depth_view = mk_tex("test-inferno-depth", rw, rh, DEPTH_FORMAT, rt_bind);
        let influence_view = mk_tex(
            "test-inferno-influence",
            rw / 2,
            rh / 2,
            HDR_FORMAT,
            rt_bind,
        );
        let hdr_view = mk_tex(
            "test-inferno-hdr",
            rw,
            rh,
            HDR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );

        // A constant depth target viewed from above is a horizontal ground plane.
        let eye = Vec3::Y * 180.0;
        let view_proj = perspective_rh(60.0_f32.to_radians(), 1.0, 4.0, 4000.0)
            * look_at_rh(eye, Vec3::ZERO, -Vec3::Z);
        let params = FxRenderParams {
            view_proj,
            eye_pos: eye,
            camera_right: Vec3::X,
            camera_up: -Vec3::Z,
            sun_dir: Vec3::Y,
            sun_color: Vec3::ONE,
            sky_color: Vec3::ONE,
            ground_color: Vec3::ONE,
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            z_near: 4.0,
            z_far: 4000.0,
            viewport_width: rw,
            viewport_height: rh,
            time_sec: age,
            soft_depth_enabled: true,
        };
        fire.prepare(
            device,
            &gpu.queue,
            &params,
            view_proj.inverse(),
            [0.0, 0.0, 32.0, 32.0],
            Some(&depth_view),
            None,
        );
        fire.prepare_inferno_upscale(device, &influence_view);
        assert!(fire.has_inferno_fields());

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let _prepass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-depth-prepass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(view_proj.project_point3(Vec3::ZERO).z),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
        }
        fire.encode_inferno_influence(
            device,
            &mut encoder,
            &depth_view,
            false,
            &influence_view,
            (0, 0, rw / 2, rh / 2),
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-inferno-upscale-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 1.0,
                            g: 0.5,
                            b: 0.0,
                            a: 0.25,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            fire.render_inferno_upscale(&mut pass);
        }
        gpu.queue.submit(Some(encoder.finish()));
        let pixels = read_texture::<[u16; 4]>(&gpu, hdr_view.texture());
        if let Some(err) = pollster_block_on(scope.pop()) {
            panic!("early inferno influence/upscale failed validation: {err:?}");
        }
        // Neutral noise and full fuel, before charring. Never add light into a zero channel.
        let [r, g, b, a] = pixels[16 * 32 + 16].map(f16_to_f32);
        assert!((r - 0.65 * 0.875).abs() < 0.002, "red {r}");
        assert!((g - 0.5 * 0.65 * 0.81).abs() < 0.002, "green {g}");
        assert_eq!([b, a], [0.0, 0.25]);
        assert_eq!(pixels[0].map(f16_to_f32), [1.0, 0.5, 0.0, 0.25]);
    }
}
