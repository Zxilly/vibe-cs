//! Authentic CS2 Molotov & Incendiary Ground Fire System (`GroundFireSystem`).
//!
//! Faithful native Vulkan `wgpu` port of CS2's inferno pipeline (`968dc392`):
//! - Preserves per-sequence `SHEET` metadata (`id`, `total_time`, weighted frame `duration`,
//!   `cropped`/`uncropped` UV framing) and filters sequences by `seq.id` matching CS2's authored
//!   `.vpcf_c` graphs.
//! - Renders in 3 authentic passes via `shaders/fire.wgsl`:
//!   1. **Projected Ground Inferno Field** (`inferno_pc_50_ps`): reconstructs opaque floor/stair/crate
//!      world positions from `scene_depth` + `inv_view_proj`, evaluates up to 64 active flame sites,
//!      modulates with CS2's 128³ Worley-Perlin `smoke_noise_3d`, and scorches/glows the ground.
//!   2. **Additive Fire Core**: `fire_gradient` blackbody & `incendiary_center_gradient` teal-cyan
//!      flames (`MolotovMain`, `MolotovCenter`, `MolotovWarm`, `MolotovGas`, `IncendiaryFlame`,
//!      `IncendiaryCenter`, `IncendiaryGas`, `CtIgnitionBurst`, `CtIgnitionSpray`).
//!   3. **Alpha-Blended Perimeter Outline Trails**: outward-tilted rising flame ribbons rendered
//!      with premultiplied alpha (`One`, `OneMinusSrcAlpha`, `cover = 0.45`) AFTER the additive core,
//!      running CS2's exact `outline_gradient` (Molotov deep blue -> purple/violet -> crimson ->
//!      orange -> gold -> cream; Incendiary cyan -> sulfur gold -> pale gold).
//! - Smoke proximity attenuation & dynamic flickering point lights for `shadows_gpu`.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeFireTemplate, NativeSpriteFrame, NativeSpriteSequence, NativeUtilitySprites,
};

use crate::{
    camera::source_to_world,
    decals_gpu::WorldCollisionBvh,
    fx_gpu::{
        DynamicPointLight, FxRenderParams, GpuSpriteSheet, sample_sequence_frame,
    },
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    smoke_gpu::{MAX_SMOKE_CLOUDS, SmokeBloomSlot, VolumetricSmokeSystem},
};

const MAX_FIRE_QUADS: usize = 4096;
const MAX_ACTIVE_FIRE_FIELDS: usize = 8;
const INFERNO_MAX_SITES: usize = 64;
const MAX_BLOOM_SMOKE_SLOTS: usize = MAX_SMOKE_CLOUDS;
const FALLBACK_FLAME_COUNT: usize = 11;
const OUTLINE_SECTORS: usize = 6;
const OUTLINE_RADIUS: f32 = 30.0;
const CLIMB_PROBE_RAYS: usize = 8;
const CLIMB_REACH: f32 = 36.0;
const FIRE_MOTION_STEP: f32 = 1.0 / 64.0;
const DAMPING_REF_HZ: f32 = 30.0;
const GOLDEN_STEP: f32 = 0.618_034;

const FIRE_SHEET_COUNT: usize = 6;

const FIRE_ANIMATION_CURVE: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 1.239_467),
    (0.999_57, 1.0, 0.582_248),
];
const FIRE_RADIUS_END_CURVE: &[(f32, f32, f32)] = &[
    (6.0, 1.0, -0.195_962),
    (6.420_981, 0.917_504, -0.545_001),
    (7.100_21, 0.400_384, -0.454_399),
    (8.0, 0.2, -0.222_701),
];
const MOLOTOV_ORIGIN_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 0.888_32),
    (0.291_066, 0.258_56, 1.085_867),
    (1.0, 1.0, 0.245_378),
];
const MOLOTOV_GAS_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 1.583_555),
    (0.321_454, 0.509_04, 1.085_867),
    (1.0, 1.0, 1.394_114),
];
const IGNITION_BURST_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 1.224_773),
    (0.277_08, 0.339_36, 1.072_186),
    (1.0, 1.0, 0.687_732),
];
const IGNITION_SPRAY_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 2.210_431),
    (0.185_194, 0.409_36, 1.346_163),
    (0.996_572, 0.971_84, 0.385_362),
];

/// Fire team/grenade variant controlling CT vs T color & ignition profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireKind {
    /// Terrorist glass bottle molotov: warm amber-orange core + iconic blue-purple rim.
    Molotov,
    /// Counter-Terrorist incendiary: bright ignition burst + teal-cyan core & cyan rim.
    Incendiary,
}

impl FireKind {
    /// Parses a utility kind string (`"incendiary"` vs `"molotov"`).
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        if name.to_ascii_lowercase().contains("inc") {
            Self::Incendiary
        } else {
            Self::Molotov
        }
    }
}

/// Active molotov or incendiary inferno patch input for one frame.
#[derive(Debug, Clone)]
pub struct GroundFireInput {
    pub id: u64,
    pub kind: FireKind,
    /// Detonation origin in Source Z-up coordinates.
    pub origin_source: [f32; 3],
    /// Individual burning flame positions from demo replay (Source Z-up). If empty, a golden-angle
    /// CS2 footprint is generated automatically around `origin_source`.
    pub flames_source: Vec<[f32; 3]>,
    /// Radius used for fallback flame layout (default ~140 CS2 units).
    pub radius: f32,
    /// Elapsed seconds since ignition.
    pub age_sec: f32,
    /// Total lifetime in seconds (CS2 standard: ~7.0s).
    pub duration_sec: f32,
    /// Overall alpha/visibility multiplier (`0.0..=1.0`).
    pub alpha: f32,
}

impl GroundFireInput {
    /// Creates a ground fire input with CS2 defaults.
    #[must_use]
    pub fn new(id: u64, kind: FireKind, origin_source: [f32; 3], age_sec: f32) -> Self {
        Self {
            id,
            kind,
            origin_source,
            flames_source: Vec::new(),
            radius: 140.0,
            age_sec,
            duration_sec: 7.0,
            alpha: 1.0,
        }
    }
}

/// Sheet index corresponding to CS2's 6 compiled inferno sprite sheets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireSheetId {
    MainFire = 0,
    MolotovOutline = 1,
    IncendiaryOutline = 2,
    MolotovCenter = 3,
    IncendiaryGas = 4,
    CtIgnitionBurst = 5,
}

/// Exact CS2 fire shader mode code matching `shaders/fire.wgsl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireShaderKind {
    MolotovMain = 0,
    MolotovCenter = 1,
    MolotovWarm = 2,
    MolotovGas = 3,
    MolotovOutline = 4,
    IncendiaryOutline = 5,
    IncendiaryCenter = 6,
    IncendiaryFlame = 7,
    IncendiaryGas = 8,
    CtIgnitionBurst = 9,
    CtIgnitionSpray = 10,
}

impl FireShaderKind {
    #[must_use]
    pub const fn is_outline_alpha_pass(self) -> bool {
        matches!(self, Self::MolotovOutline | Self::IncendiaryOutline)
    }

    #[must_use]
    pub const fn depth_fade_width(self) -> f32 {
        match self {
            Self::MolotovOutline | Self::IncendiaryOutline => 3.0,
            Self::MolotovMain | Self::MolotovCenter | Self::IncendiaryCenter => 10.0,
            Self::CtIgnitionSpray => 15.0,
            Self::MolotovGas | Self::IncendiaryGas => 20.0,
            Self::CtIgnitionBurst => 22.0,
            Self::MolotovWarm | Self::IncendiaryFlame => 30.0,
        }
    }

    #[must_use]
    pub const fn cover(self) -> f32 {
        match self {
            Self::MolotovOutline | Self::IncendiaryOutline => 0.45,
            _ => 0.0,
        }
    }
}

/// Quad orientation mode for a CS2 fire particle.
#[derive(Debug, Clone, Copy)]
pub enum FireOrientation {
    /// Camera-facing billboard card rotated by `roll_rad` with `cropped`/`uncropped` framing.
    Billboard,
    /// Outward-tilted rising perimeter flame ribbon (CS2 `RenderTrails`).
    Trail {
        heading_rad: f32,
        lift: f32,
        incendiary: bool,
    },
    /// Vertical climbing flame hugging an obstacle wall normal.
    WallClimb { normal: Vec3 },
}

/// One generated fire particle ready for GPU upload or inspection in tests.
#[derive(Debug, Clone)]
pub struct FireParticle {
    pub pos_world: Vec3,
    pub width: f32,
    pub height: f32,
    pub roll_rad: f32,
    pub color: [f32; 4],
    pub sheet: FireSheetId,
    pub shader_kind: FireShaderKind,
    pub frame: NativeSpriteFrame,
    pub orientation: FireOrientation,
    /// Optional shader extra (e.g. `gas_alpha_reference` for `IncendiaryGas`).
    pub extra: f32,
    /// Angular distance fade radius (0 disables angular fade).
    pub angular_radius: f32,
}

/// Active projected ground-fire field state collected per frame.
#[derive(Debug, Clone)]
struct ActiveFireField {
    sites: Vec<[f32; 4]>,
    fire_age: f32,
    strength: f32,
    is_incendiary: bool,
    box_min: Vec3,
    box_max: Vec3,
}

/// Filtered CS2 animation sequence pools matching `968dc392:groundFireSprites.ts`.
struct FireSequencePool {
    main: Vec<NativeSpriteSequence>,
    molotov_warm: Vec<NativeSpriteSequence>,
    molotov_center: Vec<NativeSpriteSequence>,
    molotov_outline: Vec<NativeSpriteSequence>,
    incendiary_outline: Vec<NativeSpriteSequence>,
    incendiary_center: Vec<NativeSpriteSequence>,
    incendiary_fire: Vec<NativeSpriteSequence>,
    incendiary_gas: Vec<NativeSpriteSequence>,
    ct_ignition_burst: Vec<NativeSpriteSequence>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FireFrameUniforms {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    eye_pos: [f32; 4],
    depth_params: [f32; 4],
    viewport_rect: [f32; 4],
    clip_plane: [f32; 4],
    molotov_radiance: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BloomSmokeSlotGpu {
    origin_opacity: [f32; 4],
    aabb_min_slot: [f32; 4],
    aabb_max_mix: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FireBloomSmokeUniforms {
    counts: [u32; 4],
    slots: [BloomSmokeSlotGpu; MAX_BLOOM_SMOKE_SLOTS],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InfernoFieldUniforms {
    sites: [[f32; 4]; INFERNO_MAX_SITES],
    params: [f32; 4],
    tint: [f32; 4],
    box_min: [f32; 4],
    box_max: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FireSpriteVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
    params: [f32; 4],
}

impl FireSpriteVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 20,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 36,
                shader_location: 3,
            },
        ],
    };
}

struct FirePipelines {
    field_pipeline: wgpu::RenderPipeline,
    sprite_core_additive: wgpu::RenderPipeline,
    sprite_outline_alpha: wgpu::RenderPipeline,
    sprite_bloom_additive: wgpu::RenderPipeline,
    sprite_bloom_outline_alpha: wgpu::RenderPipeline,
    sprite_bloom_isolated_additive: wgpu::RenderPipeline,
    sprite_bloom_isolated_outline_alpha: wgpu::RenderPipeline,
    frame_bgl: wgpu::BindGroupLayout,
    field_bgl: wgpu::BindGroupLayout,
    sheet_bgl: wgpu::BindGroupLayout,
    linear_clamp: wgpu::Sampler,
    linear_repeat: wgpu::Sampler,
    fallback_depth_view: wgpu::TextureView,
    fallback_noise_3d_view: wgpu::TextureView,
    fallback_smoke_atlas_3d_view: wgpu::TextureView,
}

impl FirePipelines {
    fn new(gpu: &GpuContext, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fire-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/fire.wgsl").into()),
        });

        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-frame-bgl"),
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
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let field_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-field-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let sheet_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fire-sheet-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let field_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fire-field-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&field_bgl)],
            immediate_size: 0,
        });
        let sprite_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fire-sprite-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sheet_bgl)],
            immediate_size: 0,
        });

        // Pass 1: Projected Ground Inferno Field (`inferno_pc_50_ps`).
        let field_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fire-inferno-field"),
            layout: Some(&field_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_field"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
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
                count: resolved_samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_field"),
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

        let make_sprite_pipeline =
            |label: &str, entry_point: &str, blend: wgpu::BlendState, with_depth: bool, samples: u32| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&sprite_pl),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_fire"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[Some(FireSpriteVertex::LAYOUT)],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: with_depth.then_some(wgpu::DepthStencilState {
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
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(entry_point),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
                            blend: Some(blend),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache,
                })
            };

        // Pass 2: Additive core (`One`, `One`) since `fs_fire` outputs premultiplied `out_col * weighted`.
        let core_additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        // Pass 3: Premultiplied alpha-blended outline trails (`One`, `OneMinusSrcAlpha`, cover = 0.45)
        // matching `968dc392:utilityEffectShaders.ts` so blue-purple & cyan rims pop over bright floors!
        let outline_premul_alpha_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let sprite_core_additive = make_sprite_pipeline(
            "fire-core-additive",
            "fs_fire",
            core_additive_blend,
            true,
            resolved_samples,
        );
        let sprite_outline_alpha = make_sprite_pipeline(
            "fire-outline-alpha",
            "fs_fire",
            outline_premul_alpha_blend,
            true,
            resolved_samples,
        );
        let sprite_bloom_additive = make_sprite_pipeline(
            "fire-bloom-additive",
            "fs_fire_bloom",
            core_additive_blend,
            true,
            resolved_samples,
        );
        let sprite_bloom_outline_alpha = make_sprite_pipeline(
            "fire-bloom-outline-alpha",
            "fs_fire_bloom",
            outline_premul_alpha_blend,
            true,
            resolved_samples,
        );
        let sprite_bloom_isolated_additive = make_sprite_pipeline(
            "fire-bloom-isolated-additive",
            "fs_fire_bloom",
            core_additive_blend,
            false,
            1,
        );
        let sprite_bloom_isolated_outline_alpha = make_sprite_pipeline(
            "fire-bloom-isolated-outline-alpha",
            "fs_fire_bloom",
            outline_premul_alpha_blend,
            false,
            1,
        );

        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fire-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let linear_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fire-linear-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fire-fallback-depth"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let fallback_depth_view =
            fallback_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        // 1x1x1 RG8 fallback noise matching `968dc392:groundFireField.ts` `placeholderNoiseRg: [19, 38]`.
        let fallback_noise_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fire-fallback-noise-3d"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            fallback_noise_tex.as_image_copy(),
            &[19u8, 38u8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(2),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let fallback_noise_3d_view =
            fallback_noise_tex.create_view(&wgpu::TextureViewDescriptor::default());

        // 1x1x1 RGBA8 zero smoke volume fallback matching `968dc392:fireBloomSmoke.ts::createEmptyVolume`.
        let fallback_smoke_atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fire-fallback-smoke-atlas-3d"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
        });
        queue.write_texture(
            fallback_smoke_atlas_tex.as_image_copy(),
            &[0u8, 0, 0, 0],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let fallback_smoke_atlas_3d_view = fallback_smoke_atlas_tex.create_view(
            &wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D3),
                ..Default::default()
            },
        );

        Self {
            field_pipeline,
            sprite_core_additive,
            sprite_outline_alpha,
            sprite_bloom_additive,
            sprite_bloom_outline_alpha,
            sprite_bloom_isolated_additive,
            sprite_bloom_isolated_outline_alpha,
            frame_bgl,
            field_bgl,
            sheet_bgl,
            linear_clamp,
            linear_repeat,
            fallback_depth_view,
            fallback_noise_3d_view,
            fallback_smoke_atlas_3d_view,
        }
    }

    fn create_frame_bg(
        &self,
        device: &wgpu::Device,
        frame_buf: &wgpu::Buffer,
        bloom_smoke_buf: &wgpu::Buffer,
        scene_depth_view: Option<&wgpu::TextureView>,
        noise_3d_view: Option<&wgpu::TextureView>,
        smoke_atlas_3d_view: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fire-frame-bg"),
            layout: &self.frame_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        scene_depth_view.unwrap_or(&self.fallback_depth_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        noise_3d_view.unwrap_or(&self.fallback_noise_3d_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.linear_repeat),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: bloom_smoke_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(
                        smoke_atlas_3d_view.unwrap_or(&self.fallback_smoke_atlas_3d_view),
                    ),
                },
            ],
        })
    }

    fn create_sheet_bg(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        label: &str,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.sheet_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(view),
            }],
        })
    }
}

struct FireBatch {
    sheet_idx: usize,
    index_start: u32,
    index_count: u32,
    outline_pass: bool,
}

/// Complete CS2 Molotov & Incendiary Ground Fire GPU System (`shaders/fire.wgsl`).
pub struct GroundFireSystem {
    pipelines: FirePipelines,
    sheet_bgs: Vec<wgpu::BindGroup>,
    seq_pool: FireSequencePool,
    edge_template: Option<NativeFireTemplate>,
    filler_template: Option<NativeFireTemplate>,
    molotov_radiance: [f32; 4],
    has_native_sheets: bool,

    frame_buf: wgpu::Buffer,
    bloom_smoke_buf: wgpu::Buffer,
    field_bufs: Vec<wgpu::Buffer>,
    field_bgs: Vec<wgpu::BindGroup>,
    active_field_count: usize,
    sprite_vb: wgpu::Buffer,
    sprite_ib: wgpu::Buffer,

    active_fields: Vec<ActiveFireField>,
    bloom_smoke_slots: Vec<SmokeBloomSlot>,
    particles: Vec<FireParticle>,
    point_lights: Vec<DynamicPointLight>,
    cpu_verts: Vec<FireSpriteVertex>,
    cpu_indices: Vec<u32>,
    batches: Vec<FireBatch>,
    prepared_frame_bg: Option<wgpu::BindGroup>,
}

impl std::fmt::Debug for GroundFireSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroundFireSystem")
            .field("particles", &self.particles.len())
            .field("active_fields", &self.active_fields.len())
            .field("point_lights", &self.point_lights.len())
            .field("has_native_sheets", &self.has_native_sheets)
            .field("has_snap_templates", &self.edge_template.is_some())
            .finish_non_exhaustive()
    }
}

impl GroundFireSystem {
    /// Creates a `GroundFireSystem` using real CS2 fire sprite sheets and SNAP fire templates.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let pipelines = FirePipelines::new(gpu, sample_count);
        // Temporary dummy layout for `GpuSpriteSheet::from_native_with_srgb` compatibility;
        // `GroundFireSystem` binds via `pipelines.sheet_bgl` (`@binding(1)`).
        let dummy_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("fire-sheet-compat-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });
        let sheets = vec![
            GpuSpriteSheet::from_native_with_srgb(gpu, &dummy_bgl, &sprites.fire, true, "fire-main"),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.molotov_outline,
                true,
                "fire-molo-outline",
            ),
            // `incendiary_outline` (`fire_small_sim_a_v02.vtex_c`) is HDR BC6H linear (`srgb = false`).
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.incendiary_outline,
                false,
                "fire-inc-outline",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.molotov_center,
                true,
                "fire-molo-center",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.incendiary_gas,
                true,
                "fire-inc-gas",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.ct_ignition_burst,
                true,
                "fire-ct-burst",
            ),
        ];

        let warm = sprites.particles.get("molotovWarm");
        let gas = sprites.particles.get("molotovGas");
        let molotov_radiance = [
            warm.and_then(|p| p.overbright).unwrap_or(6.0),
            warm.and_then(|p| p.bloom_overbright).unwrap_or(4.0),
            gas.and_then(|p| p.overbright).unwrap_or(3.0),
            gas.and_then(|p| p.bloom_overbright).unwrap_or(4.0),
        ];
        let has_native_sheets = sheets.iter().all(|s| s.has_native_texture);

        Self::from_parts(
            gpu,
            pipelines,
            &sheets,
            Some(sprites.fire_edge.clone()),
            Some(sprites.fire_filler.clone()),
            molotov_radiance,
            has_native_sheets,
        )
    }

    /// Creates a procedural fallback `GroundFireSystem` (for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let pipelines = FirePipelines::new(gpu, sample_count);
        let dummy_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("fire-proc-compat-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });
        let sheets: Vec<GpuSpriteSheet> = (0..FIRE_SHEET_COUNT)
            .map(|i| {
                let mut s = GpuSpriteSheet::procedural(gpu, &dummy_bgl, &format!("fire-proc-{i}"));
                s.has_native_texture = false;
                s
            })
            .collect();
        Self::from_parts(
            gpu,
            pipelines,
            &sheets,
            None,
            None,
            [6.0, 4.0, 3.0, 4.0],
            false,
        )
    }

    fn from_parts(
        gpu: &GpuContext,
        pipelines: FirePipelines,
        sheets: &[GpuSpriteSheet],
        edge_template: Option<NativeFireTemplate>,
        filler_template: Option<NativeFireTemplate>,
        molotov_radiance: [f32; 4],
        has_native_sheets: bool,
    ) -> Self {
        let device = &gpu.device;

        // Filter sequences by CS2 `seq.id` matching `968dc392:groundFireSprites.ts` `FIRE_SHEET_MAX_ID`.
        let seq_pool = FireSequencePool {
            main: sheets[FireSheetId::MainFire as usize].filtered_sequences(Some(2)),
            molotov_warm: sheets[FireSheetId::MainFire as usize].filtered_sequences(Some(7)),
            molotov_center: sheets[FireSheetId::MolotovCenter as usize].filtered_sequences(Some(3)),
            molotov_outline: sheets[FireSheetId::MolotovOutline as usize]
                .filtered_sequences(Some(3)),
            incendiary_outline: sheets[FireSheetId::IncendiaryOutline as usize]
                .filtered_sequences(Some(3)),
            incendiary_center: sheets[FireSheetId::IncendiaryOutline as usize]
                .filtered_sequences(Some(5)),
            incendiary_fire: sheets[FireSheetId::IncendiaryOutline as usize]
                .filtered_sequences(None),
            incendiary_gas: sheets[FireSheetId::IncendiaryGas as usize].filtered_sequences(None),
            ct_ignition_burst: sheets[FireSheetId::CtIgnitionBurst as usize]
                .filtered_sequences(Some(7)),
        };

        let sheet_bgs: Vec<wgpu::BindGroup> = sheets
            .iter()
            .enumerate()
            .map(|(i, s)| pipelines.create_sheet_bg(device, &s.view, &format!("fire-sheet-bg-{i}")))
            .collect();

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-frame-uniforms"),
            size: std::mem::size_of::<FireFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bloom_smoke_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-bloom-smoke-uniforms"),
            size: std::mem::size_of::<FireBloomSmokeUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut field_bufs = Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS);
        let mut field_bgs = Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS);
        for i in 0..MAX_ACTIVE_FIRE_FIELDS {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("fire-field-u-{i}")),
                size: std::mem::size_of::<InfernoFieldUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("fire-field-bg-{i}")),
                layout: &pipelines.field_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                }],
            });
            field_bufs.push(buf);
            field_bgs.push(bg);
        }

        let sprite_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-sprite-vb"),
            size: (MAX_FIRE_QUADS * 4 * std::mem::size_of::<FireSpriteVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-sprite-ib"),
            size: (MAX_FIRE_QUADS * 6 * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipelines,
            sheet_bgs,
            seq_pool,
            edge_template,
            filler_template,
            molotov_radiance,
            has_native_sheets,
            frame_buf,
            bloom_smoke_buf,
            field_bufs,
            field_bgs,
            active_field_count: 0,
            sprite_vb,
            sprite_ib,
            active_fields: Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS),
            bloom_smoke_slots: Vec::with_capacity(MAX_BLOOM_SMOKE_SLOTS),
            particles: Vec::with_capacity(768),
            point_lights: Vec::with_capacity(16),
            cpu_verts: Vec::with_capacity(3072),
            cpu_indices: Vec::with_capacity(4608),
            batches: Vec::with_capacity(FIRE_SHEET_COUNT * 2),
            prepared_frame_bg: None,
        }
    }

    /// Dynamic fire glow point lights emitted this frame for `shadows_gpu`.
    #[must_use]
    pub fn dynamic_point_lights(&self) -> &[DynamicPointLight] {
        &self.point_lights
    }

    /// Generated fire particles for the current frame.
    #[must_use]
    pub fn particles(&self) -> &[FireParticle] {
        &self.particles
    }

    /// Whether all 6 native CS2 `.vtex_c` fire sprite sheets uploaded cleanly to the GPU.
    #[must_use]
    pub fn has_native_sheets(&self) -> bool {
        self.has_native_sheets
    }

    /// Sets active volumetric smoke slots used to attenuate fire bloom transmission
    /// (`968dc392:fireBloomSmoke.ts`). Automatically populated by [`Self::update`] when a
    /// [`VolumetricSmokeSystem`] is provided.
    pub fn set_bloom_smoke_slots(&mut self, slots: &[SmokeBloomSlot]) {
        self.bloom_smoke_slots.clear();
        self.bloom_smoke_slots
            .extend(slots.iter().take(MAX_BLOOM_SMOKE_SLOTS).copied());
    }

    /// Rebuilds all active molotov/incendiary fire particles, projected ground inferno fields,
    /// rising perimeter blue-purple / cyan outline trails, wall-climbing flames, smoke attenuation,
    /// and dynamic flickering fire point lights.
    pub fn update(
        &mut self,
        fires: &[GroundFireInput],
        bvh: Option<&WorldCollisionBvh>,
        smoke: Option<&VolumetricSmokeSystem>,
        time_sec: f32,
    ) {
        self.particles.clear();
        self.point_lights.clear();
        self.active_fields.clear();
        self.bloom_smoke_slots =
            smoke.map_or_else(Vec::new, VolumetricSmokeSystem::smoke_slots_for_fire_bloom);

        for fire in fires {
            let fade =
                fire_lifecycle_fade(fire.age_sec, fire.duration_sec) * fire.alpha.clamp(0.0, 1.0);
            if fade <= 0.01 {
                continue;
            }

            let origin_world = project_to_ground(source_to_world(fire.origin_source), bvh);
            let is_ct = fire.kind == FireKind::Incendiary;
            let age = fire.age_sec.max(0.0);
            let life = fire.duration_sec.max(1.0);

            // 1) Resolve ground-projected flame site positions.
            let raw_sites = self.resolve_flame_sites(fire, origin_world, bvh);
            if raw_sites.is_empty() {
                continue;
            }

            // 2) Filter sites against volumetric smoke clouds (smoke extinguishes/dims fire).
            let mut centroid = Vec3::ZERO;
            let mut active_weight = 0.0_f32;
            let mut surviving_sites: Vec<(Vec3, f32)> = Vec::with_capacity(raw_sites.len());

            for &site_pos in &raw_sites {
                let smoke_dens =
                    smoke.map_or(0.0, |s| s.density_at_world(site_pos + Vec3::Y * 14.0));
                let smoke_atten = (1.0 - smoke_dens * 1.35).clamp(0.0, 1.0);
                let cell_strength = fade * smoke_atten;
                if cell_strength <= 0.03 {
                    continue;
                }
                surviving_sites.push((site_pos, cell_strength));
                centroid += site_pos * cell_strength;
                active_weight += cell_strength;
            }
            if surviving_sites.is_empty() {
                continue;
            }

            // 3) Collect projected Ground Inferno Field (`inferno_pc_50_ps`) for up to 64 sites.
            if self.active_fields.len() < MAX_ACTIVE_FIRE_FIELDS && age < 20.0 {
                let mut field_sites = Vec::with_capacity(surviving_sites.len().min(INFERNO_MAX_SITES));
                let mut bmin = Vec3::splat(f32::INFINITY);
                let mut bmax = Vec3::splat(f32::NEG_INFINITY);
                for (i, &(pos, _)) in surviving_sites.iter().take(INFERNO_MAX_SITES).enumerate() {
                    // Slight stagger of site birth offsets (0.0..0.35s) matching CS2 fire spread.
                    let birth = (i as f32 * 0.04).min(age * 0.35);
                    field_sites.push([pos.x, pos.y, pos.z, birth]);
                    bmin = bmin.min(pos);
                    bmax = bmax.max(pos);
                }
                let pad = Vec3::new(100.0 + age, f32::midpoint(100.0, age), 100.0 + age);
                self.active_fields.push(ActiveFireField {
                    sites: field_sites,
                    fire_age: age,
                    strength: (active_weight / surviving_sites.len() as f32).clamp(0.25, 1.0),
                    is_incendiary: is_ct,
                    box_min: bmin - pad,
                    box_max: bmax + pad,
                });
            }

            // 4) Emit origin-anchored flames (Molotov warm/gas OR Incendiary ignition burst/spray/flames).
            let origin_atten = fade
                * (1.0
                    - smoke.map_or(0.0, |s| s.density_at_world(origin_world + Vec3::Y * 14.0))
                        * 1.4)
                    .clamp(0.0, 1.0);
            if origin_atten > 0.02 {
                if is_ct {
                    self.emit_incendiary_origin(fire, origin_world, age, life, origin_atten, bvh);
                } else {
                    self.emit_molotov_origin(fire, origin_world, age, life, origin_atten, bvh);
                }
            }

            // 5) Emit per-site core flame tongues & centers + BVH wall climbing flames.
            let kindle = 0.35 + 0.65 * ease_out(age / 0.4);
            let end_cap = if is_ct {
                0.0
            } else {
                smoothstep(5.0, 6.0, age)
            };
            let sprite_radius =
                kindle * fire_curve(FIRE_RADIUS_END_CURVE, age) * (1.0 - 0.5 * end_cap);
            let warmup = if is_ct {
                0.0
            } else {
                0.24 * (1.0 - smoothstep(2.8, 4.4, age))
            };

            for (idx, &(site_pos, cell_strength)) in surviving_sites.iter().enumerate() {
                let seed = flame_seed(site_pos, fire.id, idx as u32);
                let emitter_age = if warmup > 0.0 {
                    age + (1.0 - (-5.0 * age).exp()) * warmup
                } else {
                    age
                };
                if is_ct {
                    self.emit_incendiary_center_site(
                        site_pos,
                        origin_world,
                        seed,
                        age,
                        life,
                        cell_strength,
                    );
                } else {
                    self.emit_molotov_main_site(
                        site_pos,
                        seed,
                        emitter_age,
                        sprite_radius,
                        cell_strength,
                    );
                    self.emit_molotov_center_site(
                        site_pos,
                        origin_world,
                        seed,
                        emitter_age,
                        cell_strength,
                    );
                }

                if let Some(bvh) = bvh {
                    self.emit_wall_climb_flames(
                        site_pos,
                        bvh,
                        is_ct,
                        age,
                        time_sec,
                        cell_strength,
                        mix_seed(fire.id, idx as u32 ^ 0xC11B),
                    );
                }
            }

            // 6) Exposed 6-sector perimeter rising flame ribbons (Molotov blue-purple / Incendiary cyan!).
            self.emit_perimeter_outline_trails(&surviving_sites, is_ct, age, life, fire.id, bvh);

            // 7) Dynamic flickering point light for `shadows_gpu`.
            if active_weight > 0.05 {
                let center = centroid / active_weight + Vec3::Y * 22.0;
                let flicker = 0.88
                    + 0.12 * (time_sec * 11.3 + (fire.id as f32) * 1.7).sin()
                    + 0.06 * (time_sec * 23.7 + (fire.id as f32) * 0.9).cos();
                let ignition_boost = 1.0 + 0.9 * (1.0 - smoothstep(0.0, 0.55, age));
                let color = if is_ct && age < 0.55 {
                    let blend = smoothstep(0.05, 0.55, age);
                    [
                        0.68 + 0.32 * blend,
                        0.82 - 0.32 * blend,
                        1.00 - 0.82 * blend,
                    ]
                } else if is_ct {
                    [1.0, 0.54, 0.22]
                } else {
                    [1.0, 0.40, 0.10]
                };
                let spread_r =
                    (140.0 + (surviving_sites.len() as f32 * 8.0).min(140.0)).min(280.0);
                self.point_lights.push(DynamicPointLight {
                    center_world: center,
                    color,
                    radius: spread_r,
                    intensity: 3.2
                        * flicker
                        * ignition_boost
                        * (active_weight / 4.0).clamp(0.35, 1.4),
                });
            }
        }
    }

    fn resolve_flame_sites(
        &self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        bvh: Option<&WorldCollisionBvh>,
    ) -> Vec<Vec3> {
        if !fire.flames_source.is_empty() {
            return fire
                .flames_source
                .iter()
                .map(|&p| project_to_ground(source_to_world(p), bvh))
                .collect();
        }

        if let Some(edge) = &self.edge_template
            && !edge.positions.is_empty()
        {
            let mut sites = Vec::new();
            let step = (edge.positions.len() / 12).max(1);
            let rot = hash01(fire.id as u32) * std::f32::consts::TAU;
            let (s, c) = rot.sin_cos();
            let scale = (fire.radius / 140.0).clamp(0.5, 1.5);
            for p in edge.positions.iter().step_by(step).take(14) {
                let rx = (p[0] * c - p[1] * s) * scale;
                let ry = (p[0] * s + p[1] * c) * scale;
                let world_p = origin_world + Vec3::new(rx, p[2] * scale, -ry);
                sites.push(project_to_ground(world_p, bvh));
            }
            if let Some(filler) = &self.filler_template {
                let fstep = (filler.positions.len() / 6).max(1);
                for p in filler.positions.iter().step_by(fstep).take(6) {
                    let rx = (p[0] * c - p[1] * s) * scale;
                    let ry = (p[0] * s + p[1] * c) * scale;
                    let world_p = origin_world + Vec3::new(rx, p[2] * scale, -ry);
                    sites.push(project_to_ground(world_p, bvh));
                }
            }
            if !sites.is_empty() {
                return sites;
            }
        }

        let mut sites = Vec::with_capacity(FALLBACK_FLAME_COUNT);
        let base_turn = hash01(fire.id as u32) * std::f32::consts::TAU;
        let max_r = fire.radius.clamp(60.0, 200.0) * 0.8;
        let spread = smoothstep(0.0, 0.65, fire.age_sec).max(0.25);
        for i in 0..FALLBACK_FLAME_COUNT {
            let frac = i as f32 / FALLBACK_FLAME_COUNT as f32;
            let r = max_r * frac.sqrt() * spread;
            let ang = base_turn + i as f32 * 2.399_963_2;
            let p = origin_world + Vec3::new(ang.cos() * r, 0.0, ang.sin() * r);
            sites.push(project_to_ground(p, bvh));
        }
        sites
    }

    /// Exact port of `968dc392:groundFireSprites.ts:molotovOriginGlows` + `molotovGasGlows`.
    fn emit_molotov_origin(
        &mut self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        age: f32,
        life: f32,
        atten: f32,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let origin_damping = fire_step_damping(0.8);
        let base_seed = hash01(fire.id as u32 ^ 0x51A7);

        // 1) Warm `molotov_fire01` origin flames (`id <= 7` on MainFire).
        let warm_fade = (1.0 - smoothstep(4.8, 5.7, age)) * atten;
        if warm_fade > 0.005 && !self.seq_pool.molotov_warm.is_empty() {
            let end = age.min(life).min(10.0);
            let latest = (end * (10.0 - 0.25 * end)).floor() as i32;
            for cycle in (1..=latest).rev() {
                let c = cycle as f32;
                let disc = (100.0 - c).max(0.0);
                let born = 2.0 * c / (10.0 + disc.sqrt());
                let elapsed = age - born;
                if elapsed >= 1.2 {
                    break;
                }
                if elapsed < 0.0 {
                    continue;
                }
                let mut rng = FireRng::new((base_seed + c * GOLDEN_STEP).fract());
                let lifetime = lerp(0.65, 1.2, rng.next());
                let t = elapsed / lifetime;
                if t >= 1.0 {
                    continue;
                }
                let seq_idx =
                    ((rng.next() * self.seq_pool.molotov_warm.len() as f32) as usize)
                        .min(self.seq_pool.molotov_warm.len() - 1);
                let birth_radius = lerp(28.0, 45.0, rng.next());
                let progress = t / (1.0 + (1.0 / 0.8 - 2.0) * (1.0 - t));
                let radius = birth_radius * lerp(1.5, 0.75, progress);
                let angle = rng.next() * std::f32::consts::TAU;
                let distance = 8.0 * rng.next().sqrt();
                let x = origin_world.x + distance * angle.cos();
                let z = origin_world.z - distance * angle.sin();
                let floor_y =
                    project_to_ground(Vec3::new(x, origin_world.y, z), bvh).y;
                let roll = lerp(-24.0_f32, 24.0, rng.next()).to_radians();
                let tint = rng.next();
                let alpha = 1.6
                    * lerp(0.471, 0.588, rng.next())
                    * warm_fade
                    * smoothstep(0.0, 0.08, t)
                    * (1.0 - smoothstep(0.5, 1.0, t));
                let rise = fire_movement(elapsed, 0.0, 150.0, origin_damping);
                let frame = sample_sequence_frame(
                    &self.seq_pool.molotov_warm[seq_idx],
                    fire_curve(MOLOTOV_ORIGIN_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + birth_radius * 0.1 + rise, z),
                    width: radius,
                    height: radius * 2.0,
                    roll_rad: roll,
                    color: [
                        srgb_u8_to_linear(lerp(244.0, 235.0, tint)),
                        srgb_u8_to_linear(lerp(237.0, 172.0, tint)),
                        srgb_u8_to_linear(lerp(208.0, 95.0, tint)),
                        alpha,
                    ],
                    sheet: FireSheetId::MainFire,
                    shader_kind: FireShaderKind::MolotovWarm,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            }
        }

        // 2) Rising Molotov gas wisps (`IncendiaryGas` BC3 sheet).
        let gas_fade = (1.0 - smoothstep(4.4, 5.5, age)) * atten;
        if gas_fade > 0.005 && !self.seq_pool.incendiary_gas.is_empty() {
            let end = age.min(0.9 * life);
            let latest = (end * (10.0 - 0.4 * end)).floor() as i32;
            let ignition_spread = lerp(2.0, 1.0, smoothstep(0.4, 1.2, age));
            for cycle in (1..=latest).rev() {
                let c = cycle as f32;
                let disc = (100.0 - 1.6 * c).max(0.0);
                let born = 2.0 * c / (10.0 + disc.sqrt());
                let elapsed = age - born;
                if elapsed >= 1.5 {
                    break;
                }
                if elapsed < 0.0 {
                    continue;
                }
                let t = elapsed / lerp(0.75, 1.5, born.fract());
                if t >= 1.0 {
                    continue;
                }
                let mut rng = FireRng::new((base_seed + (c + 0.5) * GOLDEN_STEP).fract());
                let angle = std::f32::consts::TAU * rng.next();
                let reach =
                    rng.next().cbrt() * lerp(5.0, 50.0, ((born - 2.0) / 6.0).clamp(0.0, 1.0));
                let x = origin_world.x + reach * angle.cos();
                let z = origin_world.z - reach * angle.sin();
                let floor_y =
                    project_to_ground(Vec3::new(x, origin_world.y, z), bvh).y;
                let base = lerp(24.0, 55.0, (born % 0.65) / 0.65);
                let radius = base * lerp(0.8, 1.2, t) * ignition_spread;
                let rise = fire_movement(elapsed, 20.0 * rng.next(), 250.0, origin_damping);
                let seq_idx =
                    ((rng.next() * self.seq_pool.incendiary_gas.len() as f32) as usize)
                        .min(self.seq_pool.incendiary_gas.len() - 1);
                let tint = rng.next();
                let roll = lerp(-45.0_f32, 45.0, born.fract()).to_radians();
                let alpha = gas_fade
                    * lerp(0.784, 0.98, rng.next())
                    * smoothstep(0.0, 0.15, t)
                    * (1.0 - smoothstep(0.5, 1.0, t));
                let frame = sample_sequence_frame(
                    &self.seq_pool.incendiary_gas[seq_idx],
                    fire_curve(MOLOTOV_GAS_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + 16.0 + 0.1 * base + rise, z),
                    width: radius,
                    height: radius * 2.0,
                    roll_rad: roll,
                    color: [
                        srgb_u8_to_linear(lerp(244.0, 231.0, tint)),
                        srgb_u8_to_linear(lerp(237.0, 215.0, tint)),
                        srgb_u8_to_linear(lerp(162.0, 160.0, tint)),
                        alpha,
                    ],
                    sheet: FireSheetId::IncendiaryGas,
                    shader_kind: FireShaderKind::MolotovGas,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            }
        }
    }

    /// Exact port of `968dc392:groundFireSprites.ts:mainGlows`.
    fn emit_molotov_main_site(
        &mut self,
        site_pos: Vec3,
        seed: f32,
        age: f32,
        radius_scale: f32,
        strength: f32,
    ) {
        if self.seq_pool.main.is_empty() {
            return;
        }
        let main_damping = fire_step_damping(0.95);
        let phase = FireRng::new(seed).next();
        let latest = (emission_count(age, 1.0, 5.0) + phase).floor() as i32;
        for cycle in (0..=latest).rev() {
            let born = emission_time(cycle as f32, phase, 1.0, 5.0);
            let elapsed = age - born;
            if born < 0.0 || elapsed >= 1.1 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
            let lifespan = 1.0 + rng.next() * 0.1;
            let t = elapsed / lifespan;
            if t >= 1.0 {
                continue;
            }
            let seq_idx = ((rng.next() * self.seq_pool.main.len() as f32) as usize)
                .min(self.seq_pool.main.len() - 1);
            let radius = 20.0 + 45.0 * rng.next();
            let growth = t / ((1.0 / 0.75 - 2.0) * (1.0 - t) + 1.0);
            let size = 2.0 * radius * radius_scale * lerp(0.5, 1.0, growth);
            let jitter_x = (rng.next() - 0.5) * 10.0;
            let jitter_z = -(rng.next() - 0.5) * 10.0;
            let fade = 1.0 - smoothstep(0.85, 1.0, t);
            let alpha = smoothstep(0.0, 0.1, t) * fade * strength;
            let tint = rng.next();
            let ch = |end: f32| {
                let v = lerp(1.0, end / 255.0, tint) * fade;
                srgb_unit_to_linear(v)
            };
            let roll = lerp(-60.0_f32, 90.0, rng.next()).to_radians();
            let birth_y = site_pos.y - 10.0 * rng.next() + radius * lerp(0.01, 0.1, rng.next());
            let rise = fire_movement(elapsed, 0.0, 75.0, main_damping);
            let frame = sample_sequence_frame(
                &self.seq_pool.main[seq_idx],
                fire_curve(FIRE_ANIMATION_CURVE, t),
            );
            self.particles.push(FireParticle {
                pos_world: Vec3::new(site_pos.x + jitter_x, birth_y + rise, site_pos.z + jitter_z),
                width: size * 0.5,
                height: size,
                roll_rad: roll,
                color: [ch(117.0), ch(118.0), ch(112.0), alpha],
                sheet: FireSheetId::MainFire,
                shader_kind: FireShaderKind::MolotovMain,
                frame,
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: size * 0.5,
            });
        }
    }

    /// Exact port of `968dc392:groundFireSprites.ts:centerGlows`.
    fn emit_molotov_center_site(
        &mut self,
        site_pos: Vec3,
        origin_world: Vec3,
        point_seed: f32,
        age: f32,
        strength: f32,
    ) {
        if self.seq_pool.molotov_center.is_empty() {
            return;
        }
        let center_damping = fire_step_damping(0.925);
        let seed = (point_seed + 0.382).fract();
        let phase = FireRng::new(seed).next();
        let latest = (emission_count(age, 0.7, 6.0) + phase).floor() as i32;
        let distance = site_pos.distance(origin_world);
        let spread = ((distance - 25.0) / 225.0).clamp(0.0, 1.0);
        let parent_radius = 30.0;
        for cycle in (0..=latest).rev() {
            let born = emission_time(cycle as f32, phase, 0.7, 6.0);
            let elapsed = age - born;
            if born < 0.0 || elapsed >= 2.0 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
            let lifetime = (1.0 + rng.next()) * lerp(0.75, 1.0, spread);
            let t = elapsed / lifetime;
            if t >= 1.0 {
                continue;
            }
            let seq_idx = ((rng.next() * self.seq_pool.molotov_center.len() as f32) as usize)
                .min(self.seq_pool.molotov_center.len() - 1);
            let radius =
                (parent_radius * lerp(1.1, 0.5, spread) * lerp(0.6, 1.2, t)).clamp(10.0, 55.0);
            let y = site_pos.y - 5.0 + 7.0 * rng.next();
            let intensity = lerp(0.392, 0.588, rng.next())
                * smoothstep(0.0, 0.125, t)
                * (1.0 - smoothstep(0.5, 1.0, t))
                * strength;
            let roll = lerp(-60.0_f32, 90.0, rng.next()).to_radians();
            let rise = fire_movement(elapsed, 0.0, 35.0, center_damping);
            let frame = sample_sequence_frame(&self.seq_pool.molotov_center[seq_idx], t);
            self.particles.push(FireParticle {
                pos_world: Vec3::new(site_pos.x, y + rise, site_pos.z),
                width: radius,
                height: radius * 2.0,
                roll_rad: roll,
                color: [1.0, 0.86, 0.62, intensity],
                sheet: FireSheetId::MolotovCenter,
                shader_kind: FireShaderKind::MolotovCenter,
                frame,
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: radius,
            });
        }
    }

    /// CT Incendiary origin ignition burst, pressurized spray, and warm origin flames
    /// matching `968dc392:incendiaryFlames.ts`.
    fn emit_incendiary_origin(
        &mut self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        age: f32,
        life: f32,
        atten: f32,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let origin_damping = fire_step_damping(0.8);
        let base_seed = hash01(fire.id as u32 ^ 0xC710);

        // 1) CT Ignition Burst (0..1.65s).
        if age < 1.65 && !self.seq_pool.ct_ignition_burst.is_empty() {
            let burst_fade = (1.0 - smoothstep(0.72, 1.65, age)) * atten;
            for i in 0..6u32 {
                let mut rng = FireRng::new((base_seed + i as f32 * GOLDEN_STEP).fract());
                let life_i = lerp(1.2, 2.2, rng.next());
                let t = (age / life_i).clamp(0.0, 1.0);
                if t >= 1.0 {
                    continue;
                }
                let seq_idx =
                    ((rng.next() * self.seq_pool.ct_ignition_burst.len() as f32) as usize)
                        .min(self.seq_pool.ct_ignition_burst.len() - 1);
                let ang = (i as f32 / 6.0) * std::f32::consts::TAU + (rng.next() - 0.5) * 0.65;
                let reach = (8.0 + 36.0 * t) * (0.65 + 0.5 * rng.next());
                let lift = 10.0 + fire_movement(age, 18.0 * rng.next(), 15.0, origin_damping);
                let radius = (12.0 + 28.0 * smoothstep(0.0, 0.8, t)) * lerp(0.8, 1.25, rng.next());
                let frame = sample_sequence_frame(
                    &self.seq_pool.ct_ignition_burst[seq_idx],
                    fire_curve(IGNITION_BURST_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: origin_world + Vec3::new(ang.cos() * reach, lift, -ang.sin() * reach),
                    width: radius,
                    height: radius * 1.4,
                    roll_rad: (rng.next() - 0.5) * 0.8,
                    color: [1.0, 1.1, 1.35, burst_fade * (1.0 - smoothstep(0.3, 1.0, t))],
                    sheet: FireSheetId::CtIgnitionBurst,
                    shader_kind: FireShaderKind::CtIgnitionBurst,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            }
        }

        // 2) CT Ignition Spray (0..1.0s).
        if age < 1.0 && !self.seq_pool.main.is_empty() {
            let spray_fade = (1.0 - smoothstep(0.2, 1.0, age)) * atten;
            for i in 0..5u32 {
                let mut rng = FireRng::new((base_seed + 0.31 + i as f32 * GOLDEN_STEP).fract());
                let ang = (i as f32 / 5.0) * std::f32::consts::TAU + (rng.next() - 0.5) * 0.5;
                let reach = 14.0 + 52.0 * age * (0.7 + 0.5 * rng.next());
                let lift = 8.0 + 26.0 * age * (1.0 - 0.45 * age);
                let seq_idx = ((rng.next() * self.seq_pool.main.len() as f32) as usize)
                    .min(self.seq_pool.main.len() - 1);
                let frame = sample_sequence_frame(
                    &self.seq_pool.main[seq_idx],
                    fire_curve(IGNITION_SPRAY_FRAMES, age),
                );
                self.particles.push(FireParticle {
                    pos_world: origin_world + Vec3::new(ang.cos() * reach, lift, -ang.sin() * reach),
                    width: 10.0 + 12.0 * age,
                    height: 18.0 + 22.0 * age,
                    roll_rad: (rng.next() - 0.5) * 1.0,
                    color: [
                        srgb_u8_to_linear(251.0),
                        srgb_u8_to_linear(202.0),
                        srgb_u8_to_linear(159.0),
                        spray_fade * 0.45,
                    ],
                    sheet: FireSheetId::MainFire,
                    shader_kind: FireShaderKind::CtIgnitionSpray,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: 12.0,
                });
            }
        }

        // 3) Incendiary warm core flames + gas wisps near origin.
        let end = age.min(life).min(10.0);
        let latest = (end * (10.0 - 0.25 * end)).floor() as i32;
        for cycle in (1..=latest).rev() {
            let c = cycle as f32;
            let disc = (100.0 - c).max(0.0);
            let born = 2.0 * c / (10.0 + disc.sqrt());
            let elapsed = age - born;
            if elapsed >= 1.4 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((base_seed + c * GOLDEN_STEP).fract());
            let t = elapsed / lerp(0.7, 1.35, rng.next());
            if t >= 1.0 {
                continue;
            }
            let angle = rng.next() * std::f32::consts::TAU;
            let dist = 28.0 * rng.next().sqrt();
            let x = origin_world.x + dist * angle.cos();
            let z = origin_world.z - dist * angle.sin();
            let floor_y = project_to_ground(Vec3::new(x, origin_world.y, z), bvh).y;
            let radius = lerp(24.0, 44.0, rng.next()) * lerp(0.75, 1.15, t);
            let rise = fire_movement(elapsed, 0.0, 140.0, origin_damping);
            let alpha = atten
                * lerp(0.45, 0.72, rng.next())
                * smoothstep(0.0, 0.1, t)
                * (1.0 - smoothstep(0.55, 1.0, t));
            if cycle % 2 == 0 && !self.seq_pool.incendiary_fire.is_empty() {
                let seq_idx =
                    ((rng.next() * self.seq_pool.incendiary_fire.len() as f32) as usize)
                        .min(self.seq_pool.incendiary_fire.len() - 1);
                let frame = sample_sequence_frame(
                    &self.seq_pool.incendiary_fire[seq_idx],
                    fire_curve(MOLOTOV_ORIGIN_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + 10.0 + rise, z),
                    width: radius,
                    height: radius * 2.0,
                    roll_rad: (rng.next() - 0.5) * 0.8,
                    color: [1.0, 0.92, 0.78, alpha],
                    sheet: FireSheetId::IncendiaryOutline,
                    shader_kind: FireShaderKind::IncendiaryFlame,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: 0.0,
                    angular_radius: radius,
                });
            } else if !self.seq_pool.incendiary_gas.is_empty() {
                let seq_idx =
                    ((rng.next() * self.seq_pool.incendiary_gas.len() as f32) as usize)
                        .min(self.seq_pool.incendiary_gas.len() - 1);
                let frame = sample_sequence_frame(
                    &self.seq_pool.incendiary_gas[seq_idx],
                    fire_curve(MOLOTOV_GAS_FRAMES, t),
                );
                self.particles.push(FireParticle {
                    pos_world: Vec3::new(x, floor_y + 16.0 + rise, z),
                    width: radius * 0.9,
                    height: radius * 1.8,
                    roll_rad: (rng.next() - 0.5) * 1.0,
                    color: [0.95, 0.90, 0.72, alpha * 0.85],
                    sheet: FireSheetId::IncendiaryGas,
                    shader_kind: FireShaderKind::IncendiaryGas,
                    frame,
                    orientation: FireOrientation::Billboard,
                    extra: gas_alpha_reference(age),
                    angular_radius: radius * 0.9,
                });
            }
        }
    }

    /// CT Incendiary per-site teal-cyan center flames (`id <= 5` on `IncendiaryOutline`).
    fn emit_incendiary_center_site(
        &mut self,
        site_pos: Vec3,
        origin_world: Vec3,
        point_seed: f32,
        age: f32,
        life: f32,
        strength: f32,
    ) {
        if self.seq_pool.incendiary_center.is_empty() {
            return;
        }
        let damping = fire_step_damping(0.95);
        let seed = (point_seed + 0.382).fract();
        let phase = FireRng::new(seed).next();
        let latest = (emission_count(age, 0.85, (life - 1.0).max(1.0)) + phase).floor() as i32;
        let distance = site_pos.distance(origin_world);
        let spread = ((distance - 25.0) / 225.0).clamp(0.0, 1.0);
        for cycle in (0..=latest).rev() {
            let born = emission_time(cycle as f32, phase, 0.85, (life - 1.0).max(1.0));
            let elapsed = age - born;
            if born < 0.0 || elapsed >= 1.8 {
                break;
            }
            if elapsed < 0.0 {
                continue;
            }
            let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
            let lifetime = (0.9 + 0.8 * rng.next()) * lerp(0.8, 1.0, spread);
            let t = elapsed / lifetime;
            if t >= 1.0 {
                continue;
            }
            let seq_idx = ((rng.next() * self.seq_pool.incendiary_center.len() as f32) as usize)
                .min(self.seq_pool.incendiary_center.len() - 1);
            let radius = (28.0 * lerp(1.1, 0.6, spread) * lerp(0.6, 1.15, t)).clamp(12.0, 48.0);
            let intensity = lerp(0.35, 0.62, rng.next())
                * smoothstep(0.0, 0.12, t)
                * (1.0 - smoothstep(0.55, 1.0, t))
                * strength;
            let rise = fire_movement(elapsed, 0.0, 40.0, damping);
            let frame = sample_sequence_frame(&self.seq_pool.incendiary_center[seq_idx], t);
            self.particles.push(FireParticle {
                pos_world: Vec3::new(site_pos.x, site_pos.y + 4.0 + rise, site_pos.z),
                width: radius,
                height: radius * 2.0,
                roll_rad: lerp(-45.0_f32, 45.0, rng.next()).to_radians(),
                color: [1.0, 0.96, 0.88, intensity],
                sheet: FireSheetId::IncendiaryOutline,
                shader_kind: FireShaderKind::IncendiaryCenter,
                frame,
                orientation: FireOrientation::Billboard,
                extra: 0.0,
                angular_radius: radius,
            });
        }
    }

    /// Probes horizontal rays around a ground flame cell to detect adjacent walls or stair risers
    /// and emits vertical climbing flames hugging the obstacle.
    #[allow(clippy::too_many_arguments)]
    fn emit_wall_climb_flames(
        &mut self,
        site_pos: Vec3,
        bvh: &WorldCollisionBvh,
        is_ct: bool,
        age: f32,
        time_sec: f32,
        strength: f32,
        seed: u32,
    ) {
        let probe_origin = site_pos + Vec3::Y * 10.0;
        let mut emitted = 0usize;
        let seqs = if is_ct {
            &self.seq_pool.incendiary_outline
        } else {
            &self.seq_pool.molotov_outline
        };
        if seqs.is_empty() {
            return;
        }
        for ray_i in 0..CLIMB_PROBE_RAYS {
            if emitted >= 2 {
                break;
            }
            let ang = (ray_i as f32 / CLIMB_PROBE_RAYS as f32) * std::f32::consts::TAU;
            let dir = Vec3::new(ang.cos(), 0.0, ang.sin());
            let Some(hit) = bvh.raycast(probe_origin, dir, CLIMB_REACH) else {
                continue;
            };
            if hit.normal.y.abs() > 0.45 {
                continue;
            }
            let s = seed.wrapping_add(ray_i as u32 * 41);
            let proximity = (1.0 - hit.t / CLIMB_REACH).clamp(0.2, 1.0);
            let climb_h = 28.0 + 24.0 * proximity;
            let climb_w = 14.0 + 8.0 * proximity;
            let t = ((time_sec + age * 0.5) * 1.45 + hash01(s)).fract();
            let seq_idx = ((hash01(s ^ 0x33) * seqs.len() as f32) as usize).min(seqs.len() - 1);
            let frame = sample_sequence_frame(&seqs[seq_idx], t);
            let warming = smoothstep(0.65, 1.0, t);
            let col = if is_ct {
                [1.0, 1.0, 1.0, strength * proximity * 0.72]
            } else {
                [
                    1.0,
                    1.0 - 0.74 * warming,
                    1.0 - warming,
                    strength * proximity * 0.72,
                ]
            };
            self.particles.push(FireParticle {
                pos_world: hit.point + hit.normal * 2.5 + Vec3::Y * (climb_h * 0.42),
                width: climb_w,
                height: climb_h,
                roll_rad: 0.0,
                color: col,
                sheet: if is_ct {
                    FireSheetId::IncendiaryOutline
                } else {
                    FireSheetId::MolotovOutline
                },
                shader_kind: if is_ct {
                    FireShaderKind::IncendiaryOutline
                } else {
                    FireShaderKind::MolotovOutline
                },
                frame,
                orientation: FireOrientation::WallClimb { normal: hit.normal },
                extra: 0.0,
                angular_radius: 0.0,
            });
            emitted += 1;
        }
    }

    /// Reconstructs exposed 6-sector perimeter anchors and emits CS2 rising flame trail ribbons
    /// (`molotovTrails` / `incendiaryTrails`) with iconic blue-purple (Molotov) & cyan (Incendiary)
    /// `outline_gradient` ramps!
    fn emit_perimeter_outline_trails(
        &mut self,
        sites: &[(Vec3, f32)],
        is_ct: bool,
        age: f32,
        life: f32,
        fire_id: u64,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let seqs = if is_ct {
            &self.seq_pool.incendiary_outline
        } else {
            &self.seq_pool.molotov_outline
        };
        if seqs.is_empty() {
            return;
        }
        let trail_damping = fire_step_damping(0.99);
        let diam_sq = (2.0 * OUTLINE_RADIUS) * (2.0 * OUTLINE_RADIUS);
        let opacity = if is_ct {
            smoothstep(0.0, 0.7, life - age)
        } else {
            0.75 * smoothstep(0.0, 0.7, life - age)
        };
        if opacity <= 0.01 {
            return;
        }

        for (i, &(pos, strength)) in sites.iter().enumerate() {
            let mut covered_mask = 0u8;
            for (j, &(other, _)) in sites.iter().enumerate() {
                if i == j || (other.y - pos.y).abs() > 14.0 {
                    continue;
                }
                // Source horizontal plane: dx = other.x - pos.x, dy_src = -(other.z - pos.z)
                let dx = other.x - pos.x;
                let dy = -(other.z - pos.z);
                let dist_sq = dx * dx + dy * dy;
                if dist_sq > diam_sq || dist_sq < 1e-4 {
                    continue;
                }
                for s in 0..OUTLINE_SECTORS {
                    let heading = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                    let sx = OUTLINE_RADIUS * heading.cos();
                    let sy = OUTLINE_RADIUS * heading.sin();
                    if 2.0 * (dx * sx + dy * sy) >= dist_sq {
                        covered_mask |= 1u8 << s;
                    }
                }
            }

            for s in 0..OUTLINE_SECTORS {
                if (covered_mask & (1u8 << s)) != 0 {
                    continue;
                }
                let heading = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                // Source heading h -> world offset (+cos(h), 0, -sin(h))
                let raw_rim = pos
                    + Vec3::new(
                        OUTLINE_RADIUS * heading.cos(),
                        0.0,
                        -OUTLINE_RADIUS * heading.sin(),
                    );
                let rim_pos = project_to_ground(raw_rim, bvh);
                let seed = flame_seed(rim_pos, fire_id, (i * 16 + s) as u32);
                let reach = 60.0;
                let inward_probe = rim_pos
                    + Vec3::new(-reach * heading.cos(), 0.0, reach * heading.sin());
                let inward_floor_y = project_to_ground(inward_probe, bvh).y;

                // Two overlapping rising trails per second per rim anchor (matching `molotovTrails`).
                let latest = (age.min(life * 0.9) * 2.0 + seed).floor() as i32;
                if latest < 1 {
                    continue;
                }
                let first_cycle = (latest - 2).max(1);
                for cycle in (first_cycle..=latest).rev() {
                    let elapsed = age - (cycle as f32 - seed) * 0.5;
                    if elapsed < 0.0 {
                        continue;
                    }
                    let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
                    let lifetime = lerp(0.5, 1.5, rng.next());
                    let t = elapsed / lifetime;
                    if t >= 1.0 {
                        continue;
                    }
                    let seq_idx =
                        ((rng.next() * seqs.len() as f32) as usize).min(seqs.len() - 1);
                    let radius = lerp(20.0, 30.0, rng.next())
                        * lerp(0.5, 1.0, t / (1.0 + (1.0 / 0.85 - 2.0) * (1.0 - t)));
                    let drift = fire_movement(elapsed, 50.0, 0.0, trail_damping).min(reach);
                    let rise = fire_movement(elapsed, 0.0, 20.0, trail_damping)
                        + (inward_floor_y - rim_pos.y) * (drift / reach);
                    let horizontal = 5.0 + drift + 0.1 * elapsed / FIRE_MOTION_STEP;
                    let distance = horizontal.hypot(rise).max(1.0);
                    let length =
                        (1.18 * distance * lerp(0.75, 1.2, rng.next())).clamp(18.0, 80.0);
                    let width = (1.18 * radius).min(length * 0.5);
                    let fade_in = smoothstep(0.0, lerp(0.05, 0.10, rng.next()), t);
                    let fade_out = 1.0 - smoothstep(1.0 - lerp(0.80, 0.90, rng.next()), 1.0, t);
                    let alpha = fade_in * fade_out * opacity * strength;
                    if alpha <= 0.005 {
                        continue;
                    }
                    let warming = smoothstep(0.6, 1.0, t);
                    let color = if is_ct {
                        [1.0, 1.0, 1.0, alpha]
                    } else {
                        [1.0, 1.0 - 0.74 * warming, 1.0 - warming, alpha]
                    };
                    // Keep perimeter trails rising visibly off sloped cobblestones/stairs.
                    let lift = (rise / distance).clamp(0.45, 0.88);
                    let frame = sample_sequence_frame(&seqs[seq_idx], t);
                    self.particles.push(FireParticle {
                        pos_world: rim_pos + Vec3::Y * 3.5,
                        width,
                        height: length,
                        roll_rad: heading,
                        color,
                        sheet: if is_ct {
                            FireSheetId::IncendiaryOutline
                        } else {
                            FireSheetId::MolotovOutline
                        },
                        shader_kind: if is_ct {
                            FireShaderKind::IncendiaryOutline
                        } else {
                            FireShaderKind::MolotovOutline
                        },
                        frame,
                        orientation: FireOrientation::Trail {
                            heading_rad: heading,
                            lift,
                            incendiary: is_ct,
                        },
                        extra: 0.0,
                        angular_radius: 0.0,
                    });
                }
            }
        }
    }

    /// Uploads uniform buffers, projected inferno fields, and fire sprite geometry for `shaders/fire.wgsl`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &FxRenderParams,
        inv_view_proj: Mat4,
        viewport_rect: [f32; 4],
        scene_depth_view: Option<&wgpu::TextureView>,
        smoke_noise_3d_view: Option<&wgpu::TextureView>,
    ) {
        self.prepare_with_smoke(
            device,
            queue,
            params,
            inv_view_proj,
            viewport_rect,
            scene_depth_view,
            smoke_noise_3d_view,
            None,
        );
    }

    /// Uploads uniform buffers, smoke-occluded bloom slots (`968dc392:fireBloomSmoke.ts`),
    /// projected inferno fields, and fire sprite geometry for `shaders/fire.wgsl`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_with_smoke(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &FxRenderParams,
        inv_view_proj: Mat4,
        viewport_rect: [f32; 4],
        scene_depth_view: Option<&wgpu::TextureView>,
        smoke_noise_3d_view: Option<&wgpu::TextureView>,
        smoke_atlas_3d_view: Option<&wgpu::TextureView>,
    ) {
        let frame_u = FireFrameUniforms {
            view_proj: params.view_proj.to_cols_array_2d(),
            inv_view_proj: inv_view_proj.to_cols_array_2d(),
            eye_pos: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.time_sec,
            ],
            depth_params: [
                params.z_near,
                params.z_far,
                if params.soft_depth_enabled && scene_depth_view.is_some() {
                    1.0
                } else {
                    0.0
                },
                if self.has_native_sheets { 1.0 } else { 0.0 },
            ],
            viewport_rect,
            clip_plane: params.clip_plane,
            molotov_radiance: self.molotov_radiance,
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&frame_u));

        let mut bloom_slots = [BloomSmokeSlotGpu::zeroed(); MAX_BLOOM_SMOKE_SLOTS];
        let active_smoke_slots = if smoke_atlas_3d_view.is_some() {
            let count = self.bloom_smoke_slots.len().min(MAX_BLOOM_SMOKE_SLOTS);
            for (i, slot) in self.bloom_smoke_slots.iter().take(count).enumerate() {
                bloom_slots[i] = BloomSmokeSlotGpu {
                    origin_opacity: [
                        slot.origin_world.x,
                        slot.origin_world.y,
                        slot.origin_world.z,
                        slot.opacity,
                    ],
                    aabb_min_slot: [
                        slot.aabb_min.x,
                        slot.aabb_min.y,
                        slot.aabb_min.z,
                        slot.slot as f32,
                    ],
                    aabb_max_mix: [
                        slot.aabb_max.x,
                        slot.aabb_max.y,
                        slot.aabb_max.z,
                        slot.field_mix,
                    ],
                };
            }
            count as u32
        } else {
            0
        };
        let bloom_smoke_u = FireBloomSmokeUniforms {
            counts: [active_smoke_slots, 0, 0, 0],
            slots: bloom_slots,
        };
        queue.write_buffer(&self.bloom_smoke_buf, 0, bytemuck::bytes_of(&bloom_smoke_u));

        self.prepared_frame_bg = Some(self.pipelines.create_frame_bg(
            device,
            &self.frame_buf,
            &self.bloom_smoke_buf,
            scene_depth_view,
            smoke_noise_3d_view,
            smoke_atlas_3d_view,
        ));

        // 1) Upload active projected ground inferno fields (`inferno_pc_50_ps`).
        self.active_field_count = self.active_fields.len().min(MAX_ACTIVE_FIRE_FIELDS);
        for (i, field) in self
            .active_fields
            .iter()
            .take(self.active_field_count)
            .enumerate()
        {
            let mut sites = [[0.0_f32; 4]; INFERNO_MAX_SITES];
            for (s_idx, &site) in field.sites.iter().take(INFERNO_MAX_SITES).enumerate() {
                sites[s_idx] = site;
            }
            let tint = if field.is_incendiary {
                [0.08, 0.012, 0.004, 1.0]
            } else {
                [0.08, 0.026, 0.004, 1.0]
            };
            let u = InfernoFieldUniforms {
                sites,
                params: [
                    field.sites.len() as f32,
                    field.fire_age,
                    field.strength,
                    if field.is_incendiary { 1.0 } else { 0.0 },
                ],
                tint,
                box_min: [field.box_min.x, field.box_min.y, field.box_min.z, 0.0],
                box_max: [field.box_max.x, field.box_max.y, field.box_max.z, 0.0],
            };
            queue.write_buffer(&self.field_bufs[i], 0, bytemuck::bytes_of(&u));
        }

        // 2) Pack sprite quads in two phases:
        //    Phase A (`outline_pass == false`): Additive core flames (`MainFire`, `MolotovCenter`, etc.)
        //    Phase B (`outline_pass == true`): Alpha-blended blue-purple / cyan perimeter outline trails!
        self.cpu_verts.clear();
        self.cpu_indices.clear();
        self.batches.clear();

        for outline_pass in [false, true] {
            for sheet_idx in 0..FIRE_SHEET_COUNT {
                let idx_start = self.cpu_indices.len() as u32;
                for p in &self.particles {
                    if (p.sheet as usize) != sheet_idx
                        || p.shader_kind.is_outline_alpha_pass() != outline_pass
                    {
                        continue;
                    }
                    if self.cpu_indices.len() / 6 >= MAX_FIRE_QUADS {
                        break;
                    }
                    let mut color = p.color;
                    // Angular near-camera fade matching `968dc392:utilityEffectShaders.ts` lines 688-717.
                    if p.angular_radius > 0.0 {
                        let dist = (params.eye_pos - p.pos_world).length().max(1e-4);
                        let ratio = p.angular_radius / dist;
                        let (lo, hi) = if p.shader_kind == FireShaderKind::CtIgnitionBurst {
                            (0.8_f32, 0.925_f32)
                        } else {
                            (0.45_f32, 0.575_f32)
                        };
                        let ang_fade = if ratio <= lo {
                            1.0
                        } else if ratio >= hi {
                            0.0
                        } else {
                            (hi - ratio) / (hi - lo)
                        };
                        color[0] *= ang_fade;
                        color[1] *= ang_fade;
                        color[2] *= ang_fade;
                        color[3] *= ang_fade;
                        if color[3] < (1.0 / 255.0) {
                            continue;
                        }
                    }

                    let v_params = [
                        p.shader_kind as u32 as f32,
                        p.extra,
                        p.shader_kind.cover(),
                        p.shader_kind.depth_fade_width(),
                    ];

                    append_fire_quad(
                        &mut self.cpu_verts,
                        &mut self.cpu_indices,
                        p,
                        color,
                        v_params,
                        params,
                    );
                }
                let idx_count = self.cpu_indices.len() as u32 - idx_start;
                if idx_count > 0 {
                    self.batches.push(FireBatch {
                        sheet_idx,
                        index_start: idx_start,
                        index_count: idx_count,
                        outline_pass,
                    });
                }
            }
        }

        if !self.cpu_verts.is_empty() {
            queue.write_buffer(&self.sprite_vb, 0, bytemuck::cast_slice(&self.cpu_verts));
            queue.write_buffer(&self.sprite_ib, 0, bytemuck::cast_slice(&self.cpu_indices));
        }
    }

    /// Renders all 3 authentic CS2 fire passes:
    /// 1) Projected Ground Inferno Field (`inferno_pc_50_ps`)
    /// 2) Additive Fire Core
    /// 3) Alpha-Blended Molotov Blue-Purple / Incendiary Cyan Perimeter Outline Trails
    pub fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };

        // Pass 1: Projected Ground Inferno Field onto floor, stairs, and crates.
        if self.active_field_count > 0 {
            pass.set_pipeline(&self.pipelines.field_pipeline);
            pass.set_bind_group(0, frame_bg, &[]);
            for i in 0..self.active_field_count {
                pass.set_bind_group(1, &self.field_bgs[i], &[]);
                pass.draw(0..3, 0..1);
            }
        }

        if self.batches.is_empty() {
            return;
        }

        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);

        // Pass 2 (Additive Core) followed by Pass 3 (Alpha-Blended Perimeter Outlines).
        let mut bound_outline_pass: Option<bool> = None;
        for batch in &self.batches {
            if bound_outline_pass != Some(batch.outline_pass) {
                if batch.outline_pass {
                    pass.set_pipeline(&self.pipelines.sprite_outline_alpha);
                } else {
                    pass.set_pipeline(&self.pipelines.sprite_core_additive);
                }
                pass.set_bind_group(0, frame_bg, &[]);
                bound_outline_pass = Some(batch.outline_pass);
            }
            pass.set_bind_group(1, &self.sheet_bgs[batch.sheet_idx], &[]);
            pass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }

    /// Renders the dedicated CS2 smoke-occluded fire bloom pass (`fs_fire_bloom`) into a
    /// depth-tested HDR render pass (`DEPTH_FORMAT`, `sample_count`). Uses `molotov_radiance.y`
    /// (warm bloom), `.w` (gas bloom), and `fireBloomSmoke.ts` raymarched smoke transmission so
    /// fire blooms vibrantly in open air without leaking through smoke clouds.
    pub fn render_bloom<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.draw_bloom_batches(
            pass,
            &self.pipelines.sprite_bloom_additive,
            &self.pipelines.sprite_bloom_outline_alpha,
        );
    }

    /// Renders the dedicated CS2 smoke-occluded fire bloom pass (`fs_fire_bloom`) into an
    /// isolated single-sample HDR bloom buffer without a depth attachment (soft depth occlusion
    /// is evaluated from `scene_depth`).
    pub fn render_bloom_isolated<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.draw_bloom_batches(
            pass,
            &self.pipelines.sprite_bloom_isolated_additive,
            &self.pipelines.sprite_bloom_isolated_outline_alpha,
        );
    }

    fn draw_bloom_batches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        additive_pipe: &'a wgpu::RenderPipeline,
        outline_pipe: &'a wgpu::RenderPipeline,
    ) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        if self.batches.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);

        let mut bound_outline_pass: Option<bool> = None;
        for batch in &self.batches {
            if bound_outline_pass != Some(batch.outline_pass) {
                if batch.outline_pass {
                    pass.set_pipeline(outline_pipe);
                } else {
                    pass.set_pipeline(additive_pipe);
                }
                pass.set_bind_group(0, frame_bg, &[]);
                bound_outline_pass = Some(batch.outline_pass);
            }
            pass.set_bind_group(1, &self.sheet_bgs[batch.sheet_idx], &[]);
            pass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }
}

/// Appends one fire quad with exact `cropped`/`uncropped` sub-rect framing matching
/// `968dc392:utilityEffectShaders.ts` lines 551-626.
fn append_fire_quad(
    verts: &mut Vec<FireSpriteVertex>,
    indices: &mut Vec<u32>,
    p: &FireParticle,
    color: [f32; 4],
    v_params: [f32; 4],
    params: &FxRenderParams,
) {
    let c = p.frame.cropped;
    let u = p.frame.uncropped;
    let span_u = (u[2] - u[0]).max(1e-6);
    let span_v = (u[3] - u[1]).max(1e-6);
    // Exact local corner coordinates in [-1, 1] placing the cropped pixel region inside the uncropped frame.
    let lx0 = ((c[0] - u[0]) / span_u) * 2.0 - 1.0;
    let lx1 = ((c[2] - u[0]) / span_u) * 2.0 - 1.0;
    let ly_top = (1.0 - (c[1] - u[1]) / span_v) * 2.0 - 1.0;
    let ly_bot = (1.0 - (c[3] - u[1]) / span_v) * 2.0 - 1.0;

    // 4 corners: BL, BR, TR, TL with exact cropped UVs (V grows down: top = c[1], bot = c[3]).
    let local_corners: [(f32, f32, [f32; 2]); 4] = [
        (lx0, ly_bot, [c[0], c[3]]),
        (lx1, ly_bot, [c[2], c[3]]),
        (lx1, ly_top, [c[2], c[1]]),
        (lx0, ly_top, [c[0], c[1]]),
    ];

    let base = verts.len() as u32;
    let to_cam = (params.eye_pos - p.pos_world).normalize_or_zero();

    match p.orientation {
        FireOrientation::Billboard => {
            let (sr, cr) = p.roll_rad.sin_cos();
            let radius = p.width;
            for (lx, ly, uv) in local_corners {
                // CS2 billboard card rotation in camera plane (matching `utilityEffectShaders.ts:606`).
                let cx = cr * lx - sr * ly;
                let cy = sr * lx + cr * ly;
                let offset = (params.camera_right * cx + params.camera_up * cy) * radius;
                verts.push(FireSpriteVertex {
                    pos: (p.pos_world + offset).to_array(),
                    uv,
                    color,
                    params: v_params,
                });
            }
        }
        FireOrientation::Trail {
            heading_rad,
            lift,
            incendiary,
        } => {
            let horiz = (1.0 - lift * lift).max(0.0).sqrt();
            // Outward-tilted / inward-curling rising flame ribbon axis matching `utilityEffectShaders.ts:569,584`.
            let axis = if incendiary {
                Vec3::new(heading_rad.cos() * horiz, -lift, -heading_rad.sin() * horiz)
            } else {
                Vec3::new(-heading_rad.cos() * horiz, lift, heading_rad.sin() * horiz)
            };
            let raw_across = axis.cross(to_cam);
            let across = if raw_across.length() > 0.001 {
                raw_across.normalize()
            } else {
                params.camera_right
            };
            for (lx, ly, uv) in local_corners {
                let along = ly * 0.5 + 0.5;
                let offset = if incendiary {
                    let taper = lerp(0.25, 1.0, along);
                    across * (lx * p.width * taper) + axis * ((0.8 - along) * p.height)
                } else {
                    let taper = lerp(1.0, 0.25, along);
                    across * (lx * p.width * taper) + axis * (along * p.height)
                };
                verts.push(FireSpriteVertex {
                    pos: (p.pos_world + offset).to_array(),
                    uv,
                    color,
                    params: v_params,
                });
            }
        }
        FireOrientation::WallClimb { normal } => {
            let right = Vec3::Y.cross(normal).normalize_or_zero();
            let right = if right.length_squared() > 0.25 {
                right
            } else {
                params.camera_right
            };
            let half_w = p.width * 0.5;
            let half_h = p.height * 0.5;
            for (lx, ly, uv) in local_corners {
                let offset = right * (lx * half_w) + Vec3::Y * (ly * half_h);
                verts.push(FireSpriteVertex {
                    pos: (p.pos_world + offset).to_array(),
                    uv,
                    color,
                    params: v_params,
                });
            }
        }
    }

    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

// ── Exact CS2 Hermite Curves, Motion Damping & Deterministic RNG (`968dc392`) ──

fn fire_curve(keys: &[(f32, f32, f32)], age: f32) -> f32 {
    let mut left = keys[0];
    if age <= left.0 {
        return left.1;
    }
    for &right in &keys[1..] {
        if age <= right.0 {
            let duration = (right.0 - left.0).max(1e-6);
            let t = (age - left.0) / duration;
            return lerp(left.1, right.1, t * t * (3.0 - 2.0 * t))
                + duration * t * (1.0 - t) * (left.2 * (1.0 - t) - right.2 * t);
        }
        left = right;
    }
    left.1
}

fn fire_step_damping(per_ref_step: f32) -> f32 {
    per_ref_step.powf(DAMPING_REF_HZ * FIRE_MOTION_STEP)
}

fn fire_movement(elapsed: f32, velocity: f32, acceleration: f32, damping: f32) -> f32 {
    if elapsed <= 0.0 {
        return 0.0;
    }
    let steps = (elapsed / FIRE_MOTION_STEP).floor();
    let decay = damping.powf(steps);
    let sum = (1.0 - decay) / (1.0 - damping);
    let terminal_step = acceleration * FIRE_MOTION_STEP * FIRE_MOTION_STEP / (1.0 - damping);
    let initial_step = velocity * FIRE_MOTION_STEP - terminal_step;
    let partial = elapsed / FIRE_MOTION_STEP - steps;
    terminal_step * (steps + partial) + initial_step * damping * (sum + decay * partial)
}

fn emission_count(age: f32, rate: f32, taper: f32) -> f32 {
    let q = (age - taper).clamp(0.0, 1.0);
    rate * (age.min(taper) + q * (1.0 - 0.5 * q))
}

fn emission_time(cycle: f32, phase: f32, rate: f32, taper: f32) -> f32 {
    let count = (cycle - phase) / rate;
    if count < taper {
        count
    } else {
        taper + 1.0 - (1.0 - 2.0 * (count - taper)).max(0.0).sqrt()
    }
}

fn gas_alpha_reference(age: f32) -> f32 {
    if age < 7.0 {
        return 0.001;
    }
    let curve = |sx: f32, sy: f32, ex: f32, ey: f32, s0: f32, s1: f32| {
        let dur = ex - sx;
        let t = ((age - sx) / dur).clamp(0.0, 1.0);
        let h = t * t * (3.0 - 2.0 * t);
        lerp(sy, ey, h) + t * (1.0 - t) * lerp(s0, -s1, t) * dur
    };
    let extra = if age < 7.399_256 {
        curve(7.0, 0.999, 7.399_256, 0.356_872, -1.608_31, -1.009)
    } else {
        curve(7.399_256, 0.356_872, 8.0, -0.01, -1.009, -0.610_697)
    };
    (1.0 - extra).clamp(0.0, 1.0)
}

fn srgb_unit_to_linear(v: f32) -> f32 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_u8_to_linear(v: f32) -> f32 {
    srgb_unit_to_linear(v / 255.0)
}

fn ease_out(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn project_to_ground(pos: Vec3, bvh: Option<&WorldCollisionBvh>) -> Vec3 {
    let Some(bvh) = bvh else {
        return pos;
    };
    bvh.ground_below(pos, 18.0, 96.0)
        .map_or(pos, |hit| hit.point + Vec3::Y * 0.5)
}

fn fire_lifecycle_fade(age_sec: f32, duration_sec: f32) -> f32 {
    if age_sec < 0.0 || duration_sec <= 0.0 || age_sec >= duration_sec {
        return 0.0;
    }
    let ramp = smoothstep(0.0, 0.25, age_sec);
    let fade_start = (duration_sec - 1.1).max(0.4);
    let tail = 1.0 - smoothstep(fade_start, duration_sec, age_sec);
    (ramp * tail).clamp(0.0, 1.0)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix_seed(id: u64, salt: u32) -> u32 {
    (id as u32)
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(salt.wrapping_mul(0x85EB_CA6B))
}

fn flame_seed(pos: Vec3, fire_id: u64, salt: u32) -> f32 {
    let px = (pos.x * 0.5).round() as i32 as u32;
    let py = (pos.y * 0.5).round() as i32 as u32;
    let pz = (pos.z * 0.5).round() as i32 as u32;
    let s = mix_seed(fire_id, salt)
        ^ px.wrapping_mul(0x27D4_EB2D)
        ^ py.wrapping_mul(0x1656_67B1)
        ^ pz.wrapping_mul(0x9E37_79B9);
    hash01(s)
}

fn hash01(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

struct FireRng {
    state: u32,
}

impl FireRng {
    fn new(seed: f32) -> Self {
        let bits = (seed.fract().abs() * 16_777_215.0) as u32;
        Self {
            state: bits.wrapping_add(0x9E37_79B9) | 1,
        }
    }

    fn next(&mut self) -> f32 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut t = self.state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 0x3D));
        ((t ^ (t >> 14)) as f32) / 4_294_967_296.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decals_gpu::{CollisionTriangle, SurfaceMaterialKind},
        pipelines::{DEPTH_FORMAT, HDR_FORMAT},
        smoke_gpu::{SmokeCloudInput, SmokeTeam},
    };

    fn floor_and_wall_bvh() -> WorldCollisionBvh {
        WorldCollisionBvh::from_triangles(vec![
            CollisionTriangle::new(
                Vec3::new(-300.0, 0.0, -300.0),
                Vec3::new(-300.0, 0.0, 300.0),
                Vec3::new(300.0, 0.0, 300.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-300.0, 0.0, -300.0),
                Vec3::new(300.0, 0.0, 300.0),
                Vec3::new(300.0, 0.0, -300.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            // Adjacent wall at z = -22 so fire climbs it!
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -22.0),
                Vec3::new(200.0, 0.0, -22.0),
                Vec3::new(200.0, 120.0, -22.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-200.0, 0.0, -22.0),
                Vec3::new(200.0, 120.0, -22.0),
                Vec3::new(-200.0, 120.0, -22.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
        ])
    }

    #[test]
    fn molotov_vs_incendiary_wall_climbing_smoke_extinguish_and_vulkan_render() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let bvh = floor_and_wall_bvh();
        let mut fire_sys = GroundFireSystem::new_procedural(&gpu, 1);

        // 1) CT Incendiary at t=0.15s produces ignition burst, cyan outline trails, & blue-tinted point light.
        let ct_fire = GroundFireInput::new(1, FireKind::Incendiary, [0.0, 0.0, 4.0], 0.85);
        fire_sys.update(&[ct_fire], Some(&bvh), None, 0.85);

        let ct_burst = fire_sys
            .particles()
            .iter()
            .find(|p| p.sheet == FireSheetId::CtIgnitionBurst)
            .expect("CT incendiary should emit CtIgnitionBurst sheet");
        assert!(
            ct_burst.color[2] > ct_burst.color[0],
            "CT ignition burst should carry blue-white tint: {:?}",
            ct_burst.color
        );
        let has_climb = fire_sys
            .particles()
            .iter()
            .any(|p| matches!(p.orientation, FireOrientation::WallClimb { .. }));
        assert!(
            has_climb,
            "fire near wall at z=-22 should emit climbing wall flames"
        );
        let has_outline_trail = fire_sys
            .particles()
            .iter()
            .any(|p| matches!(p.orientation, FireOrientation::Trail { .. }));
        assert!(
            has_outline_trail,
            "fire should emit outward-tilted rising perimeter outline trails"
        );

        let ct_fresh = GroundFireInput::new(1, FireKind::Incendiary, [0.0, 0.0, 4.0], 0.15);
        fire_sys.update(&[ct_fresh], Some(&bvh), None, 0.15);
        let ct_light = fire_sys.dynamic_point_lights()[0];
        assert!(
            ct_light.color[2] > 0.5,
            "fresh CT fire light should carry blue-white component"
        );

        // 2) T Molotov at t=2.0s produces warm core + blue-purple outline trails + projected inferno field.
        let t_fire = GroundFireInput::new(2, FireKind::Molotov, [0.0, 0.0, 4.0], 2.0);
        fire_sys.update(std::slice::from_ref(&t_fire), Some(&bvh), None, 2.0);
        assert!(
            !fire_sys
                .particles()
                .iter()
                .any(|p| p.sheet == FireSheetId::CtIgnitionBurst)
        );
        assert!(
            fire_sys
                .particles()
                .iter()
                .any(|p| p.shader_kind == FireShaderKind::MolotovOutline),
            "T molotov should emit MolotovOutline trails for CS2 blue-purple perimeter"
        );
        assert_eq!(
            fire_sys.active_fields.len(),
            1,
            "T molotov should populate projected GroundFireField"
        );
        let t_light = fire_sys.dynamic_point_lights()[0];
        assert!(
            t_light.color[0] > t_light.color[2] * 3.0,
            "T molotov light should be warm orange: {:?}",
            t_light.color
        );
        let unsmoked_count = fire_sys.particles().len();

        // 3) Smoke cloud directly over the fire attenuates/extinguishes flames!
        let mut smoke_sys = VolumetricSmokeSystem::new_procedural(&gpu);
        smoke_sys.update_clouds(
            &gpu.queue,
            &[SmokeCloudInput::procedural(
                10,
                [0.0, 0.0, 0.0],
                3.0,
                SmokeTeam::Ct,
            )],
        );
        fire_sys.update(&[t_fire], Some(&bvh), Some(&smoke_sys), 2.0);
        assert!(
            fire_sys.particles().len() < unsmoked_count / 2,
            "active smoke should extinguish/attenuate ground fire: before={unsmoked_count} after={}",
            fire_sys.particles().len()
        );

        // 4) Render ground fire (field + additive core + alpha outline) onto headless Vulkan HDR target.
        let ct_render = GroundFireInput::new(3, FireKind::Molotov, [0.0, 0.0, 4.0], 2.0);
        fire_sys.update(&[ct_render], Some(&bvh), None, 2.0);
        let (w, h) = (128u32, 128u32);
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fire-hdr"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fire-depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let eye = Vec3::new(0.0, 75.0, 180.0);
        let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 15.0, 0.0), Vec3::Y);
        let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 2.0, 2000.0);
        let vp = proj * view;
        fire_sys.prepare(
            &gpu.device,
            &gpu.queue,
            &FxRenderParams {
                view_proj: vp,
                eye_pos: eye,
                camera_right: Vec3::X,
                camera_up: Vec3::Y,
                sun_dir: Vec3::new(0.3, 0.8, 0.4).normalize(),
                sun_color: Vec3::splat(1.8),
                sky_color: Vec3::new(0.4, 0.55, 0.8),
                ground_color: Vec3::new(0.2, 0.18, 0.16),
                clip_plane: [0.0, -1.0, 0.0, 1e9],
                z_near: 2.0,
                z_far: 2000.0,
                viewport_width: w,
                viewport_height: h,
                time_sec: 2.0,
                soft_depth_enabled: false,
            },
            vp.inverse(),
            [0.0, 0.0, w as f32, h as f32],
            None,
            Some(smoke_sys.noise_3d_view()),
        );

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("test-fire-enc"),
            });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-fire-pass"),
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
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            fire_sys.render(&mut pass);
            fire_sys.render_bloom(&mut pass);
        }
        // Also execute the isolated single-sample bloom pass with smoke occlusion bound.
        let bloom_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fire-bloom-isolated"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let bloom_view = bloom_tex.create_view(&wgpu::TextureViewDescriptor::default());
        fire_sys.set_bloom_smoke_slots(&smoke_sys.smoke_slots_for_fire_bloom());
        fire_sys.prepare_with_smoke(
            &gpu.device,
            &gpu.queue,
            &FxRenderParams {
                view_proj: vp,
                eye_pos: eye,
                camera_right: Vec3::X,
                camera_up: Vec3::Y,
                sun_dir: Vec3::new(0.3, 0.8, 0.4).normalize(),
                sun_color: Vec3::splat(1.8),
                sky_color: Vec3::new(0.4, 0.55, 0.8),
                ground_color: Vec3::new(0.2, 0.18, 0.16),
                clip_plane: [0.0, -1.0, 0.0, 1e9],
                z_near: 2.0,
                z_far: 2000.0,
                viewport_width: w,
                viewport_height: h,
                time_sec: 2.0,
                soft_depth_enabled: false,
            },
            vp.inverse(),
            [0.0, 0.0, w as f32, h as f32],
            None,
            Some(smoke_sys.noise_3d_view()),
            Some(smoke_sys.atlas_view()),
        );
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-fire-bloom-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &bloom_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            fire_sys.render_bloom_isolated(&mut pass);
        }
        gpu.queue.submit(Some(enc.finish()));
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    }
}
