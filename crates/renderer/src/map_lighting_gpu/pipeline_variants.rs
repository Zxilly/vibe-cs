use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT, MapVertex},
};

use super::{
    MapFullPipelines, MapFullSampledPipelines, RopeVertex, SkyEffectVertex,
    pipelines::MapFullColorPipelines,
};

fn map_color_bias(overlay: bool) -> wgpu::DepthBiasState {
    if overlay {
        wgpu::DepthBiasState { constant: -2, slope_scale: -1.5, clamp: 0.0 }
    } else {
        wgpu::DepthBiasState::default()
    }
}

impl MapFullPipelines {
    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        let resolved = gpu.resolve_sample_count(samples);
        if self.variants.contains_key(&resolved) {
            return;
        }
        let variant = self.compile_variant(gpu, resolved);
        self.variants.insert(resolved, variant);
        gpu.persist_pipeline_cache();
    }

    pub fn variant(&self, samples: u32) -> &MapFullSampledPipelines {
        self.variants
            .get(&samples)
            .or_else(|| self.variants.values().next())
            .expect("at least one MapFullPipelines variant compiled")
    }

    fn compile_variant(&self, gpu: &GpuContext, samples: u32) -> MapFullSampledPipelines {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        let make_depth_prepass = |label: &str, cull_mode: Option<wgpu::Face>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.map_full_pl),
                vertex: wgpu::VertexState {
                    module: &self.map_full_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(MapVertex::LAYOUT)],
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache,
            })
        };

        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let multiply_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let mod2x_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Src,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };

        let make_color_pipelines = |overlay: bool| {
            let make_map = |label: &str,
                            cull_mode: Option<wgpu::Face>,
                            depth_write: bool,
                            blend: Option<wgpu::BlendState>,
                            a2c: bool| {
                let label = if overlay { format!("{label}-overlay") } else { label.to_owned() };
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(&label),
                    layout: Some(&self.map_full_pl),
                    vertex: wgpu::VertexState {
                        module: &self.map_full_shader,
                        entry_point: Some("vs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[Some(MapVertex::LAYOUT)],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.map_full_shader,
                        entry_point: Some("fs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(depth_write && !overlay),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: map_color_bias(overlay),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        mask: !0,
                        alpha_to_coverage_enabled: a2c && samples > 1,
                    },
                    multiview_mask: None,
                    cache,
                })
            };
            MapFullColorPipelines {
                opaque_front: make_map("map-full-opaque-front", Some(wgpu::Face::Back), true, None, false),
                opaque_double: make_map("map-full-opaque-double", None, true, None, false),
                cutout_front: make_map("map-full-cutout-front", Some(wgpu::Face::Back), true, None, false),
                cutout_double: make_map("map-full-cutout-double", None, true, None, false),
                cutout_a2c_front: make_map("map-full-cutout-a2c-front", Some(wgpu::Face::Back), true, None, true),
                cutout_a2c_double: make_map("map-full-cutout-a2c-double", None, true, None, true),
                blend: make_map("map-full-blend", None, false, Some(wgpu::BlendState::ALPHA_BLENDING), false),
                additive: make_map("map-full-additive", None, false, Some(additive_blend), false),
                multiply: make_map("map-full-multiply", None, false, Some(multiply_blend), false),
                mod2x: make_map("map-full-mod2x", None, false, Some(mod2x_blend), false),
                water: make_map("map-full-water", None, false, Some(wgpu::BlendState::ALPHA_BLENDING), false),
                glass: make_map("map-full-glass", None, false, Some(wgpu::BlendState::ALPHA_BLENDING), false),
            }
        };

        let make_sky_fx = |label: &str, blend: wgpu::BlendState, depth_test: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.sky_effect_pl),
                vertex: wgpu::VertexState {
                    module: &self.sky_shader,
                    entry_point: Some("vs_sky_effect"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(SkyEffectVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.sky_shader,
                    entry_point: Some("fs_sky_effect"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(if depth_test {
                        wgpu::CompareFunction::LessEqual
                    } else {
                        wgpu::CompareFunction::Always
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache,
            })
        };

        let ambient_ropes = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ambient-ropes-pipe"),
            layout: Some(&self.rope_pl),
            vertex: wgpu::VertexState {
                module: &self.sky_shader,
                entry_point: Some("vs_rope"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(RopeVertex::LAYOUT)],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.sky_shader,
                entry_point: Some("fs_rope"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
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
            multiview_mask: None,
            cache,
        });

        let ambient_particles = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ambient-particles-pipe"),
            layout: Some(&self.ambient_particle_pl),
            vertex: wgpu::VertexState {
                module: &self.sky_shader,
                entry_point: Some("vs_ambient_particle"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.sky_shader,
                entry_point: Some("fs_ambient_particle"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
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
            multiview_mask: None,
            cache,
        });

        let world = make_color_pipelines(false);
        MapFullSampledPipelines {
            depth_prepass_front: make_depth_prepass("map-depth-prepass-front", Some(wgpu::Face::Back)),
            depth_prepass_double: make_depth_prepass("map-depth-prepass-double", None),
            opaque_front: world.opaque_front,
            opaque_double: world.opaque_double,
            cutout_front: world.cutout_front,
            cutout_double: world.cutout_double,
            cutout_a2c_front: world.cutout_a2c_front,
            cutout_a2c_double: world.cutout_a2c_double,
            blend: world.blend,
            additive: world.additive,
            multiply: world.multiply,
            mod2x: world.mod2x,
            water: world.water,
            glass: world.glass,
            overlay: make_color_pipelines(true),
            sky_effect_translucent: make_sky_fx("sky-fx-trans", wgpu::BlendState::ALPHA_BLENDING, true),
            sky_effect_additive: make_sky_fx("sky-fx-add", additive_blend, true),
            sky_effect_translucent_no_depth: make_sky_fx("sky-fx-trans-nodepth", wgpu::BlendState::ALPHA_BLENDING, false),
            sky_effect_additive_no_depth: make_sky_fx("sky-fx-add-nodepth", additive_blend, false),
            ambient_ropes,
            ambient_particles,
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_overlay_color_has_negative_depth_bias() {
        let overlay = map_color_bias(true);
        assert_eq!(overlay.constant, -2);
        assert_eq!(overlay.slope_scale, -1.5);
        assert_eq!(overlay.clamp, 0.0);

        let world = map_color_bias(false);
        assert_eq!(world.constant, 0);
        assert_eq!(world.slope_scale, 0.0);
        let shader = include_str!("../shaders/map_full.wgsl");
        assert!(!shader.contains("mat.alpha_params.w"));
        assert!(!shader.contains("clip.z = clip.z -"));
    }
}
