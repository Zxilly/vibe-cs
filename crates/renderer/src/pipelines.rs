//! Static precompiled `wgpu::RenderPipeline` set backed by persistent disk `PipelineCache`.
//!
//! All pipelines for maps, skybox, dynamic actors/utilities, and HDR tonemapping are compiled
//! once at renderer startup — zero per-map or per-material runtime shader compilation.

use std::{collections::HashMap, time::Instant};

use bytemuck::{Pod, Zeroable};

use crate::gpu::GpuContext;

pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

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
pub struct ActorVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub joints: [u8; 4],
    pub weights: [u8; 4],
}

impl ActorVertex {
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
                format: wgpu::VertexFormat::Uint8x4,
                offset: 32,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Unorm8x4,
                offset: 36,
                shader_location: 4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ActorMaterialUniforms {
    pub params: [f32; 4],
    pub tint: [f32; 4],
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
pub struct FrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub sky_color: [f32; 4],
    pub ground_color: [f32; 4],
    pub clip_plane: [f32; 4],
    pub exposure: [f32; 4],
    pub shadow_mask: [f32; 4],
    pub backdrop_intensity: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct BatchUniforms {
    pub model: [[f32; 4]; 4],
    pub params0: [f32; 4],
    pub params1: [f32; 4],
    pub uv_xform: [f32; 4],
    pub l0_u: [f32; 4],
    pub l0_v: [f32; 4],
    pub l1_u: [f32; 4],
    pub l1_v: [f32; 4],
    pub l2_u: [f32; 4],
    pub l2_v: [f32; 4],
    pub hband0: [f32; 4],
    pub hband1: [f32; 4],
    pub hband2: [f32; 4],
    pub n0_u: [f32; 4],
    pub n0_v: [f32; 4],
    pub ao0_u: [f32; 4],
    pub ao0_v: [f32; 4],
    pub color_tint: [f32; 4],
    pub tint1: [f32; 4],
    pub tint2: [f32; 4],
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

/// Complete set of pipelines compiled for a single MSAA sample count (1, 2, or 4).
#[derive(Debug)]
pub struct SampledPipelines {
    pub map_opaque_front: wgpu::RenderPipeline,
    pub map_opaque_double: wgpu::RenderPipeline,
    pub map_cutout_front: wgpu::RenderPipeline,
    pub map_cutout_double: wgpu::RenderPipeline,
    pub map_blend: wgpu::RenderPipeline,
    pub map_additive: wgpu::RenderPipeline,
    pub map_multiply: wgpu::RenderPipeline,
    pub map_mod2x: wgpu::RenderPipeline,
    pub actor_opaque_front: wgpu::RenderPipeline,
    pub actor_opaque_double: wgpu::RenderPipeline,
    pub sky: wgpu::RenderPipeline,
    pub prim_opaque: wgpu::RenderPipeline,
    pub prim_alpha: wgpu::RenderPipeline,
    pub post: wgpu::RenderPipeline,
}

/// Complete set of precompiled render pipelines and bind-group layouts (supporting 1x/2x/4x MSAA).
pub struct PipelineSet {
    pub map_frame_bgl: wgpu::BindGroupLayout,
    pub map_batch_bgl: wgpu::BindGroupLayout,
    pub actor_frame_bgl: wgpu::BindGroupLayout,
    pub actor_skin_bgl: wgpu::BindGroupLayout,
    pub actor_mat_bgl: wgpu::BindGroupLayout,
    pub sky_bgl: wgpu::BindGroupLayout,
    pub prim_bgl: wgpu::BindGroupLayout,
    pub post_msaa_bgl: wgpu::BindGroupLayout,
    pub post_single_bgl: wgpu::BindGroupLayout,

    map_shader: wgpu::ShaderModule,
    actor_shader: wgpu::ShaderModule,
    sky_shader: wgpu::ShaderModule,
    prim_shader: wgpu::ShaderModule,
    post_msaa_shader: wgpu::ShaderModule,
    post_single_shader: wgpu::ShaderModule,

    map_pl: wgpu::PipelineLayout,
    actor_pl: wgpu::PipelineLayout,
    sky_pl: wgpu::PipelineLayout,
    prim_pl: wgpu::PipelineLayout,
    post_msaa_pl: wgpu::PipelineLayout,
    post_single_pl: wgpu::PipelineLayout,

    output_format: wgpu::TextureFormat,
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
    pub fn new(gpu: &GpuContext, output_format: wgpu::TextureFormat) -> Self {
        let start = Instant::now();
        let device = &gpu.device;

        let map_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("map-uber-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/map.wgsl").into()),
        });
        let actor_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("actor-skinned-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/actor.wgsl").into()),
        });
        let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky-backdrop-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sky.wgsl").into()),
        });
        let prim_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("primitives-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/primitives.wgsl").into()),
        });
        let post_body = include_str!("shaders/post.wgsl");
        let post_msaa_src = format!(
            "@group(0) @binding(3) var depth_tex: texture_depth_multisampled_2d;\n\
             fn load_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             {post_body}"
        );
        let post_single_src = format!(
            "@group(0) @binding(3) var depth_tex: texture_depth_2d;\n\
             fn load_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(depth_tex, pix, 0); }}\n\
             {post_body}"
        );
        let post_msaa_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post-tonemap-msaa-shader"),
            source: wgpu::ShaderSource::Wgsl(post_msaa_src.into()),
        });
        let post_single_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post-tonemap-single-shader"),
            source: wgpu::ShaderSource::Wgsl(post_single_src.into()),
        });

        let tex2d = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };

        let map_frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map-frame-bgl"),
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
                tex2d(1),
                tex2d(2),
                tex2d(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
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

        let map_batch_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map-batch-bgl"),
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
                tex2d(1),
                tex2d(2),
                tex2d(3),
                tex2d(4),
                tex2d(5),
                tex2d(6),
                tex2d(7),
                tex2d(8),
                tex2d(9),
            ],
        });

        let map_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("map-pipeline-layout"),
            bind_group_layouts: &[Some(&map_frame_bgl), Some(&map_batch_bgl)],
            immediate_size: 0,
        });

        let actor_frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-frame-bgl"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let actor_skin_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-skin-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let actor_mat_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("actor-mat-bgl"),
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
                tex2d(1),
                tex2d(2),
                tex2d(3),
            ],
        });
        let actor_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("actor-pl"),
            bind_group_layouts: &[
                Some(&actor_frame_bgl),
                Some(&actor_skin_bgl),
                Some(&actor_mat_bgl),
            ],
            immediate_size: 0,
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

        let make_post_bgl = |label: &str, multisampled: bool| {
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
                    tex2d(1),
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
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled,
                        },
                        count: None,
                    },
                ],
            })
        };
        let post_msaa_bgl = make_post_bgl("post-msaa-bgl", true);
        let post_single_bgl = make_post_bgl("post-single-bgl", false);
        let post_msaa_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post-msaa-pl"),
            bind_group_layouts: &[Some(&post_msaa_bgl)],
            immediate_size: 0,
        });
        let post_single_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post-single-pl"),
            bind_group_layouts: &[Some(&post_single_bgl)],
            immediate_size: 0,
        });

        let mut set = Self {
            map_frame_bgl,
            map_batch_bgl,
            actor_frame_bgl,
            actor_skin_bgl,
            actor_mat_bgl,
            sky_bgl,
            prim_bgl,
            post_msaa_bgl,
            post_single_bgl,
            map_shader,
            actor_shader,
            sky_shader,
            prim_shader,
            post_msaa_shader,
            post_single_shader,
            map_pl,
            actor_pl,
            sky_pl,
            prim_pl,
            post_msaa_pl,
            post_single_pl,
            output_format,
            variants: HashMap::new(),
            compile_ms: 0.0,
        };
        set.ensure_variant(gpu, gpu.sample_count);
        let compile_ms = start.elapsed().as_secs_f64() * 1000.0;
        set.compile_ms = compile_ms;
        tracing::info!(
            compile_ms = format!("{compile_ms:.1}"),
            samples = gpu.sample_count,
            pipelines = 14,
            "compiled all native wgpu render pipelines"
        );
        gpu.persist_pipeline_cache();
        set
    }

    pub fn post_bgl_for(&self, samples: u32) -> &wgpu::BindGroupLayout {
        if samples > 1 {
            &self.post_msaa_bgl
        } else {
            &self.post_single_bgl
        }
    }

    pub fn ensure_variant(&mut self, gpu: &GpuContext, samples: u32) {
        let resolved = gpu.resolve_sample_count(samples);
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

        let make_map_pipeline = |label: &str,
                                 cull_mode: Option<wgpu::Face>,
                                 depth_write: bool,
                                 blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.map_pl),
                vertex: wgpu::VertexState {
                    module: &self.map_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(MapVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.map_shader,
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
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    unclipped_depth: false,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    conservative: false,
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

        let map_opaque_front = make_map_pipeline("map-opaque-front", Some(wgpu::Face::Back), true, None);
        let map_opaque_double = make_map_pipeline("map-opaque-double", None, true, None);
        let map_cutout_front = make_map_pipeline("map-cutout-front", Some(wgpu::Face::Back), true, None);
        let map_cutout_double = make_map_pipeline("map-cutout-double", None, true, None);
        let map_blend = make_map_pipeline(
            "map-blend",
            None,
            false,
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );
        let map_additive = make_map_pipeline(
            "map-additive",
            None,
            false,
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            }),
        );
        let map_multiply = make_map_pipeline(
            "map-multiply",
            None,
            false,
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            }),
        );
        let map_mod2x = make_map_pipeline(
            "map-mod2x",
            None,
            false,
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Src,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            }),
        );

        let make_actor_pipeline = |label: &str, cull_mode: Option<wgpu::Face>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.actor_pl),
                vertex: wgpu::VertexState {
                    module: &self.actor_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.actor_shader,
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
        let actor_opaque_front = make_actor_pipeline("actor-opaque-front", Some(wgpu::Face::Back));
        let actor_opaque_double = make_actor_pipeline("actor-opaque-double", None);

        let sky = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky-pipeline"),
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
            primitive: wgpu::PrimitiveState::default(),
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

        let make_prim_pipeline = |label: &str, depth_write: bool, blend: Option<wgpu::BlendState>| {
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
                    front_face: wgpu::FrontFace::Ccw,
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
        let prim_alpha = make_prim_pipeline(
            "prim-alpha",
            false,
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );

        let (post_pl, post_shader) = if samples > 1 {
            (&self.post_msaa_pl, &self.post_msaa_shader)
        } else {
            (&self.post_single_pl, &self.post_single_shader)
        };
        let post = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("post-pipeline"),
            layout: Some(post_pl),
            vertex: wgpu::VertexState {
                module: post_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: post_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.output_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache,
        });

        SampledPipelines {
            map_opaque_front,
            map_opaque_double,
            map_cutout_front,
            map_cutout_double,
            map_blend,
            map_additive,
            map_multiply,
            map_mod2x,
            actor_opaque_front,
            actor_opaque_double,
            sky,
            prim_opaque,
            prim_alpha,
            post,
        }
    }
}
