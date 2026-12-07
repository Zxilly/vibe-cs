//! Unified precompiled `wgpu::RenderPipeline` registry backed by persistent disk `PipelineCache`.
//!
//! Owns the single production pipeline set for:
//! - Full Source 2 map shading, 3D skybox effects, and ambient ropes (`MapFullPipelines`)
//! - Full Source 2 character/weapon PBR + viewmodel self-shadow (`ActorPbrPipelines`)
//! - Shared `@group(3)` dynamic shadow sampling layout (`create_shadow_sample_bgl`)
//! - 2D BC6H sky backdrop (`sky.wgsl`), dynamic overlay primitives (`primitives.wgsl`), and
//!   opaque-depth copy for water refraction/SSR.

use std::{collections::HashMap, time::Instant};

use bytemuck::{Pod, Zeroable};

use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    gpu::GpuContext,
    map_lighting_gpu::MapFullPipelines,
    shadows_gpu::create_shadow_sample_bgl,
};

pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const OPAQUE_DEPTH_COPY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

const DEPTH_COPY_WGSL_BODY: &str = r"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vid & 2u) * 2.0 - 1.0;
    var out: VsOut;
    out.pos = vec4<f32>(x, -y, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) f32 {
    let pix = vec2<i32>(in.pos.xy);
    return load_src_depth(pix);
}
";

const DEPTH_RESOLVE_MSAA_WGSL: &str = r"
@group(0) @binding(0) var src_depth: texture_depth_multisampled_2d;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vid & 2u) * 2.0 - 1.0;
    var out: VsOut;
    out.pos = vec4<f32>(x, -y, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @builtin(frag_depth) f32 {
    let pix = vec2<i32>(in.pos.xy);
    return textureLoad(src_depth, pix, 0);
}
";

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct MapVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub uv2: [f32; 2],
    pub lm_uv: [f32; 2],
    pub tint: [u8; 4],
    pub vlight: [u8; 4],
    pub paint: [u8; 4],
    pub vcolor: [u8; 4],
}

impl MapVertex {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 32,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 40,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 48,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 52,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 56,
                shader_location: 7,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 60,
                shader_location: 8,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PrimVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 4],
    pub extra: [f32; 2],
}

impl PrimVertex {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 40,
                shader_location: 3,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SkyUniforms {
    pub inv_view_proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub intensity: [f32; 4],
    pub sky_fallback: [f32; 4],
    pub ground_fallback: [f32; 4],
    pub params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PrimitiveFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub sky_color: [f32; 4],
    pub ground_color: [f32; 4],
    pub clip_plane: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PostUniforms {
    /// `[p, q, r, s]` of the CS2 filmic tonemap rational curve.
    pub tone_curve: [f32; 4],
    /// `[u, scale * exposure_bias, white, gain]`.
    pub tone_range: [f32; 4],
    /// `[aperture_x0, aperture_y0, aperture_x1, aperture_y1]`.
    pub aperture: [f32; 4],
    /// `[letterbox_enabled, z_near, z_far, ssao_strength]`.
    pub post_flags: [f32; 4],
    /// `[width, height, tan_half_fov_x, tan_half_fov_y]`.
    pub proj_info: [f32; 4],
    /// `[bloom_enabled, fsr_sharpness, 0.0, 0.0]`.
    pub effect_params: [f32; 4],
}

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
        let map_full = MapFullPipelines::new(gpu, &shadow_sample_bgl);
        let actor_pbr = ActorPbrPipelines::new(gpu, &shadow_sample_bgl);

        let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky-backdrop-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sky.wgsl").into()),
        });
        let prim_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("primitives-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/primitives.wgsl").into()),
        });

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

        let make_depth_copy = |label: &str, multisampled: bool| {
            let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                    count: None,
                }],
            });
            let src = if multisampled {
                format!(
                    "@group(0) @binding(0) var src_depth: texture_depth_multisampled_2d;\n\
                     fn load_src_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(src_depth, pix, 0); }}\n\
                     {DEPTH_COPY_WGSL_BODY}"
                )
            } else {
                format!(
                    "@group(0) @binding(0) var src_depth: texture_depth_2d;\n\
                     fn load_src_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(src_depth, pix, 0); }}\n\
                     {DEPTH_COPY_WGSL_BODY}"
                )
            };
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(&bgl)],
                immediate_size: 0,
            });
            let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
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
                    targets: &[Some(wgpu::ColorTargetState {
                        format: OPAQUE_DEPTH_COPY_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache,
            });
            (bgl, pipe)
        };
        let (depth_copy_msaa_bgl, depth_copy_msaa) = make_depth_copy("depth-copy-msaa", true);
        let (depth_copy_single_bgl, depth_copy_single) = make_depth_copy("depth-copy-single", false);
        let depth_resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth-resolve-msaa-shader"),
            source: wgpu::ShaderSource::Wgsl(DEPTH_RESOLVE_MSAA_WGSL.into()),
        });
        let depth_resolve_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth-resolve-msaa-pl"),
            bind_group_layouts: &[Some(&depth_copy_msaa_bgl)],
            immediate_size: 0,
        });
        let depth_resolve_msaa = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("depth-resolve-msaa"),
            layout: Some(&depth_resolve_pl),
            vertex: wgpu::VertexState {
                module: &depth_resolve_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &depth_resolve_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache,
        });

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
        set.ensure_variant(gpu, gpu.sample_count);
        let compile_ms = start.elapsed().as_secs_f64() * 1000.0;
        set.compile_ms = compile_ms;
        tracing::info!(
            compile_ms = format!("{compile_ms:.1}"),
            samples = gpu.sample_count,
            "compiled all unified native wgpu render pipelines"
        );
        gpu.persist_pipeline_cache();
        set
    }

    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        let resolved = gpu.resolve_sample_count(samples);
        self.map_full.ensure_variant(gpu, resolved);
        self.actor_pbr.ensure_variant(gpu, resolved);
        if self.variants.contains_key(&resolved) {
            return;
        }
        let variant = self.compile_variant(gpu, resolved);
        self.variants.insert(resolved, variant);
        gpu.persist_pipeline_cache();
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
