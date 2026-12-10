//! Unified precompiled `wgpu::RenderPipeline` registry backed by persistent disk `PipelineCache`.
//!
//! Owns the single production pipeline set for:
//! - Full Source 2 map shading, 3D skybox effects, and ambient ropes (`MapFullPipelines`)
//! - Full Source 2 character/weapon PBR + viewmodel self-shadow (`ActorPbrPipelines`)
//! - Shared `@group(3)` dynamic shadow sampling layout (`create_shadow_sample_bgl`)
//! - 2D BC6H sky backdrop (`sky.wgsl`), dynamic overlay primitives (`primitives.wgsl`), and
//!   opaque-depth copy for water refraction/SSR.

mod depth;
mod types;

use std::{collections::HashMap, time::Instant};

use crate::engine::RenderQuality;

use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    gpu::GpuContext,
    map_lighting_gpu::MapFullPipelines,
    shadows_gpu::create_shadow_sample_bgl,
};

use self::depth::{create_depth_copy_pipeline, create_depth_resolve_msaa_pipeline};
pub use self::types::{
    DEPTH_FORMAT, HDR_FORMAT, MapVertex, OPAQUE_DEPTH_COPY_FORMAT, PostUniforms, PrimVertex,
    PrimitiveFrameUniforms, SkyUniforms,
};

/// Sample-count-specific sky backdrop & overlay primitive pipelines.
#[derive(Debug)]
pub struct SampledPipelines {
    pub sky: wgpu::RenderPipeline,
    pub prim_opaque: wgpu::RenderPipeline,
    pub prim_alpha: wgpu::RenderPipeline,
}

/// Complete unified set of precompiled render pipelines and bind-group layouts (1x/2x/4x MSAA).
pub struct PipelineSet {
    pub shadow_sample_bgl: wgpu::BindGroupLayout,
    pub map_full: MapFullPipelines,
    pub actor_pbr: ActorPbrPipelines,

    pub sky_bgl: wgpu::BindGroupLayout,
    pub prim_bgl: wgpu::BindGroupLayout,
    pub depth_copy_msaa_bgl: wgpu::BindGroupLayout,
    pub depth_copy_single_bgl: wgpu::BindGroupLayout,
    pub depth_copy_msaa: wgpu::RenderPipeline,
    pub depth_copy_single: wgpu::RenderPipeline,
    pub depth_resolve_msaa: wgpu::RenderPipeline,

    sky_shader: wgpu::ShaderModule,
    prim_shader: wgpu::ShaderModule,
    sky_pl: wgpu::PipelineLayout,
    prim_pl: wgpu::PipelineLayout,

    variants: HashMap<u32, SampledPipelines>,
    pub compile_ms: f64,
}

impl std::fmt::Debug for PipelineSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipelineSet")
            .field("compile_ms", &self.compile_ms)
            .finish_non_exhaustive()
    }
}

impl PipelineSet {
    pub fn new(gpu: &GpuContext) -> Self {
        let start = Instant::now();
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        let shadow_sample_bgl = create_shadow_sample_bgl(device);
        // Naga WGSL parse/validate of the uber-shaders dominates; build them concurrently.
        let ((map_full, actor_pbr), (sky_shader, prim_shader)) = rayon::join(
            || {
                rayon::join(
                    || MapFullPipelines::new_uncompiled(gpu, &shadow_sample_bgl),
                    || ActorPbrPipelines::new_uncompiled(gpu, &shadow_sample_bgl),
                )
            },
            || {
                rayon::join(
                    || {
                        device.create_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("sky-backdrop-shader"),
                            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/sky.wgsl").into()),
                        })
                    },
                    || {
                        device.create_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("primitives-shader"),
                            source: wgpu::ShaderSource::Wgsl(
                                include_str!("../shaders/primitives.wgsl").into(),
                            ),
                        })
                    },
                )
            },
        );

        let sky_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky-bgl"),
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
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let sky_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky-pl"),
            bind_group_layouts: &[Some(&sky_bgl)],
            immediate_size: 0,
        });

        let prim_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("prim-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let prim_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("prim-pl"),
            bind_group_layouts: &[Some(&prim_bgl)],
            immediate_size: 0,
        });

        let (depth_copy_msaa_bgl, depth_copy_msaa) =
            create_depth_copy_pipeline(device, cache, "depth-copy-msaa", true);
        let (depth_copy_single_bgl, depth_copy_single) =
            create_depth_copy_pipeline(device, cache, "depth-copy-single", false);
        let depth_resolve_msaa =
            create_depth_resolve_msaa_pipeline(device, cache, &depth_copy_msaa_bgl);

        let mut set = Self {
            shadow_sample_bgl,
            map_full,
            actor_pbr,
            sky_bgl,
            prim_bgl,
            depth_copy_msaa_bgl,
            depth_copy_single_bgl,
            depth_copy_msaa,
            depth_copy_single,
            depth_resolve_msaa,
            sky_shader,
            prim_shader,
            sky_pl,
            prim_pl,
            variants: HashMap::new(),
            compile_ms: 0.0,
        };
        // Compile the MSAA variant the default render quality actually uses (1x) instead of the
        // adapter maximum; other counts compile lazily through `ensure_variant`.
        let initial_samples =
            gpu.resolve_sample_count(RenderQuality::default().effective_msaa_samples());
        set.compile_variant_if_missing(gpu, initial_samples);
        let compile_ms = start.elapsed().as_secs_f64() * 1000.0;
        set.compile_ms = compile_ms;
        tracing::info!(
            compile_ms = format!("{compile_ms:.1}"),
            samples = initial_samples,
            "compiled all unified native wgpu render pipelines"
        );
        set
    }

    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        if self.compile_variant_if_missing(gpu, samples) {
            gpu.persist_pipeline_cache();
        }
    }

    pub(crate) fn compile_variant_if_missing(&mut self, gpu: &GpuContext, samples: u32) -> bool {
        let resolved = gpu.resolve_sample_count(samples);
        let this = &*self;
        let (map_variant, (actor_variant, sampled)) = rayon::join(
            || this.map_full.compile_variant_if_missing(gpu, resolved),
            || {
                rayon::join(
                    || this.actor_pbr.compile_variant_if_missing(gpu, resolved),
                    || (!this.variants.contains_key(&resolved)).then(|| this.compile_variant(gpu, resolved)),
                )
            },
        );
        let compiled = map_variant.is_some() || actor_variant.is_some() || sampled.is_some();
        if let Some(variant) = map_variant {
            self.map_full.insert_variant(resolved, variant);
        }
        if let Some(variant) = actor_variant {
            self.actor_pbr.insert_variant(resolved, variant);
        }
        if let Some(variant) = sampled {
            self.variants.insert(resolved, variant);
        }
        compiled
    }
    #[must_use]
    pub fn variant(&self, samples: u32) -> &SampledPipelines {
        self.variants
            .get(&samples)
            .or_else(|| self.variants.values().next())
            .expect("at least one pipeline variant compiled")
    }

    fn compile_variant(&self, gpu: &GpuContext, samples: u32) -> SampledPipelines {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        let sky = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky-backdrop-pipeline"),
            layout: Some(&self.sky_pl),
            vertex: wgpu::VertexState {
                module: &self.sky_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.sky_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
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

        let make_prim_pipeline =
            |label: &str, depth_write: bool, blend: Option<wgpu::BlendState>| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&self.prim_pl),
                    vertex: wgpu::VertexState {
                        module: &self.prim_shader,
                        entry_point: Some("vs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[Some(PrimVertex::LAYOUT)],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.prim_shader,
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
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(depth_write),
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

        let prim_opaque = make_prim_pipeline("prim-opaque", true, None);
        let prim_alpha =
            make_prim_pipeline("prim-alpha", false, Some(wgpu::BlendState::ALPHA_BLENDING));

        SampledPipelines {
            sky,
            prim_opaque,
            prim_alpha,
        }
    }
}
