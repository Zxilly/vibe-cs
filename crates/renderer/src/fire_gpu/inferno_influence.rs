//! Early Inferno Influence & Upscale Pass (`inferno:7acbf73d`, audit item #8).
//!
//! Scheduled right after `#6` depth prepass and `#7` Hi-Z depth pyramid (before opaque and
//! translucent color passes) to evaluate up to 64 active flame sites per field into a
//! half-resolution RGBA16F influence surface, then upscaled onto HDR color.

use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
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
                include_str!("../shaders/inferno_influence.wgsl").into(),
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
                            view_dimension: wgpu::TextureViewDimension::D3,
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
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
        noise_3d_view: &wgpu::TextureView,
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
                    resource: wgpu::BindingResource::TextureView(noise_3d_view),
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
    #[allow(clippy::too_many_arguments)]
    pub fn encode_inferno_influence(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene_depth_view: &wgpu::TextureView,
        depth_multisampled: bool,
        smoke_noise_3d_view: Option<&wgpu::TextureView>,
        influence_view: &wgpu::TextureView,
        viewport: (u32, u32, u32, u32),
    ) {
        if self.active_field_count == 0 {
            return;
        }
        let noise_view = smoke_noise_3d_view.unwrap_or(&self.pipelines.fallback_noise_3d_view);
        self.inferno_influence.encode_influence(
            device,
            encoder,
            &self.frame_buf,
            scene_depth_view,
            depth_multisampled,
            noise_view,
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
        gpu::{GpuContext, pollster_block_on},
        pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    };

    #[test]
    fn early_inferno_influence_and_upscale_execute_without_validation_errors() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let device = &gpu.device;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut fire = GroundFireSystem::new_procedural(&gpu, 1);
        fire.update(
            &[GroundFireInput {
                id: 1,
                kind: FireKind::Molotov,
                origin_source: [0.0, 0.0, 0.0],
                flames_source: vec![[0.0, 0.0, 0.0], [20.0, 0.0, 0.0]],
                radius: 95.0,
                age_sec: 1.5,
                duration_sec: 7.0,
                alpha: 1.0,
            }],
            None,
            None,
            1.5,
        );
        let (rw, rh) = (32u32, 32u32);
        let mk_tex = |label, w, h, format, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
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
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );

        let view_proj = perspective_rh(60.0_f32.to_radians(), 1.0, 4.0, 4000.0)
            * look_at_rh(Vec3::new(0.0, 64.0, 120.0), Vec3::ZERO, Vec3::Y);
        let params = FxRenderParams {
            view_proj,
            eye_pos: Vec3::new(0.0, 64.0, 120.0),
            camera_right: Vec3::X,
            camera_up: Vec3::Y,
            sun_dir: Vec3::Y,
            sun_color: Vec3::ONE,
            sky_color: Vec3::ONE,
            ground_color: Vec3::ONE,
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            z_near: 4.0,
            z_far: 4000.0,
            viewport_width: rw,
            viewport_height: rh,
            time_sec: 1.5,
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
                        load: wgpu::LoadOp::Clear(0.5),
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
            None,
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
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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
            fire.render_sprites(&mut pass);
        }
        gpu.queue.submit(Some(encoder.finish()));
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        if let Some(err) = pollster_block_on(scope.pop()) {
            panic!("early inferno influence/upscale failed validation: {err:?}");
        }
    }
}
