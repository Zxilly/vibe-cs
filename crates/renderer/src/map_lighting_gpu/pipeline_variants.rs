use rayon::prelude::*;

use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT, MapVertex},
};

use super::{
    MapFullPipelines, MapFullSampledPipelines, RopeVertex, SkyEffectVertex,
    pipelines::MapFullColorPipelines,
};

/// Number of non-colour pipelines queued ahead of the unique colour pipelines.
const FIXED: usize = 12;

type PipelineJob<'a> = Box<dyn Fn() -> wgpu::RenderPipeline + Send + Sync + 'a>;

const ADDITIVE_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};
const MULTIPLY_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Dst,
        dst_factor: wgpu::BlendFactor::Zero,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};
const MOD2X_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Dst,
        dst_factor: wgpu::BlendFactor::Src,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};

fn map_color_bias(overlay: bool) -> wgpu::DepthBiasState {
    if overlay {
        wgpu::DepthBiasState {
            constant: -2,
            slope_scale: -1.5,
            clamp: 0.0,
        }
    } else {
        wgpu::DepthBiasState::default()
    }
}

/// Effective (post-normalisation) render state of one `map_full.wgsl` colour pipeline. Two fields
/// with equal specs produce byte-identical `wgpu::RenderPipelineDescriptor`s (label aside).
#[derive(Debug, Clone, Copy, PartialEq)]
struct ColorSpec {
    cull: Option<wgpu::Face>,
    depth_write: bool,
    overlay: bool,
    blend: Option<wgpu::BlendState>,
    alpha_to_coverage: bool,
}

/// Field order of [`MapFullColorPipelines`].
/// `(label, cull, depth_write, blend, alpha_to_coverage)` as requested by a colour field.
type ColorField = (
    &'static str,
    Option<wgpu::Face>,
    bool,
    Option<wgpu::BlendState>,
    bool,
);

const COLOR_FIELDS: [ColorField; 12] = [
    (
        "map-full-opaque-front",
        Some(wgpu::Face::Back),
        true,
        None,
        false,
    ),
    ("map-full-opaque-double", None, true, None, false),
    (
        "map-full-cutout-front",
        Some(wgpu::Face::Back),
        true,
        None,
        false,
    ),
    ("map-full-cutout-double", None, true, None, false),
    (
        "map-full-cutout-a2c-front",
        Some(wgpu::Face::Back),
        true,
        None,
        true,
    ),
    ("map-full-cutout-a2c-double", None, true, None, true),
    (
        "map-full-blend",
        None,
        false,
        Some(wgpu::BlendState::ALPHA_BLENDING),
        false,
    ),
    (
        "map-full-additive",
        None,
        false,
        Some(ADDITIVE_BLEND),
        false,
    ),
    (
        "map-full-multiply",
        None,
        false,
        Some(MULTIPLY_BLEND),
        false,
    ),
    ("map-full-mod2x", None, false, Some(MOD2X_BLEND), false),
    (
        "map-full-water",
        None,
        false,
        Some(wgpu::BlendState::ALPHA_BLENDING),
        false,
    ),
    (
        "map-full-glass",
        None,
        false,
        Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        false,
    ),
];

/// Unique colour pipeline specs for `samples` plus, per `[world, overlay]` set, the index of the
/// unique spec backing each [`MapFullColorPipelines`] field.
fn unique_color_specs(samples: u32) -> (Vec<(String, ColorSpec)>, [[usize; 12]; 2]) {
    let mut unique: Vec<(String, ColorSpec)> = Vec::new();
    let mut index = [[0_usize; 12]; 2];
    for (set, overlay) in [false, true].into_iter().enumerate() {
        for (field, (label, cull, depth_write, blend, a2c)) in COLOR_FIELDS.into_iter().enumerate()
        {
            let spec = ColorSpec {
                cull,
                depth_write: depth_write && !overlay,
                overlay,
                blend,
                alpha_to_coverage: a2c && samples > 1,
            };
            index[set][field] = unique
                .iter()
                .position(|(_, s)| *s == spec)
                .unwrap_or_else(|| {
                    let label = if overlay {
                        format!("{label}-overlay")
                    } else {
                        label.to_owned()
                    };
                    unique.push((label, spec));
                    unique.len() - 1
                });
        }
    }
    (unique, index)
}

fn color_set(row: &[usize; 12], built: &[wgpu::RenderPipeline]) -> MapFullColorPipelines {
    let p = |field: usize| built[row[field]].clone();
    MapFullColorPipelines {
        opaque_front: p(0),
        opaque_double: p(1),
        cutout_front: p(2),
        cutout_double: p(3),
        cutout_a2c_front: p(4),
        cutout_a2c_double: p(5),
        blend: p(6),
        additive: p(7),
        multiply: p(8),
        mod2x: p(9),
        water: p(10),
        glass: p(11),
    }
}

impl MapFullPipelines {
    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        let resolved = gpu.resolve_sample_count(samples);
        if let Some(variant) = self.compile_variant_if_missing(gpu, resolved) {
            self.insert_variant(resolved, variant);
        }
    }

    /// Compiles the variant for an already-resolved sample count unless it already exists.
    pub(crate) fn compile_variant_if_missing(
        &self,
        gpu: &GpuContext,
        resolved: u32,
    ) -> Option<MapFullSampledPipelines> {
        (!self.variants.contains_key(&resolved)).then(|| self.compile_variant(gpu, resolved))
    }

    pub(crate) fn insert_variant(&mut self, resolved: u32, variant: MapFullSampledPipelines) {
        self.variants.insert(resolved, variant);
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

        let make_depth_prepass = |label: &str, cull_mode: Option<wgpu::Face>, cutout: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.map_depth_pl),
                vertex: wgpu::VertexState {
                    module: &self.map_full_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(MapVertex::LAYOUT)],
                },
                fragment: cutout.then(|| wgpu::FragmentState {
                    module: &self.map_full_shader,
                    entry_point: Some("fs_depth_cutout"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[],
                }),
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

        let make_map = |label: &str, spec: ColorSpec, depth_compare: wgpu::CompareFunction| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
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
                        blend: spec.blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: spec.cull,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(spec.depth_write),
                    depth_compare: Some(depth_compare),
                    stencil: wgpu::StencilState::default(),
                    bias: map_color_bias(spec.overlay),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: spec.alpha_to_coverage,
                },
                multiview_mask: None,
                cache,
            })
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

        let make_ropes = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ambient-ropes-pipe"),
                layout: Some(&self.rope_pl),
                vertex: wgpu::VertexState {
                    module: &self.rope_shader,
                    entry_point: Some("vs_rope"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(RopeVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.rope_shader,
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
            })
        };

        let make_particles = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
            })
        };

        let (unique, index) = unique_color_specs(samples);
        let make_map = &make_map;
        let make_sky_fx = &make_sky_fx;
        let make_depth_prepass = &make_depth_prepass;
        let prepass_front_spec = ColorSpec {
            cull: Some(wgpu::Face::Back),
            depth_write: false,
            overlay: false,
            blend: None,
            alpha_to_coverage: false,
        };
        let prepass_double_spec = ColorSpec {
            cull: None,
            ..prepass_front_spec
        };
        let mut jobs: Vec<PipelineJob<'_>> = vec![
            Box::new(|| {
                make_depth_prepass("map-depth-prepass-front", Some(wgpu::Face::Back), false)
            }),
            Box::new(|| make_depth_prepass("map-depth-prepass-double", None, false)),
            Box::new(|| {
                make_depth_prepass(
                    "map-depth-prepass-cutout-front",
                    Some(wgpu::Face::Back),
                    true,
                )
            }),
            Box::new(|| make_depth_prepass("map-depth-prepass-cutout-double", None, true)),
            Box::new(move || {
                make_map(
                    "map-full-opaque-front-earlyz",
                    prepass_front_spec,
                    wgpu::CompareFunction::LessEqual,
                )
            }),
            Box::new(move || {
                make_map(
                    "map-full-opaque-double-earlyz",
                    prepass_double_spec,
                    wgpu::CompareFunction::LessEqual,
                )
            }),
            Box::new(|| make_sky_fx("sky-fx-trans", wgpu::BlendState::ALPHA_BLENDING, true)),
            Box::new(|| make_sky_fx("sky-fx-add", ADDITIVE_BLEND, true)),
            Box::new(|| {
                make_sky_fx(
                    "sky-fx-trans-nodepth",
                    wgpu::BlendState::ALPHA_BLENDING,
                    false,
                )
            }),
            Box::new(|| make_sky_fx("sky-fx-add-nodepth", ADDITIVE_BLEND, false)),
            Box::new(&make_ropes),
            Box::new(&make_particles),
        ];
        for (label, spec) in &unique {
            jobs.push(Box::new(move || {
                make_map(label, *spec, wgpu::CompareFunction::LessEqual)
            }));
        }
        // `wgpu::Device` / `PipelineCache` are `Send + Sync`: compile every unique descriptor
        // concurrently (Naga SPIR-V lowering + driver compile dominate startup).
        let built: Vec<wgpu::RenderPipeline> = jobs.par_iter().map(|job| job()).collect();
        tracing::debug!(
            samples,
            unique_color = unique.len(),
            total = built.len(),
            "compiled map_full pipeline variant (deduplicated identical descriptors)"
        );
        let colors = &built[FIXED..];
        let [
            prepass_front,
            prepass_double,
            prepass_cutout_front,
            prepass_cutout_double,
            opaque_front_prepassed,
            opaque_double_prepassed,
            fx_trans,
            fx_add,
            fx_trans_nd,
            fx_add_nd,
            ropes,
            particles,
        ] = std::array::from_fn(|i| built[i].clone());
        let world = color_set(&index[0], colors);
        MapFullSampledPipelines {
            depth_prepass_front: prepass_front,
            depth_prepass_double: prepass_double,
            depth_prepass_cutout_front: prepass_cutout_front,
            depth_prepass_cutout_double: prepass_cutout_double,
            opaque_front: world.opaque_front,
            opaque_double: world.opaque_double,
            opaque_front_prepassed,
            opaque_double_prepassed,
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
            overlay: color_set(&index[1], colors),
            sky_effect_translucent: fx_trans,
            sky_effect_additive: fx_add,
            sky_effect_translucent_no_depth: fx_trans_nd,
            sky_effect_additive_no_depth: fx_add_nd,
            ambient_ropes: ropes,
            ambient_particles: particles,
            ambient_glow: self.spritecard.create(device, samples),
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

    #[test]
    fn identical_color_descriptors_are_compiled_once() {
        let (unique_1x, index_1x) = unique_color_specs(1);
        assert_eq!(unique_1x.len(), 14, "24 colour fields -> 14 unique at 1x");
        let (unique_4x, index_4x) = unique_color_specs(4);
        assert_eq!(unique_4x.len(), 18, "24 colour fields -> 18 unique at 4x");
        for index in [index_1x, index_4x] {
            for row in index {
                assert_eq!(row[0], row[2], "opaque_front == cutout_front");
                assert_eq!(row[1], row[3], "opaque_double == cutout_double");
                assert_eq!(row[6], row[10], "blend == water");
                assert_ne!(
                    row[6], row[11],
                    "glass adds radiance before destination attenuation"
                );
                assert_ne!(row[6], row[7]);
            }
            assert!(
                index[0].iter().all(|i| !index[1].contains(i)),
                "overlay never aliases world"
            );
        }
        assert_eq!(index_1x[0][4], index_1x[0][0], "a2c is inert at 1x");
        assert_ne!(index_4x[0][4], index_4x[0][0], "a2c stays distinct at 4x");
        for (_, spec) in &unique_4x {
            assert!(!(spec.overlay && spec.depth_write));
        }
    }
}
