//! Complete CS2 Combat FX, Particle Engine, Ribbon Trails, and 3D Projectile/Debris Engine
//! (`CombatFxSystem`) + shared `FxParticlePipelines` (also used by `GroundFireSystem`).
//!
//! Features:
//! - Consumes `NativeUtilitySprites` animated sprite sheets & 22 `.vpcf_c` particle profiles.
//! - Weapon-specific muzzle flash, smoke, sparks & dynamic point-light bursts anchored to
//!   world-space MDAT muzzle transforms.
//! - 6-material bullet impacts (concrete, metal, wood, glass, dirt, water).
//! - Blood spray, headshot mist, and metallic helmet dink sparks.
//! - 60Hz rigid-body physics for spinning brass shell casings and dropped magazines (`WPN_DROP_MAG`)
//!   bouncing on `WorldCollisionBvh`.
//! - HE fireball, shockwave debris, bright core flare & anamorphic lens glow; Flashbang burst
//!   & expanding ring; Decoy muzzle pops.
//! - 3D spinning flying grenades with team-tinted ribbon trails.
//! - Planted C4 blinking red LED with exact CS2 accelerating beep tempo, ground cookie, dynamic
//!   red point light, and detonation flash/shockwave.
//! - 90Hz breakable prop debris physics (glass shards, wood planks, metal plates + dust puffs).
//! - Deterministic reset/re-simulation guard on backward tick seek or round change.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{
    NativeSpriteFrame, NativeSpriteSequence, NativeSpriteSheet, NativeTexture,
    NativeUtilitySprites, ParticleProfiles,
};

use crate::{
    decals_gpu::{SurfaceMaterialKind, WorldCollisionBvh, upload_native_texture_2d},
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

const MAX_SPRITE_QUADS: usize = 4096;
const MAX_MESH_INSTANCES: usize = 512;
const CASING_SIM_HZ: f32 = 60.0;
const DEBRIS_SIM_HZ: f32 = 90.0;
const MAX_RIBBON_POINTS: usize = 20;

/// Dynamic point light emitted by muzzle flashes, HE/C4 blasts, C4 LED, or ground fires
/// for Wave 3 integration into `shadows_gpu`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicPointLight {
    pub center_world: Vec3,
    pub color: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
}

/// Grenade / utility projectile type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrenadeKind {
    Smoke,
    HeGrenade,
    Flashbang,
    Molotov,
    Incendiary,
    Decoy,
}

impl GrenadeKind {
    /// Parses a CS2 utility name string (`"smoke"`, `"hegrenade"`, `"molotov"`, etc.).
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if lower.contains("smoke") {
            Self::Smoke
        } else if lower.contains("he") || lower.contains("frag") {
            Self::HeGrenade
        } else if lower.contains("flash") {
            Self::Flashbang
        } else if lower.contains("molo") {
            Self::Molotov
        } else if lower.contains("inc") {
            Self::Incendiary
        } else {
            Self::Decoy
        }
    }

    const fn mesh_color(self) -> [f32; 4] {
        match self {
            Self::Smoke => [0.55, 0.58, 0.56, 1.0],
            Self::HeGrenade => [0.34, 0.42, 0.28, 1.0],
            Self::Flashbang => [0.68, 0.72, 0.76, 1.0],
            Self::Molotov => [0.62, 0.34, 0.14, 1.0],
            Self::Incendiary => [0.35, 0.45, 0.58, 1.0],
            Self::Decoy => [0.46, 0.46, 0.52, 1.0],
        }
    }
}

/// Weapon firing event anchored to world-space MDAT muzzle transform.
#[derive(Debug, Clone)]
pub struct FireEvent {
    pub weapon: String,
    pub muzzle_pos_world: Vec3,
    pub muzzle_forward: Vec3,
    pub muzzle_right: Vec3,
    pub muzzle_up: Vec3,
    pub suppressed: bool,
    pub is_sniper: bool,
    pub is_pistol: bool,
    pub is_bolt_action: bool,
    pub seed: u32,
}

/// Bullet surface impact event.
#[derive(Debug, Clone, Copy)]
pub struct ImpactEvent {
    pub start_world: Vec3,
    pub end_world: Vec3,
    pub normal_world: Vec3,
    pub material: SurfaceMaterialKind,
    pub seed: u32,
}

/// Player hurt event (blood spray, headshot mist, metallic helmet dink).
#[derive(Debug, Clone, Copy)]
pub struct HurtEvent {
    pub victim_pos_world: Vec3,
    pub shot_dir_world: Vec3,
    pub damage: f32,
    pub headshot: bool,
    pub helmet_dink: bool,
    pub seed: u32,
}

/// Player kill event (heavier arterial burst / headshot mist).
#[derive(Debug, Clone, Copy)]
pub struct KillEvent {
    pub victim_pos_world: Vec3,
    pub shot_dir_world: Vec3,
    pub headshot: bool,
    pub seed: u32,
}

/// Grenade detonation event (HE, flashbang, decoy pop, etc.).
#[derive(Debug, Clone, Copy)]
pub struct GrenadeDetonateEvent {
    pub kind: GrenadeKind,
    pub position_world: Vec3,
    pub team_ct: bool,
    pub seed: u32,
}

/// Magazine drop event (`WPN_DROP_MAG`) spawning a 60Hz bouncing 3D magazine.
#[derive(Debug, Clone)]
pub struct MagDropEvent {
    pub position_world: Vec3,
    pub velocity_world: Vec3,
    pub weapon: String,
    pub seed: u32,
}

/// Breakable dynamic prop shatter event spawning 90Hz debris physics.
#[derive(Debug, Clone, Copy)]
pub struct BreakableEvent {
    pub prop_id: usize,
    pub position_world: Vec3,
    pub half_extents: Vec3,
    pub material: SurfaceMaterialKind,
    pub seed: u32,
}

/// Bomb event type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BombEventKind {
    Planted,
    Exploded,
    Defused,
}

/// C4 bomb event.
#[derive(Debug, Clone, Copy)]
pub struct BombEvent {
    pub kind: BombEventKind,
    pub position_world: Vec3,
    pub seed: u32,
}

/// Active flying grenade tracked across frames for spinning 3D mesh & ribbon trail.
#[derive(Debug, Clone, Copy)]
pub struct FlyingGrenadeState {
    pub id: u64,
    pub kind: GrenadeKind,
    pub position_world: Vec3,
    pub velocity_world: Vec3,
    pub team_ct: bool,
    pub age_sec: f32,
}

/// Planted C4 state driving CS2 accelerating red LED blinks, ground cookie, and detonation.
#[derive(Debug, Clone, Copy)]
pub struct PlantedC4State {
    pub position_world: Vec3,
    pub planted_age_sec: f32,
    pub timer_sec: f32,
    pub detonated_age_sec: Option<f32>,
    pub defused: bool,
}

/// Complete per-frame combat FX input batch.
#[derive(Debug, Clone, Default)]
pub struct CombatFrameInput {
    pub round_index: u32,
    pub tick: f64,
    pub tick_rate: f64,
    pub fire_events: Vec<FireEvent>,
    pub impact_events: Vec<ImpactEvent>,
    pub hurt_events: Vec<HurtEvent>,
    pub kill_events: Vec<KillEvent>,
    pub grenade_detonates: Vec<GrenadeDetonateEvent>,
    pub mag_drops: Vec<MagDropEvent>,
    pub breakables: Vec<BreakableEvent>,
    pub bomb_events: Vec<BombEvent>,
    pub flying_grenades: Vec<FlyingGrenadeState>,
    pub planted_c4: Option<PlantedC4State>,
}

/// Camera & lighting parameters for rendering FX particles and 3D projectiles/debris.
#[derive(Debug, Clone, Copy)]
pub struct FxRenderParams {
    pub view_proj: Mat4,
    pub eye_pos: Vec3,
    pub camera_right: Vec3,
    pub camera_up: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    pub clip_plane: [f32; 4],
    pub z_near: f32,
    pub z_far: f32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub time_sec: f32,
    pub soft_depth_enabled: bool,
}

// ── Shared `fx_particles.wgsl` Pipeline Infrastructure (shared by CombatFxSystem & GroundFireSystem) ──

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct FxFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub eye_pos: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub sky_color: [f32; 4],
    pub ground_color: [f32; 4],
    pub clip_plane: [f32; 4],
    pub flags: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct FxSpriteVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub params: [f32; 4],
}

impl FxSpriteVertex {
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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FxMeshVertex {
    pos: [f32; 3],
    normal: [f32; 3],
}

impl FxMeshVertex {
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
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FxMeshInstance {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    material: [f32; 4],
}

impl FxMeshInstance {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 7,
            },
        ],
    };
}

/// Reusable GPU pipelines for `fx_particles.wgsl` (alpha sprites, additive sprites, and 3D instanced meshes).
pub struct FxParticlePipelines {
    pub sprite_alpha: wgpu::RenderPipeline,
    pub sprite_additive: wgpu::RenderPipeline,
    pub mesh_opaque: wgpu::RenderPipeline,
    pub frame_bgl: wgpu::BindGroupLayout,
    pub sheet_bgl: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
    pub fallback_depth_view: wgpu::TextureView,
    pub fallback_white_bg: wgpu::BindGroup,
}

impl std::fmt::Debug for FxParticlePipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FxParticlePipelines").finish_non_exhaustive()
    }
}

impl FxParticlePipelines {
    /// Compiles the `fx_particles.wgsl` pipelines for the requested MSAA sample count.
    pub fn new(gpu: &GpuContext, sample_count: u32) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();
        let resolved_samples = gpu.resolve_sample_count(sample_count);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fx-particles-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/fx_particles.wgsl").into()),
        });

        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx-frame-bgl"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sheet_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx-sheet-bgl"),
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

        let sprite_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-sprite-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sheet_bgl)],
            immediate_size: 0,
        });
        let mesh_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-mesh-pl"),
            bind_group_layouts: &[Some(&frame_bgl)],
            immediate_size: 0,
        });

        let make_sprite = |label: &str, blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&sprite_pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_sprite"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(FxSpriteVertex::LAYOUT)],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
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
                    count: resolved_samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_sprite"),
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

        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let sprite_alpha = make_sprite("fx-sprite-alpha", wgpu::BlendState::ALPHA_BLENDING);
        let sprite_additive = make_sprite("fx-sprite-additive", additive_blend);

        let mesh_opaque = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fx-mesh-opaque"),
            layout: Some(&mesh_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_mesh"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(FxMeshVertex::LAYOUT), Some(FxMeshInstance::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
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
                count: resolved_samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_mesh"),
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

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fx-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fx-fallback-depth"),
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

        let white_view = make_soft_radial_texture(device, queue, 32);
        let fallback_white_bg = create_sheet_bind_group(device, &sheet_bgl, &white_view, "fx-fallback-sheet");

        Self {
            sprite_alpha,
            sprite_additive,
            mesh_opaque,
            frame_bgl,
            sheet_bgl,
            sampler,
            fallback_depth_view,
            fallback_white_bg,
        }
    }

    pub(crate) fn create_frame_bind_group(
        &self,
        device: &wgpu::Device,
        frame_buf: &wgpu::Buffer,
        scene_depth_view: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fx-frame-bg"),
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
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

/// GPU handle for one uploaded CS2 sprite sheet + its compiled animation sequences & frame UV rects.
pub struct GpuSpriteSheet {
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
    pub frames: Vec<[f32; 4]>,
    pub sequences: Vec<NativeSpriteSequence>,
    pub has_native_texture: bool,
}

impl std::fmt::Debug for GpuSpriteSheet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuSpriteSheet")
            .field("frames", &self.frames.len())
            .field("sequences", &self.sequences.len())
            .field("has_native_texture", &self.has_native_texture)
            .finish_non_exhaustive()
    }
}

impl GpuSpriteSheet {
    /// Uploads a [`NativeSpriteSheet`] as sRGB (preserving full per-sequence metadata and cropped/uncropped rects).
    pub fn from_native(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        sheet: &NativeSpriteSheet,
        label: &str,
    ) -> Self {
        Self::from_native_with_srgb(gpu, sheet_bgl, sheet, true, label)
    }

    /// Uploads a [`NativeSpriteSheet`] with explicit sRGB/linear sampling (e.g. `srgb = false` for HDR BC6H sheets).
    pub fn from_native_with_srgb(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        sheet: &NativeSpriteSheet,
        srgb: bool,
        label: &str,
    ) -> Self {
        let uploaded = upload_native_texture_2d(
            &gpu.device,
            &gpu.queue,
            &sheet.texture,
            srgb,
            gpu.has_bc_compression,
        );
        let has_native_texture = uploaded.is_some();
        if !has_native_texture {
            tracing::warn!(
                label,
                encoding = ?sheet.texture.encoding,
                mips = sheet.texture.mips.len(),
                "failed to upload CS2 sprite sheet texture; falling back to procedural radial dot"
            );
        }
        let view = uploaded.unwrap_or_else(|| make_soft_radial_texture(&gpu.device, &gpu.queue, 32));
        let frames: Vec<[f32; 4]> = sheet
            .sequences
            .iter()
            .flat_map(|seq| seq.frames.iter().map(|f: &NativeSpriteFrame| f.cropped))
            .collect();
        let frames = if frames.is_empty() {
            vec![[0.0, 0.0, 1.0, 1.0]]
        } else {
            frames
        };
        let sequences = if sheet.sequences.is_empty() {
            vec![default_sprite_sequence()]
        } else {
            sheet.sequences.clone()
        };
        let bind_group = create_sheet_bind_group(&gpu.device, sheet_bgl, &view, label);
        Self {
            view,
            bind_group,
            frames,
            sequences,
            has_native_texture,
        }
    }

    /// Uploads a single-frame [`NativeTexture`] (e.g. `he_flare`, `he_lens`, `c4_led`, `c4_cookie`).
    pub fn from_texture(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        tex: &NativeTexture,
        label: &str,
    ) -> Self {
        let uploaded =
            upload_native_texture_2d(&gpu.device, &gpu.queue, tex, true, gpu.has_bc_compression);
        let has_native_texture = uploaded.is_some();
        let view = uploaded.unwrap_or_else(|| make_soft_radial_texture(&gpu.device, &gpu.queue, 32));
        let bind_group = create_sheet_bind_group(&gpu.device, sheet_bgl, &view, label);
        Self {
            view,
            bind_group,
            frames: vec![[0.0, 0.0, 1.0, 1.0]],
            sequences: vec![default_sprite_sequence()],
            has_native_texture,
        }
    }

    /// Creates a procedural radial fallback sprite sheet (used in headless tests).
    pub fn procedural(gpu: &GpuContext, sheet_bgl: &wgpu::BindGroupLayout, label: &str) -> Self {
        let view = make_soft_radial_texture(&gpu.device, &gpu.queue, 32);
        let bind_group = create_sheet_bind_group(&gpu.device, sheet_bgl, &view, label);
        Self {
            view,
            bind_group,
            frames: vec![[0.0, 0.0, 1.0, 1.0]],
            sequences: vec![default_sprite_sequence()],
            has_native_texture: false,
        }
    }

    /// Samples the normalized UV rect `[u0, v0, u1, v1]` at normalized playback progress `t in [0, 1]`.
    #[must_use]
    pub fn uv_at(&self, t: f32) -> [f32; 4] {
        let len = self.frames.len();
        if len <= 1 {
            return self.frames.first().copied().unwrap_or([0.0, 0.0, 1.0, 1.0]);
        }
        let idx = ((t.clamp(0.0, 0.9999) * len as f32) as usize).min(len - 1);
        self.frames[idx]
    }

    /// Returns sequences matching `id <= max_id` (or all sequences if `max_id` is `None`).
    #[must_use]
    pub fn filtered_sequences(&self, max_id: Option<u32>) -> Vec<NativeSpriteSequence> {
        let mut out: Vec<NativeSpriteSequence> = self
            .sequences
            .iter()
            .filter(|seq| !seq.frames.is_empty() && max_id.is_none_or(|m| seq.id <= m))
            .cloned()
            .collect();
        if out.is_empty() && !self.sequences.is_empty() {
            out.push(self.sequences[0].clone());
        }
        if out.is_empty() {
            out.push(default_sprite_sequence());
        }
        out
    }
}

/// Samples a timed frame inside a [`NativeSpriteSequence`] using weighted frame durations
/// (matching `968dc392:fireSheetAnimation.ts:fireFrameAt`).
#[must_use]
pub fn sample_sequence_frame(seq: &NativeSpriteSequence, progress: f32) -> NativeSpriteFrame {
    let total = if seq.total_time > 0.0 {
        seq.total_time
    } else {
        seq.frames.iter().map(|f| f.duration.max(0.0)).sum::<f32>()
    };
    let mut time = progress.clamp(0.0, 1.0) * total;
    for frame in &seq.frames {
        if time < frame.duration {
            return frame.clone();
        }
        time -= frame.duration;
    }
    seq.frames.last().cloned().unwrap_or(NativeSpriteFrame {
        duration: 1.0,
        cropped: [0.0, 0.0, 1.0, 1.0],
        uncropped: [0.0, 0.0, 1.0, 1.0],
    })
}

fn default_sprite_sequence() -> NativeSpriteSequence {
    NativeSpriteSequence {
        id: 0,
        clamp: false,
        total_time: 1.0,
        frames: vec![NativeSpriteFrame {
            duration: 1.0,
            cropped: [0.0, 0.0, 1.0, 1.0],
            uncropped: [0.0, 0.0, 1.0, 1.0],
        }],
    }
}

pub(crate) fn create_sheet_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

pub(crate) fn make_soft_radial_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    edge: u32,
) -> wgpu::TextureView {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r2 = dx * dx + dy * dy;
            let a = ((-r2 * 3.0).exp() * (1.0 - r2.sqrt()).clamp(0.0, 1.0) * 255.0).round() as u8;
            data.extend_from_slice(&[255, 255, 255, a]);
        }
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fx-soft-radial"),
        size: wgpu::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(edge * 4),
            rows_per_image: Some(edge),
        },
        wgpu::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Appends one camera-facing rotated billboard quad to a vertex/index buffer pair.
#[allow(clippy::too_many_arguments)]
pub fn append_billboard_quad(
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    cam_right: Vec3,
    cam_up: Vec3,
    half_w: f32,
    half_h: f32,
    roll_rad: f32,
    uv_rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
) {
    let (s, c) = roll_rad.sin_cos();
    let r = (cam_right * c + cam_up * s) * half_w;
    let u = (-cam_right * s + cam_up * c) * half_h;

    let base = verts.len() as u32;
    let [u0, v0, u1, v1] = uv_rect;
    let corners = [
        (center - r - u, [u0, v1]),
        (center + r - u, [u1, v1]),
        (center + r + u, [u1, v0]),
        (center - r + u, [u0, v0]),
    ];
    for (p, uv) in corners {
        verts.push(FxSpriteVertex {
            pos: p.to_array(),
            uv,
            color,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Appends a world-oriented quad (used for ground cookies, water ripple rings, ground embers).
#[allow(clippy::too_many_arguments)]
pub fn append_oriented_quad(
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    axis_right: Vec3,
    axis_up: Vec3,
    uv_rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
) {
    let base = verts.len() as u32;
    let [u0, v0, u1, v1] = uv_rect;
    let corners = [
        (center - axis_right - axis_up, [u0, v1]),
        (center + axis_right - axis_up, [u1, v1]),
        (center + axis_right + axis_up, [u1, v0]),
        (center - axis_right + axis_up, [u0, v0]),
    ];
    for (p, uv) in corners {
        verts.push(FxSpriteVertex {
            pos: p.to_array(),
            uv,
            color,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

// ── Combat FX Simulation Entities ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SheetId {
    MuzzleFire = 0,
    MuzzleFlame = 1,
    MuzzleSmoke = 2,
    ImpactSpark = 3,
    ImpactDust = 4,
    BloodSpray = 5,
    Headshot = 6,
    HeFlare = 7,
    HeLens = 8,
    HeSmoke = 9,
    HeFlame = 10,
    C4Led = 11,
    C4Cookie = 12,
    Procedural = 13,
}

const SHEET_COUNT: usize = 14;

#[derive(Debug, Clone)]
struct ActiveParticle {
    pos: Vec3,
    vel: Vec3,
    gravity: f32,
    drag: f32,
    age: f32,
    life: f32,
    size_start: f32,
    size_end: f32,
    roll: f32,
    spin: f32,
    color: [f32; 4],
    sheet: SheetId,
    additive: bool,
    mode: f32,
    lit_factor: f32,
    soft_depth: f32,
    ground_aligned: bool,
}

/// 60Hz rigid-body shell casing or dropped magazine.
#[derive(Debug, Clone)]
pub struct RigidBodyProp {
    pub pos: Vec3,
    pub vel: Vec3,
    pub rot: Quat,
    pub ang_vel: Vec3,
    pub radius: f32,
    pub scale: Vec3,
    pub age: f32,
    pub life: f32,
    pub bounces: u32,
    pub settled: bool,
    pub color: [f32; 4],
    pub metalness: f32,
    pub roughness: f32,
    pub is_mag: bool,
}

/// 90Hz breakable prop debris shard.
#[derive(Debug, Clone)]
pub struct DebrisShard {
    pub pos: Vec3,
    pub vel: Vec3,
    pub rot: Quat,
    pub ang_vel: Vec3,
    pub scale: Vec3,
    pub age: f32,
    pub life: f32,
    pub bounces: u32,
    pub color: [f32; 4],
    pub metalness: f32,
    pub roughness: f32,
}

#[derive(Debug, Clone)]
struct GrenadeRibbon {
    kind: GrenadeKind,
    team_ct: bool,
    points: Vec<(Vec3, f32)>,
    last_seen_age: f32,
}

struct StaticMeshGpu {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    index_count: u32,
}

struct DrawBatch {
    sheet_idx: usize,
    additive: bool,
    index_start: u32,
    index_count: u32,
}

/// Complete CS2 Combat FX, Particle, Ribbon, and 3D Projectile/Casing/Debris GPU System.
pub struct CombatFxSystem {
    pipelines: FxParticlePipelines,
    sheets: Vec<GpuSpriteSheet>,
    profiles: ParticleProfiles,

    frame_buf: wgpu::Buffer,
    sprite_vb: wgpu::Buffer,
    sprite_ib: wgpu::Buffer,
    instance_buf: wgpu::Buffer,

    casing_mesh: StaticMeshGpu,
    mag_mesh: StaticMeshGpu,
    grenade_mesh: StaticMeshGpu,
    debris_mesh: StaticMeshGpu,

    // Simulation state
    last_round: u32,
    last_tick: f64,
    sim_time_sec: f32,
    casing_accum: f32,
    debris_accum: f32,
    particles: Vec<ActiveParticle>,
    casings_and_mags: Vec<RigidBodyProp>,
    debris_shards: Vec<DebrisShard>,
    ribbons: HashMap<u64, GrenadeRibbon>,
    flying_grenades: Vec<FlyingGrenadeState>,
    planted_c4: Option<PlantedC4State>,
    point_lights: Vec<DynamicPointLight>,

    // Prepared draw data
    cpu_sprite_verts: Vec<FxSpriteVertex>,
    cpu_sprite_indices: Vec<u32>,
    draw_batches: Vec<DrawBatch>,
    casing_instances: Vec<FxMeshInstance>,
    mag_instances: Vec<FxMeshInstance>,
    grenade_instances: Vec<FxMeshInstance>,
    debris_instances: Vec<FxMeshInstance>,
    prepared_frame_bg: Option<wgpu::BindGroup>,
}

impl std::fmt::Debug for CombatFxSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CombatFxSystem")
            .field("particles", &self.particles.len())
            .field("casings_and_mags", &self.casings_and_mags.len())
            .field("debris_shards", &self.debris_shards.len())
            .field("flying_grenades", &self.flying_grenades.len())
            .field("point_lights", &self.point_lights.len())
            .finish_non_exhaustive()
    }
}

impl CombatFxSystem {
    /// Creates a `CombatFxSystem` populated with all CS2 sprite sheets & 22 `.vpcf_c` profiles.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count);
        let bgl = &pipelines.sheet_bgl;
        let sheets = vec![
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_fire, "fx-muzzle-fire"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_flame, "fx-muzzle-flame"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.muzzle_smoke, "fx-muzzle-smoke"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.impact_spark, "fx-impact-spark"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.impact_dust, "fx-impact-dust"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.blood_spray, "fx-blood-spray"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.headshot, "fx-headshot"),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.he_flare, "fx-he-flare"),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.he_lens, "fx-he-lens"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.he_fireball_smoke, "fx-he-smoke"),
            GpuSpriteSheet::from_native(gpu, bgl, &sprites.he_fireball_flame, "fx-he-flame"),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.c4_led, "fx-c4-led"),
            GpuSpriteSheet::from_texture(gpu, bgl, &sprites.c4_cookie, "fx-c4-cookie"),
            GpuSpriteSheet::procedural(gpu, bgl, "fx-procedural"),
        ];
        Self::from_parts(gpu, pipelines, sheets, sprites.particles.clone())
    }

    /// Creates a `CombatFxSystem` backed by procedural textures (for headless tests or no-VPK mode).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let pipelines = FxParticlePipelines::new(gpu, sample_count);
        let sheets = (0..SHEET_COUNT)
            .map(|i| GpuSpriteSheet::procedural(gpu, &pipelines.sheet_bgl, &format!("fx-proc-{i}")))
            .collect();
        Self::from_parts(gpu, pipelines, sheets, ParticleProfiles::default())
    }

    fn from_parts(
        gpu: &GpuContext,
        pipelines: FxParticlePipelines,
        sheets: Vec<GpuSpriteSheet>,
        profiles: ParticleProfiles,
    ) -> Self {
        let device = &gpu.device;

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-frame-uniforms"),
            size: std::mem::size_of::<FxFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-sprite-vb"),
            size: (MAX_SPRITE_QUADS * 4 * std::mem::size_of::<FxSpriteVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-sprite-ib"),
            size: (MAX_SPRITE_QUADS * 6 * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-mesh-instances"),
            size: (MAX_MESH_INSTANCES * std::mem::size_of::<FxMeshInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let casing_mesh = build_cylinder_mesh(device, 7, 0.25, 0.21, 1.16);
        let mag_mesh = build_box_mesh(device, Vec3::new(0.95, 3.1, 0.48));
        let grenade_mesh = build_cylinder_mesh(device, 10, 1.85, 1.65, 4.6);
        let debris_mesh = build_box_mesh(device, Vec3::new(1.0, 0.35, 0.85));

        Self {
            pipelines,
            sheets,
            profiles,
            frame_buf,
            sprite_vb,
            sprite_ib,
            instance_buf,
            casing_mesh,
            mag_mesh,
            grenade_mesh,
            debris_mesh,
            last_round: u32::MAX,
            last_tick: f64::NEG_INFINITY,
            sim_time_sec: 0.0,
            casing_accum: 0.0,
            debris_accum: 0.0,
            particles: Vec::with_capacity(512),
            casings_and_mags: Vec::with_capacity(128),
            debris_shards: Vec::with_capacity(192),
            ribbons: HashMap::new(),
            flying_grenades: Vec::new(),
            planted_c4: None,
            point_lights: Vec::with_capacity(16),
            cpu_sprite_verts: Vec::with_capacity(2048),
            cpu_sprite_indices: Vec::with_capacity(3072),
            draw_batches: Vec::with_capacity(32),
            casing_instances: Vec::with_capacity(96),
            mag_instances: Vec::with_capacity(32),
            grenade_instances: Vec::with_capacity(32),
            debris_instances: Vec::with_capacity(192),
            prepared_frame_bg: None,
        }
    }

    /// Clears all transient particles, 60Hz casings/mags, 90Hz debris, ribbons, and point lights.
    pub fn reset(&mut self) {
        self.particles.clear();
        self.casings_and_mags.clear();
        self.debris_shards.clear();
        self.ribbons.clear();
        self.flying_grenades.clear();
        self.planted_c4 = None;
        self.point_lights.clear();
        self.casing_accum = 0.0;
        self.debris_accum = 0.0;
        self.sim_time_sec = 0.0;
    }

    /// Active dynamic point lights (muzzle flash bursts, HE/flashbang bursts, C4 blinking LED &
    /// explosion) ready for `shadows_gpu`.
    #[must_use]
    pub fn dynamic_point_lights(&self) -> &[DynamicPointLight] {
        &self.point_lights
    }

    /// Active 60Hz rigid-body shell casings and dropped magazines.
    #[must_use]
    pub fn casings_and_mags(&self) -> &[RigidBodyProp] {
        &self.casings_and_mags
    }

    /// Active 90Hz breakable prop debris shards.
    #[must_use]
    pub fn debris_shards(&self) -> &[DebrisShard] {
        &self.debris_shards
    }

    /// Active combat billboard particles.
    #[must_use]
    pub fn particle_count(&self) -> usize {
        self.particles.len()
    }

    /// Advances all combat FX simulations for a replay frame with deterministic seek/round reset.
    pub fn step(&mut self, input: &CombatFrameInput, bvh: Option<&WorldCollisionBvh>) {
        let tick_rate = if input.tick_rate > 1.0 {
            input.tick_rate
        } else {
            64.0
        };

        // Deterministic reset / re-simulation guard on round change, backward seek, or large jump.
        let mut dt = 0.0_f32;
        if self.last_round != input.round_index
            || !self.last_tick.is_finite()
            || input.tick < self.last_tick - 1e-3
        {
            self.reset();
            self.last_round = input.round_index;
            self.last_tick = input.tick;
        } else {
            let delta_sec = ((input.tick - self.last_tick) / tick_rate) as f32;
            if delta_sec > 2.5 {
                self.reset();
            } else {
                dt = delta_sec.clamp(0.0, 0.25);
            }
            self.last_tick = input.tick;
        }
        self.sim_time_sec += dt;
        self.point_lights.clear();

        // 1) Process structured combat events.
        for ev in &input.fire_events {
            self.spawn_muzzle_fx(ev);
        }
        for ev in &input.impact_events {
            self.spawn_impact_fx(ev);
        }
        for ev in &input.hurt_events {
            self.spawn_hurt_fx(ev);
        }
        for ev in &input.kill_events {
            self.spawn_kill_fx(ev);
        }
        for ev in &input.grenade_detonates {
            self.spawn_grenade_detonate_fx(ev);
        }
        for ev in &input.mag_drops {
            self.spawn_dropped_mag(ev);
        }
        for ev in &input.breakables {
            self.spawn_breakable_debris(ev);
        }
        for ev in &input.bomb_events {
            if ev.kind == BombEventKind::Exploded {
                self.spawn_c4_explosion_fx(ev.position_world, ev.seed);
            }
        }

        // 2) Update flying grenades & ribbon trails.
        self.flying_grenades.clone_from(&input.flying_grenades);
        self.update_grenade_ribbons(&input.flying_grenades);

        // 3) Update planted C4 state & accelerating CS2 LED blink light.
        self.planted_c4 = input.planted_c4;
        if let Some(c4) = self.planted_c4 {
            self.emit_c4_lights(&c4);
        }

        // 4) Step particles.
        if dt > 0.0 {
            for p in &mut self.particles {
                p.age += dt;
                p.vel.y -= p.gravity * dt;
                let damp = (1.0 - p.drag * dt).clamp(0.0, 1.0);
                p.vel *= damp;
                p.pos += p.vel * dt;
                p.roll += p.spin * dt;
            }
            self.particles.retain(|p| p.age < p.life);

            // 5) Fixed 60Hz rigid-body physics for brass shell casings and dropped magazines.
            self.step_casings_60hz(dt, bvh);

            // 6) Fixed 90Hz rigid-body physics for shattered breakable debris shards.
            self.step_debris_90hz(dt, bvh);
        }
    }

    fn spawn_muzzle_fx(&mut self, ev: &FireEvent) {
        let profile_id = if ev.is_sniper {
            "muzzleSniper"
        } else if ev.is_pistol {
            "muzzlePistol"
        } else {
            "muzzleRifle"
        };
        let profile = self.profiles.get(profile_id);
        let life = range_sample(profile.and_then(|p| p.life), [0.045, 0.065], ev.seed);
        let base_r = range_sample(profile.and_then(|p| p.radius), [8.0, 14.0], ev.seed ^ 0x11)
            * if ev.suppressed {
                0.42
            } else if ev.is_sniper {
                1.45
            } else {
                1.0
            };

        let fwd = ev.muzzle_forward.normalize_or_zero();
        let right = ev.muzzle_right.normalize_or_zero();
        let up = ev.muzzle_up.normalize_or_zero();

        // Muzzle flash core + gas burst (dimmed for suppressed M4A1-S / USP-S).
        if !ev.suppressed {
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (base_r * 0.35),
                vel: fwd * 25.0,
                gravity: 0.0,
                drag: 2.0,
                age: 0.0,
                life,
                size_start: base_r * 0.9,
                size_end: base_r * 1.45,
                roll: hash01(ev.seed) * std::f32::consts::TAU,
                spin: 0.0,
                color: [2.8, 1.7, 0.65, 0.95],
                sheet: SheetId::MuzzleFire,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 6.0,
                ground_aligned: false,
            });
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (base_r * 0.65),
                vel: fwd * 40.0,
                gravity: 0.0,
                drag: 3.0,
                age: 0.0,
                life: life * 0.85,
                size_start: base_r * 0.7,
                size_end: base_r * 1.15,
                roll: hash01(ev.seed ^ 0x22) * std::f32::consts::TAU,
                spin: 0.0,
                color: [3.2, 2.2, 1.1, 0.9],
                sheet: SheetId::MuzzleFlame,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 4.0,
                ground_aligned: false,
            });
        }

        // Muzzle smoke wisp.
        let smoke_prof = self.profiles.get("muzzleSmoke");
        let smoke_life = range_sample(smoke_prof.and_then(|p| p.life), [0.35, 0.65], ev.seed ^ 0x33);
        for i in 0..2u32 {
            let s = ev.seed.wrapping_add(i * 31);
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world + fwd * (4.0 + i as f32 * 5.0),
                vel: fwd * (42.0 + hash01(s) * 28.0) + Vec3::Y * 18.0 + right * ((hash01(s ^ 7) - 0.5) * 14.0),
                gravity: -12.0,
                drag: 2.8,
                age: 0.0,
                life: smoke_life,
                size_start: 4.5,
                size_end: 18.0,
                roll: hash01(s ^ 0x0D) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x11) - 0.5) * 2.4,
                color: [0.78, 0.78, 0.80, if ev.suppressed { 0.24 } else { 0.36 }],
                sheet: SheetId::MuzzleSmoke,
                additive: false,
                mode: 0.0,
                lit_factor: 0.85,
                soft_depth: 10.0,
                ground_aligned: false,
            });
        }

        // Muzzle sparks.
        let spark_count = if ev.suppressed { 2 } else { 5 };
        for i in 0..spark_count {
            let s = ev.seed.wrapping_add(101 + i * 19);
            let spread_r = (hash01(s) - 0.5) * 0.45;
            let spread_u = (hash01(s ^ 5) - 0.5) * 0.45;
            let dir = (fwd + right * spread_r + up * spread_u).normalize_or_zero();
            self.particles.push(ActiveParticle {
                pos: ev.muzzle_pos_world,
                vel: dir * (160.0 + hash01(s ^ 9) * 140.0),
                gravity: 220.0,
                drag: 1.5,
                age: 0.0,
                life: 0.09 + hash01(s ^ 0x0B) * 0.08,
                size_start: 2.2,
                size_end: 0.8,
                roll: hash01(s ^ 0x0F) * std::f32::consts::TAU,
                spin: 0.0,
                color: [3.6, 2.0, 0.6, 0.95],
                sheet: SheetId::ImpactSpark,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 0.0,
                ground_aligned: false,
            });
        }

        // Dynamic point-light burst for shadows_gpu.
        let (light_radius, light_intensity) = if ev.suppressed {
            (43.0, 0.55)
        } else if ev.is_sniper {
            (148.0, 8.0)
        } else {
            (110.0, 5.2)
        };
        self.point_lights.push(DynamicPointLight {
            center_world: ev.muzzle_pos_world + fwd * 4.0 + up * 2.0,
            color: [1.0, 0.55, 0.22],
            radius: light_radius,
            intensity: light_intensity,
        });

        // Eject a 60Hz spinning brass shell casing from the weapon breech.
        let eject_pos = ev.muzzle_pos_world - fwd * 14.0 + right * 2.2 + up * 1.0;
        let eject_vel = right * (62.0 + hash01(ev.seed ^ 0x44) * 34.0)
            + up * (48.0 + hash01(ev.seed ^ 0x55) * 26.0)
            - fwd * (14.0 + hash01(ev.seed ^ 0x66) * 18.0);
        let scale_mul = if ev.is_bolt_action || ev.is_sniper {
            1.28
        } else if ev.is_pistol {
            0.82
        } else {
            1.0
        };
        if self.casings_and_mags.len() >= 96 {
            self.casings_and_mags.remove(0);
        }
        self.casings_and_mags.push(RigidBodyProp {
            pos: eject_pos,
            vel: eject_vel,
            rot: Quat::from_euler(
                glam::EulerRot::XYZ,
                hash01(ev.seed) * std::f32::consts::TAU,
                hash01(ev.seed ^ 0x03) * std::f32::consts::TAU,
                0.0,
            ),
            ang_vel: Vec3::new(
                (hash01(ev.seed ^ 0x47) - 0.5) * 32.0,
                16.0 + hash01(ev.seed ^ 0x49) * 22.0,
                (hash01(ev.seed ^ 0x4F) - 0.5) * 28.0,
            ),
            radius: 1.2 * scale_mul,
            scale: Vec3::splat(scale_mul),
            age: 0.0,
            life: 1.8,
            bounces: 0,
            settled: false,
            color: [0.88, 0.68, 0.24, 1.0],
            metalness: 0.92,
            roughness: 0.24,
            is_mag: false,
        });
    }

    fn spawn_impact_fx(&mut self, ev: &ImpactEvent) {
        let n = ev.normal_world.normalize_or_zero();
        let n = if n.length_squared() > 0.5 { n } else { Vec3::Y };
        let (t, b) = ortho_basis(n);

        match ev.material {
            SurfaceMaterialKind::Concrete => {
                // Dust cloud + stone chips + tiny impact flash.
                for i in 0..3u32 {
                    let s = ev.seed.wrapping_add(i * 23);
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * (2.5 + i as f32 * 1.8),
                        vel: n * (32.0 + hash01(s) * 24.0)
                            + t * ((hash01(s ^ 3) - 0.5) * 28.0)
                            + b * ((hash01(s ^ 5) - 0.5) * 28.0),
                        gravity: 40.0,
                        drag: 2.5,
                        age: 0.0,
                        life: 0.42 + hash01(s ^ 7) * 0.25,
                        size_start: 5.0,
                        size_end: 19.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 3.0,
                        color: [0.76, 0.74, 0.70, 0.62],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 10.0,
                        ground_aligned: false,
                    });
                }
                self.spawn_sparks(ev.end_world, n, t, b, 3, [2.8, 2.0, 1.0], ev.seed ^ 0x55);
            }
            SurfaceMaterialKind::Metal => {
                self.spawn_sparks(ev.end_world, n, t, b, 8, [3.8, 2.5, 1.1], ev.seed);
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + n * 1.5,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.07,
                    size_start: 7.0,
                    size_end: 2.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [4.0, 2.8, 1.4, 0.95],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 1.0,
                    lit_factor: 0.0,
                    soft_depth: 4.0,
                    ground_aligned: false,
                });
            }
            SurfaceMaterialKind::Wood => {
                // Wood splinters + warm tan sawdust.
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 29);
                    let dir = (n + t * ((hash01(s) - 0.5) * 1.2) + b * ((hash01(s ^ 3) - 0.5) * 1.2))
                        .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 1.5,
                        vel: dir * (70.0 + hash01(s ^ 5) * 80.0),
                        gravity: 280.0,
                        drag: 1.2,
                        age: 0.0,
                        life: 0.35 + hash01(s ^ 7) * 0.22,
                        size_start: 2.8,
                        size_end: 1.8,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 14.0,
                        color: [0.62, 0.44, 0.26, 0.92],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 4.0,
                        ground_aligned: false,
                    });
                }
            }
            SurfaceMaterialKind::Glass => {
                // Sparkling glass shards + crisp white glint.
                for i in 0..6u32 {
                    let s = ev.seed.wrapping_add(i * 37);
                    let dir = (n + t * ((hash01(s) - 0.5) * 1.4) + b * ((hash01(s ^ 3) - 0.5) * 1.4))
                        .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 1.5,
                        vel: dir * (80.0 + hash01(s ^ 5) * 110.0),
                        gravity: 340.0,
                        drag: 0.8,
                        age: 0.0,
                        life: 0.38 + hash01(s ^ 7) * 0.2,
                        size_start: 3.4,
                        size_end: 2.2,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 16.0,
                        color: [1.6, 1.8, 2.0, 0.82],
                        sheet: SheetId::ImpactSpark,
                        additive: true,
                        mode: 0.0,
                        lit_factor: 0.0,
                        soft_depth: 4.0,
                        ground_aligned: false,
                    });
                }
            }
            SurfaceMaterialKind::Dirt => {
                for i in 0..4u32 {
                    let s = ev.seed.wrapping_add(i * 41);
                    let dir = (n + t * ((hash01(s) - 0.5) * 0.9) + b * ((hash01(s ^ 3) - 0.5) * 0.9))
                        .normalize();
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + n * 2.0,
                        vel: dir * (45.0 + hash01(s ^ 5) * 55.0),
                        gravity: 240.0,
                        drag: 1.8,
                        age: 0.0,
                        life: 0.45 + hash01(s ^ 7) * 0.25,
                        size_start: 4.5,
                        size_end: 15.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 0x0B) - 0.5) * 4.0,
                        color: [0.46, 0.36, 0.24, 0.78],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 8.0,
                        ground_aligned: false,
                    });
                }
            }
            SurfaceMaterialKind::Water => {
                // Vertical water splash droplets + expanding horizontal ripple ring!
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 43);
                    self.particles.push(ActiveParticle {
                        pos: ev.end_world + Vec3::Y * 2.0,
                        vel: Vec3::new(
                            (hash01(s) - 0.5) * 45.0,
                            85.0 + hash01(s ^ 3) * 70.0,
                            (hash01(s ^ 5) - 0.5) * 45.0,
                        ),
                        gravity: 340.0,
                        drag: 0.8,
                        age: 0.0,
                        life: 0.42 + hash01(s ^ 7) * 0.18,
                        size_start: 4.0,
                        size_end: 9.0,
                        roll: hash01(s ^ 9) * std::f32::consts::TAU,
                        spin: 0.0,
                        color: [0.82, 0.92, 1.0, 0.72],
                        sheet: SheetId::ImpactDust,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.85,
                        soft_depth: 6.0,
                        ground_aligned: false,
                    });
                }
                self.particles.push(ActiveParticle {
                    pos: ev.end_world + Vec3::Y * 0.6,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.55,
                    size_start: 4.0,
                    size_end: 26.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [0.85, 0.95, 1.0, 0.65],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 3.0,
                    lit_factor: 0.0,
                    soft_depth: 0.0,
                    ground_aligned: true,
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_sparks(
        &mut self,
        origin: Vec3,
        n: Vec3,
        t: Vec3,
        b: Vec3,
        count: u32,
        rgb: [f32; 3],
        seed: u32,
    ) {
        for i in 0..count {
            let s = seed.wrapping_add(i * 17);
            let dir = (n + t * ((hash01(s) - 0.5) * 1.5) + b * ((hash01(s ^ 3) - 0.5) * 1.5))
                .normalize();
            self.particles.push(ActiveParticle {
                pos: origin + n * 1.2,
                vel: dir * (110.0 + hash01(s ^ 5) * 150.0),
                gravity: 300.0,
                drag: 1.4,
                age: 0.0,
                life: 0.14 + hash01(s ^ 7) * 0.14,
                size_start: 2.8,
                size_end: 0.9,
                roll: hash01(s ^ 9) * std::f32::consts::TAU,
                spin: 0.0,
                color: [rgb[0], rgb[1], rgb[2], 0.95],
                sheet: SheetId::ImpactSpark,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 0.0,
                ground_aligned: false,
            });
        }
    }

    fn spawn_hurt_fx(&mut self, ev: &HurtEvent) {
        let dir = ev.shot_dir_world.normalize_or_zero();
        let dir = if dir.length_squared() > 0.5 { dir } else { Vec3::Y };
        let (t, b) = ortho_basis(dir);

        // Blood spray plumes.
        let count = if ev.headshot { 4 } else { 3 };
        for i in 0..count {
            let s = ev.seed.wrapping_add(i * 37);
            let vel = dir * (48.0 + hash01(s) * 62.0)
                + t * ((hash01(s ^ 3) - 0.5) * 34.0)
                + b * ((hash01(s ^ 5) - 0.5) * 34.0);
            self.particles.push(ActiveParticle {
                pos: ev.victim_pos_world,
                vel,
                gravity: 220.0,
                drag: 2.2,
                age: 0.0,
                life: 0.28 + hash01(s ^ 7) * 0.18,
                size_start: 5.0 + (ev.damage / 50.0).clamp(0.0, 3.0),
                size_end: 14.0 + (ev.damage / 20.0).clamp(0.0, 6.0),
                roll: hash01(s ^ 9) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x0B) - 0.5) * 4.0,
                color: [0.58, 0.03, 0.025, 0.88],
                sheet: SheetId::BloodSpray,
                additive: false,
                mode: 0.0,
                lit_factor: 0.85,
                soft_depth: 8.0,
                ground_aligned: false,
            });
        }

        // Headshot mist burst + metallic helmet dink sparks!
        if ev.headshot {
            self.particles.push(ActiveParticle {
                pos: ev.victim_pos_world,
                vel: dir * 24.0 + Vec3::Y * 14.0,
                gravity: 60.0,
                drag: 3.0,
                age: 0.0,
                life: 0.36,
                size_start: 8.0,
                size_end: 24.0,
                roll: hash01(ev.seed ^ 0xAA) * std::f32::consts::TAU,
                spin: 1.5,
                color: [0.72, 0.04, 0.03, 0.86],
                sheet: SheetId::Headshot,
                additive: false,
                mode: 0.0,
                lit_factor: 0.75,
                soft_depth: 8.0,
                ground_aligned: false,
            });
        }
        if ev.helmet_dink {
            self.spawn_sparks(
                ev.victim_pos_world,
                -dir,
                t,
                b,
                9,
                [4.2, 3.2, 1.5],
                ev.seed ^ 0xD14C,
            );
        }
    }

    fn spawn_kill_fx(&mut self, ev: &KillEvent) {
        self.spawn_hurt_fx(&HurtEvent {
            victim_pos_world: ev.victim_pos_world,
            shot_dir_world: ev.shot_dir_world,
            damage: 100.0,
            headshot: ev.headshot,
            helmet_dink: false,
            seed: ev.seed,
        });
    }

    fn spawn_grenade_detonate_fx(&mut self, ev: &GrenadeDetonateEvent) {
        match ev.kind {
            GrenadeKind::HeGrenade => {
                // Bright core flare + anamorphic lens streak + fireball flame + dark smoke shockwave.
                let flare_life = range_sample(
                    self.profiles.get("heFlare").and_then(|p| p.life),
                    [0.20, 0.30],
                    ev.seed,
                );
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 16.0,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: flare_life,
                    size_start: 75.0,
                    size_end: 185.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [5.5, 3.1, 1.2, 1.0],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 18.0,
                    ground_aligned: false,
                });
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 18.0,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.24,
                    size_start: 110.0,
                    size_end: 260.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [4.2, 2.2, 0.85, 0.9],
                    sheet: SheetId::HeLens,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 12.0,
                    ground_aligned: false,
                });
                // Fireball flame plumes.
                for i in 0..5u32 {
                    let s = ev.seed.wrapping_add(i * 53);
                    let ang = hash01(s) * std::f32::consts::TAU;
                    self.particles.push(ActiveParticle {
                        pos: ev.position_world
                            + Vec3::new(ang.cos() * 14.0, 12.0 + i as f32 * 5.0, ang.sin() * 14.0),
                        vel: Vec3::new(ang.cos() * 55.0, 85.0 + hash01(s ^ 3) * 65.0, ang.sin() * 55.0),
                        gravity: 25.0,
                        drag: 2.2,
                        age: 0.0,
                        life: 0.55 + hash01(s ^ 5) * 0.25,
                        size_start: 34.0,
                        size_end: 82.0,
                        roll: hash01(s ^ 7) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 9) - 0.5) * 2.5,
                        color: [3.2, 1.35, 0.35, 0.92],
                        sheet: SheetId::HeFlame,
                        additive: true,
                        mode: 0.0,
                        lit_factor: 0.0,
                        soft_depth: 22.0,
                        ground_aligned: false,
                    });
                }
                // Dark HE blast smoke plumes.
                for i in 0..7u32 {
                    let s = ev.seed.wrapping_add(200 + i * 31);
                    let ang = hash01(s) * std::f32::consts::TAU;
                    self.particles.push(ActiveParticle {
                        pos: ev.position_world + Vec3::new(ang.cos() * 18.0, 18.0, ang.sin() * 18.0),
                        vel: Vec3::new(ang.cos() * 80.0, 65.0 + hash01(s ^ 3) * 55.0, ang.sin() * 80.0),
                        gravity: -15.0,
                        drag: 1.9,
                        age: 0.0,
                        life: 1.65 + hash01(s ^ 5) * 0.75,
                        size_start: 38.0,
                        size_end: 118.0,
                        roll: hash01(s ^ 7) * std::f32::consts::TAU,
                        spin: (hash01(s ^ 9) - 0.5) * 1.4,
                        color: [0.24, 0.22, 0.21, 0.78],
                        sheet: SheetId::HeSmoke,
                        additive: false,
                        mode: 0.0,
                        lit_factor: 0.9,
                        soft_depth: 28.0,
                        ground_aligned: false,
                    });
                }
                // Shockwave ring on the ground.
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 4.0,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.35,
                    size_start: 16.0,
                    size_end: 175.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [2.2, 1.3, 0.65, 0.75],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 3.0,
                    lit_factor: 0.0,
                    soft_depth: 0.0,
                    ground_aligned: true,
                });
                self.point_lights.push(DynamicPointLight {
                    center_world: ev.position_world + Vec3::Y * 20.0,
                    color: [1.0, 0.48, 0.15],
                    radius: 380.0,
                    intensity: 14.0,
                });
            }
            GrenadeKind::Flashbang => {
                self.particles.push(ActiveParticle {
                    pos: ev.position_world,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.22,
                    size_start: 48.0,
                    size_end: 190.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [7.5, 8.0, 9.5, 1.0],
                    sheet: SheetId::HeFlare,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 16.0,
                    ground_aligned: false,
                });
                self.particles.push(ActiveParticle {
                    pos: ev.position_world,
                    vel: Vec3::ZERO,
                    gravity: 0.0,
                    drag: 0.0,
                    age: 0.0,
                    life: 0.28,
                    size_start: 18.0,
                    size_end: 140.0,
                    roll: 0.0,
                    spin: 0.0,
                    color: [4.5, 5.2, 6.5, 0.85],
                    sheet: SheetId::Procedural,
                    additive: true,
                    mode: 3.0,
                    lit_factor: 0.0,
                    soft_depth: 0.0,
                    ground_aligned: false,
                });
                self.point_lights.push(DynamicPointLight {
                    center_world: ev.position_world,
                    color: [0.88, 0.94, 1.0],
                    radius: 440.0,
                    intensity: 18.0,
                });
            }
            GrenadeKind::Decoy => {
                // Decoy muzzle pop flash + sparks.
                self.particles.push(ActiveParticle {
                    pos: ev.position_world + Vec3::Y * 4.0,
                    vel: Vec3::Y * 12.0,
                    gravity: 0.0,
                    drag: 2.0,
                    age: 0.0,
                    life: 0.08,
                    size_start: 12.0,
                    size_end: 22.0,
                    roll: hash01(ev.seed) * std::f32::consts::TAU,
                    spin: 0.0,
                    color: [3.2, 1.9, 0.7, 0.95],
                    sheet: SheetId::MuzzleFire,
                    additive: true,
                    mode: 0.0,
                    lit_factor: 0.0,
                    soft_depth: 6.0,
                    ground_aligned: false,
                });
                self.spawn_sparks(
                    ev.position_world + Vec3::Y * 4.0,
                    Vec3::Y,
                    Vec3::X,
                    Vec3::Z,
                    5,
                    [3.2, 2.0, 0.7],
                    ev.seed,
                );
            }
            GrenadeKind::Smoke | GrenadeKind::Molotov | GrenadeKind::Incendiary => {}
        }
    }

    fn spawn_c4_explosion_fx(&mut self, pos: Vec3, seed: u32) {
        self.particles.push(ActiveParticle {
            pos: pos + Vec3::Y * 24.0,
            vel: Vec3::ZERO,
            gravity: 0.0,
            drag: 0.0,
            age: 0.0,
            life: 0.65,
            size_start: 110.0,
            size_end: 360.0,
            roll: 0.0,
            spin: 0.0,
            color: [9.0, 4.2, 1.4, 1.0],
            sheet: SheetId::HeFlare,
            additive: true,
            mode: 0.0,
            lit_factor: 0.0,
            soft_depth: 24.0,
            ground_aligned: false,
        });
        self.particles.push(ActiveParticle {
            pos: pos + Vec3::Y * 2.0,
            vel: Vec3::ZERO,
            gravity: 0.0,
            drag: 0.0,
            age: 0.0,
            life: 0.65,
            size_start: 56.0,
            size_end: 515.0,
            roll: 0.0,
            spin: 0.0,
            color: [4.0, 1.8, 0.65, 0.9],
            sheet: SheetId::Procedural,
            additive: true,
            mode: 3.0,
            lit_factor: 0.0,
            soft_depth: 0.0,
            ground_aligned: true,
        });
        for i in 0..8u32 {
            let s = seed.wrapping_add(i * 67);
            let ang = hash01(s) * std::f32::consts::TAU;
            self.particles.push(ActiveParticle {
                pos: pos + Vec3::new(ang.cos() * 28.0, 20.0, ang.sin() * 28.0),
                vel: Vec3::new(ang.cos() * 140.0, 150.0 + hash01(s ^ 3) * 120.0, ang.sin() * 140.0),
                gravity: 20.0,
                drag: 1.5,
                age: 0.0,
                life: 1.4,
                size_start: 64.0,
                size_end: 195.0,
                roll: hash01(s ^ 5) * std::f32::consts::TAU,
                spin: (hash01(s ^ 7) - 0.5) * 1.8,
                color: [3.8, 1.5, 0.38, 0.92],
                sheet: SheetId::HeFlame,
                additive: true,
                mode: 0.0,
                lit_factor: 0.0,
                soft_depth: 32.0,
                ground_aligned: false,
            });
        }
        self.point_lights.push(DynamicPointLight {
            center_world: pos + Vec3::Y * 24.0,
            color: [1.0, 0.44, 0.16],
            radius: 560.0,
            intensity: 24.0,
        });
    }

    fn spawn_dropped_mag(&mut self, ev: &MagDropEvent) {
        if self.casings_and_mags.len() >= 120 {
            self.casings_and_mags.remove(0);
        }
        let lower = ev.weapon.to_ascii_lowercase();
        let scale = if lower.contains("pistol")
            || lower.contains("glock")
            || lower.contains("usp")
            || lower.contains("deagle")
        {
            Vec3::new(0.75, 0.72, 0.75)
        } else {
            Vec3::ONE
        };
        self.casings_and_mags.push(RigidBodyProp {
            pos: ev.position_world,
            vel: ev.velocity_world,
            rot: Quat::from_euler(
                glam::EulerRot::XYZ,
                hash01(ev.seed) * std::f32::consts::TAU,
                hash01(ev.seed ^ 0x03) * std::f32::consts::TAU,
                0.0,
            ),
            ang_vel: Vec3::new(
                (hash01(ev.seed ^ 0x0B) - 0.5) * 12.0,
                (hash01(ev.seed ^ 0x0D) - 0.5) * 10.0,
                (hash01(ev.seed ^ 0x11) - 0.5) * 12.0,
            ),
            radius: 2.2,
            scale,
            age: 0.0,
            life: 6.5,
            bounces: 0,
            settled: false,
            color: [0.16, 0.17, 0.19, 1.0],
            metalness: 0.65,
            roughness: 0.48,
            is_mag: true,
        });
    }

    fn spawn_breakable_debris(&mut self, ev: &BreakableEvent) {
        let (color, metalness, roughness, count) = match ev.material {
            SurfaceMaterialKind::Glass => ([0.78, 0.90, 0.96, 0.78], 0.15, 0.12, 18u32),
            SurfaceMaterialKind::Wood => ([0.55, 0.38, 0.22, 1.0], 0.05, 0.78, 14u32),
            SurfaceMaterialKind::Metal => ([0.48, 0.52, 0.56, 1.0], 0.85, 0.32, 12u32),
            _ => ([0.62, 0.60, 0.56, 1.0], 0.05, 0.85, 12u32),
        };
        let ext = ev.half_extents.max(Vec3::splat(6.0));

        for i in 0..count {
            let s = ev.seed.wrapping_add(ev.prop_id as u32 * 97 + i * 31);
            let offset = Vec3::new(
                (hash01(s) - 0.5) * 2.0 * ext.x,
                (hash01(s ^ 3) - 0.5) * 2.0 * ext.y,
                (hash01(s ^ 5) - 0.5) * 2.0 * ext.z,
            );
            let vel = Vec3::new(
                (hash01(s ^ 0x07) - 0.5) * 165.0,
                40.0 + hash01(s ^ 0x09) * 115.0,
                (hash01(s ^ 0x0B) - 0.5) * 165.0,
            );
            let shard_scale = Vec3::new(
                3.0 + hash01(s ^ 0x0D) * 5.5,
                0.7 + hash01(s ^ 0x0F) * 1.4,
                2.5 + hash01(s ^ 0x11) * 4.5,
            );
            if self.debris_shards.len() >= 192 {
                self.debris_shards.remove(0);
            }
            self.debris_shards.push(DebrisShard {
                pos: ev.position_world + offset,
                vel,
                rot: Quat::from_euler(
                    glam::EulerRot::XYZ,
                    hash01(s ^ 0x13) * std::f32::consts::TAU,
                    hash01(s ^ 0x15) * std::f32::consts::TAU,
                    hash01(s ^ 0x17) * std::f32::consts::TAU,
                ),
                ang_vel: Vec3::new(
                    (hash01(s ^ 0x19) - 0.5) * 18.0,
                    (hash01(s ^ 0x1B) - 0.5) * 18.0,
                    (hash01(s ^ 0x1D) - 0.5) * 18.0,
                ),
                scale: shard_scale,
                age: 0.0,
                life: 3.2,
                bounces: 0,
                color,
                metalness,
                roughness,
            });
        }

        // Dust burst on prop shatter.
        for i in 0..4u32 {
            let s = ev.seed.wrapping_add(400 + i * 29);
            self.particles.push(ActiveParticle {
                pos: ev.position_world
                    + Vec3::new(
                        (hash01(s) - 0.5) * ext.x,
                        (hash01(s ^ 3) - 0.5) * ext.y,
                        (hash01(s ^ 5) - 0.5) * ext.z,
                    ),
                vel: Vec3::new((hash01(s ^ 7) - 0.5) * 45.0, 22.0, (hash01(s ^ 9) - 0.5) * 45.0),
                gravity: 10.0,
                drag: 2.0,
                age: 0.0,
                life: 0.9,
                size_start: 14.0,
                size_end: 42.0,
                roll: hash01(s ^ 0x0B) * std::f32::consts::TAU,
                spin: (hash01(s ^ 0x0D) - 0.5) * 1.6,
                color: [color[0], color[1], color[2], 0.42],
                sheet: SheetId::ImpactDust,
                additive: false,
                mode: 0.0,
                lit_factor: 0.9,
                soft_depth: 14.0,
                ground_aligned: false,
            });
        }
    }

    fn update_grenade_ribbons(&mut self, flying: &[FlyingGrenadeState]) {
        for g in flying {
            let entry = self.ribbons.entry(g.id).or_insert_with(|| GrenadeRibbon {
                kind: g.kind,
                team_ct: g.team_ct,
                points: Vec::with_capacity(MAX_RIBBON_POINTS),
                last_seen_age: self.sim_time_sec,
            });
            entry.last_seen_age = self.sim_time_sec;
            let should_push = entry
                .points
                .last()
                .is_none_or(|(p, _)| p.distance_squared(g.position_world) > 16.0);
            if should_push {
                if entry.points.len() >= MAX_RIBBON_POINTS {
                    entry.points.remove(0);
                }
                entry.points.push((g.position_world, self.sim_time_sec));
            }
        }
        let now = self.sim_time_sec;
        self.ribbons.retain(|_, r| {
            r.points.retain(|(_, t)| now - *t < 0.45);
            now - r.last_seen_age < 0.45 && r.points.len() >= 2
        });
    }

    fn emit_c4_lights(&mut self, c4: &PlantedC4State) {
        if c4.defused {
            return;
        }
        if let Some(det_age) = c4.detonated_age_sec {
            if (0.0..0.65).contains(&det_age) {
                let power = (-det_age * 7.5).exp();
                self.point_lights.push(DynamicPointLight {
                    center_world: c4.position_world + Vec3::Y * 18.0,
                    color: [1.0, 0.44, 0.16],
                    radius: 560.0,
                    intensity: 18.0 * power,
                });
            }
            return;
        }
        let pulse = c4_led_blink_pulse(c4.planted_age_sec, c4.timer_sec.max(5.0));
        if pulse > 0.01 {
            self.point_lights.push(DynamicPointLight {
                center_world: c4.position_world + Vec3::new(3.5, 6.2, 1.75),
                color: [1.0, 0.02, 0.01],
                radius: 112.0,
                intensity: 2.2 * pulse,
            });
        }
    }

    /// Fixed-timestep 60Hz rigid-body physics for shell casings & dropped magazines.
    fn step_casings_60hz(&mut self, dt: f32, bvh: Option<&WorldCollisionBvh>) {
        let fixed_dt = 1.0 / CASING_SIM_HZ;
        self.casing_accum = (self.casing_accum + dt).min(0.15);
        while self.casing_accum >= fixed_dt {
            self.casing_accum -= fixed_dt;
            for body in &mut self.casings_and_mags {
                body.age += fixed_dt;
                if body.settled {
                    continue;
                }
                let gravity = if body.is_mag { 420.0 } else { 320.0 };
                body.vel.y -= gravity * fixed_dt;
                let next_pos = body.pos + body.vel * fixed_dt;

                if let Some(bvh) = bvh {
                    let delta = next_pos - body.pos;
                    let dist = delta.length();
                    if dist > 1e-4 {
                        let dir = delta / dist;
                        if let Some(hit) = bvh.raycast(body.pos, dir, dist + body.radius) {
                            let is_floor = hit.normal.y >= 0.65;
                            let rest = if is_floor { 0.38 } else { 0.48 };
                            let friction = if is_floor { 0.42 } else { 0.28 };
                            let spin_damp = if is_floor { 0.68 } else { 0.80 };

                            let vn = body.vel.dot(hit.normal);
                            if vn < 0.0 {
                                let v_normal = hit.normal * vn;
                                let v_tan = body.vel - v_normal;
                                body.vel = v_tan * (1.0 - friction) - v_normal * rest;
                                body.ang_vel *= spin_damp;
                                body.bounces += 1;
                            }
                            body.pos = hit.point + hit.normal * (body.radius + 0.15);
                            if is_floor && (body.bounces >= 3 || body.vel.length_squared() < 100.0)
                            {
                                body.vel = Vec3::ZERO;
                                body.ang_vel = Vec3::ZERO;
                                body.settled = true;
                            }
                        } else {
                            body.pos = next_pos;
                        }
                    }
                } else {
                    body.pos = next_pos;
                }

                // Integrate angular velocity.
                let ang_speed = body.ang_vel.length();
                if ang_speed > 1e-3 {
                    let dq = Quat::from_axis_angle(body.ang_vel / ang_speed, ang_speed * fixed_dt);
                    body.rot = (dq * body.rot).normalize();
                    body.ang_vel *= 0.992;
                }
            }
        }
        self.casings_and_mags.retain(|b| b.age < b.life);
    }

    /// Fixed-timestep 90Hz rigid-body physics for breakable prop debris shards.
    fn step_debris_90hz(&mut self, dt: f32, bvh: Option<&WorldCollisionBvh>) {
        let fixed_dt = 1.0 / DEBRIS_SIM_HZ;
        self.debris_accum = (self.debris_accum + dt).min(0.15);
        while self.debris_accum >= fixed_dt {
            self.debris_accum -= fixed_dt;
            for shard in &mut self.debris_shards {
                shard.age += fixed_dt;
                shard.vel.y -= 540.0 * fixed_dt;
                let next_pos = shard.pos + shard.vel * fixed_dt;
                let radius = shard.scale.y.max(0.8);

                if let Some(bvh) = bvh {
                    let delta = next_pos - shard.pos;
                    let dist = delta.length();
                    if dist > 1e-4 {
                        let dir = delta / dist;
                        if let Some(hit) = bvh.raycast(shard.pos, dir, dist + radius) {
                            let vn = shard.vel.dot(hit.normal);
                            if vn < 0.0 {
                                let v_normal = hit.normal * vn;
                                let v_tan = shard.vel - v_normal;
                                shard.vel = v_tan * 0.62 - v_normal * 0.34;
                                shard.ang_vel *= 0.65;
                                shard.bounces += 1;
                            }
                            shard.pos = hit.point + hit.normal * (radius + 0.15);
                        } else {
                            shard.pos = next_pos;
                        }
                    }
                } else {
                    shard.pos = next_pos;
                }

                let ang_speed = shard.ang_vel.length();
                if ang_speed > 1e-3 {
                    let dq = Quat::from_axis_angle(shard.ang_vel / ang_speed, ang_speed * fixed_dt);
                    shard.rot = (dq * shard.rot).normalize();
                    shard.ang_vel *= 0.994;
                }
            }
        }
        self.debris_shards.retain(|s| s.age < s.life);
    }

    /// Prepares GPU vertex/index/instance buffers and uniforms for this frame.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &FxRenderParams,
        scene_depth_view: Option<&wgpu::TextureView>,
    ) {
        let u = FxFrameUniforms {
            view_proj: params.view_proj.to_cols_array_2d(),
            eye_pos: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.time_sec,
            ],
            sun_dir: [
                params.sun_dir.x,
                params.sun_dir.y,
                params.sun_dir.z,
                params.z_near,
            ],
            sun_color: [
                params.sun_color.x,
                params.sun_color.y,
                params.sun_color.z,
                params.z_far,
            ],
            sky_color: [
                params.sky_color.x,
                params.sky_color.y,
                params.sky_color.z,
                params.viewport_width as f32,
            ],
            ground_color: [
                params.ground_color.x,
                params.ground_color.y,
                params.ground_color.z,
                params.viewport_height as f32,
            ],
            clip_plane: params.clip_plane,
            flags: [
                if params.soft_depth_enabled && scene_depth_view.is_some() {
                    1.0
                } else {
                    0.0
                },
                0.0,
                0.0,
                0.0,
            ],
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&u));
        self.prepared_frame_bg = Some(self.pipelines.create_frame_bind_group(
            device,
            &self.frame_buf,
            scene_depth_view,
        ));

        // 1) Build sprite/ribbon batches grouped by `(sheet, additive)`.
        self.cpu_sprite_verts.clear();
        self.cpu_sprite_indices.clear();
        self.draw_batches.clear();

        // Alpha-blended particles first, then additive particles/ribbons/C4 LED.
        for &additive in &[false, true] {
            for sheet_idx in 0..SHEET_COUNT {
                let idx_start = self.cpu_sprite_indices.len() as u32;
                for p in &self.particles {
                    if p.additive != additive || (p.sheet as usize) != sheet_idx {
                        continue;
                    }
                    if self.cpu_sprite_indices.len() / 6 >= MAX_SPRITE_QUADS {
                        break;
                    }
                    let t = (p.age / p.life.max(1e-4)).clamp(0.0, 1.0);
                    let size = p.size_start + (p.size_end - p.size_start) * t;
                    let fade = 1.0 - smoothstep(0.65, 1.0, t);
                    let color = [p.color[0], p.color[1], p.color[2], p.color[3] * fade];
                    let uv = self.sheets[sheet_idx].uv_at(t);
                    let extra = if (p.mode - 3.0).abs() < 0.1 {
                        0.15 + 0.72 * t
                    } else {
                        0.0
                    };
                    let vp = [p.soft_depth, p.mode, p.lit_factor, extra];
                    if p.ground_aligned {
                        append_oriented_quad(
                            &mut self.cpu_sprite_verts,
                            &mut self.cpu_sprite_indices,
                            p.pos,
                            Vec3::X * size,
                            Vec3::Z * size,
                            uv,
                            color,
                            vp,
                        );
                    } else {
                        append_billboard_quad(
                            &mut self.cpu_sprite_verts,
                            &mut self.cpu_sprite_indices,
                            p.pos,
                            params.camera_right,
                            params.camera_up,
                            size,
                            size,
                            p.roll,
                            uv,
                            color,
                            vp,
                        );
                    }
                }

                // Append grenade ribbon trails & C4 LED/cookie in their matching additive sheets.
                if additive && sheet_idx == SheetId::Procedural as usize {
                    self.append_ribbon_quads(params.eye_pos);
                }
                if additive && sheet_idx == SheetId::C4Led as usize {
                    self.append_c4_led_quad(params.camera_right, params.camera_up);
                }
                if additive && sheet_idx == SheetId::C4Cookie as usize {
                    self.append_c4_cookie_quad();
                }

                let idx_count = self.cpu_sprite_indices.len() as u32 - idx_start;
                if idx_count > 0 {
                    self.draw_batches.push(DrawBatch {
                        sheet_idx,
                        additive,
                        index_start: idx_start,
                        index_count: idx_count,
                    });
                }
            }
        }

        if !self.cpu_sprite_verts.is_empty() {
            queue.write_buffer(
                &self.sprite_vb,
                0,
                bytemuck::cast_slice(&self.cpu_sprite_verts),
            );
            queue.write_buffer(
                &self.sprite_ib,
                0,
                bytemuck::cast_slice(&self.cpu_sprite_indices),
            );
        }

        // 2) Pack instanced 3D mesh transforms (casings, mags, flying grenades, debris).
        self.casing_instances.clear();
        self.mag_instances.clear();
        self.grenade_instances.clear();
        self.debris_instances.clear();

        for b in &self.casings_and_mags {
            let fade = 1.0 - smoothstep((b.life - 0.35).max(0.0), b.life, b.age);
            let mat = Mat4::from_scale_rotation_translation(b.scale, b.rot, b.pos);
            let inst = FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: [b.color[0], b.color[1], b.color[2], b.color[3] * fade],
                material: [b.metalness, b.roughness, 0.0, 0.0],
            };
            if b.is_mag {
                self.mag_instances.push(inst);
            } else {
                self.casing_instances.push(inst);
            }
        }

        for g in &self.flying_grenades {
            let spin = Quat::from_euler(
                glam::EulerRot::XYZ,
                g.age_sec * 9.5,
                g.age_sec * 6.2,
                g.age_sec * 4.1,
            );
            let mat = Mat4::from_scale_rotation_translation(Vec3::ONE, spin, g.position_world);
            self.grenade_instances.push(FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: g.kind.mesh_color(),
                material: [0.55, 0.38, 0.05, 0.0],
            });
        }

        for d in &self.debris_shards {
            let fade = 1.0 - smoothstep((d.life - 0.5).max(0.0), d.life, d.age);
            let mat = Mat4::from_scale_rotation_translation(d.scale, d.rot, d.pos);
            self.debris_instances.push(FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: [d.color[0], d.color[1], d.color[2], d.color[3] * fade],
                material: [d.metalness, d.roughness, 0.0, 0.0],
            });
        }

        let mut all_instances = Vec::with_capacity(
            self.casing_instances.len()
                + self.mag_instances.len()
                + self.grenade_instances.len()
                + self.debris_instances.len(),
        );
        all_instances.extend_from_slice(&self.casing_instances);
        all_instances.extend_from_slice(&self.mag_instances);
        all_instances.extend_from_slice(&self.grenade_instances);
        all_instances.extend_from_slice(&self.debris_instances);
        all_instances.truncate(MAX_MESH_INSTANCES);

        if !all_instances.is_empty() {
            queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&all_instances));
        }
    }

    fn append_ribbon_quads(&mut self, eye_pos: Vec3) {
        for ribbon in self.ribbons.values() {
            let n = ribbon.points.len();
            if n < 2 {
                continue;
            }
            let base_rgb = match ribbon.kind {
                GrenadeKind::Molotov | GrenadeKind::Incendiary => [2.2, 0.68, 0.14],
                _ if ribbon.team_ct => [0.42, 0.78, 1.35],
                _ => [1.35, 0.86, 0.36],
            };
            for i in 0..(n - 1) {
                if self.cpu_sprite_indices.len() / 6 >= MAX_SPRITE_QUADS {
                    break;
                }
                let p0 = ribbon.points[i].0;
                let p1 = ribbon.points[i + 1].0;
                let seg = p1 - p0;
                if seg.length_squared() < 1e-3 {
                    continue;
                }
                let mid = (p0 + p1) * 0.5;
                let to_cam = (eye_pos - mid).normalize_or_zero();
                let side = seg.cross(to_cam).normalize_or_zero();
                if side.length_squared() < 0.25 {
                    continue;
                }
                let t0 = i as f32 / (n - 1) as f32;
                let t1 = (i + 1) as f32 / (n - 1) as f32;
                let w0 = 0.8 + 2.4 * t0;
                let w1 = 0.8 + 2.4 * t1;
                let a0 = t0 * 0.52;
                let a1 = t1 * 0.52;

                let base = self.cpu_sprite_verts.len() as u32;
                let params = [0.0, 2.0, 0.0, 0.0];
                let c0 = [base_rgb[0], base_rgb[1], base_rgb[2], a0];
                let c1 = [base_rgb[0], base_rgb[1], base_rgb[2], a1];
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p0 - side * w0).to_array(),
                    uv: [t0, 0.0],
                    color: c0,
                    params,
                });
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p0 + side * w0).to_array(),
                    uv: [t0, 1.0],
                    color: c0,
                    params,
                });
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p1 + side * w1).to_array(),
                    uv: [t1, 1.0],
                    color: c1,
                    params,
                });
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p1 - side * w1).to_array(),
                    uv: [t1, 0.0],
                    color: c1,
                    params,
                });
                self.cpu_sprite_indices
                    .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
    }

    fn append_c4_led_quad(&mut self, cam_right: Vec3, cam_up: Vec3) {
        let Some(c4) = self.planted_c4 else { return };
        if c4.defused || c4.detonated_age_sec.is_some() {
            return;
        }
        let pulse = c4_led_blink_pulse(c4.planted_age_sec, c4.timer_sec.max(5.0));
        if pulse <= 0.01 {
            return;
        }
        let led_pos = c4.position_world + Vec3::new(3.5, 6.2, 1.75);
        append_billboard_quad(
            &mut self.cpu_sprite_verts,
            &mut self.cpu_sprite_indices,
            led_pos,
            cam_right,
            cam_up,
            7.0 * (0.7 + 0.3 * pulse),
            7.0 * (0.7 + 0.3 * pulse),
            0.0,
            [0.0, 0.0, 1.0, 1.0],
            [5.3 * pulse, 0.08 * pulse, 0.02 * pulse, pulse],
            [4.0, 0.0, 0.0, 0.0],
        );
    }

    fn append_c4_cookie_quad(&mut self) {
        let Some(c4) = self.planted_c4 else { return };
        if c4.defused || c4.detonated_age_sec.is_some() {
            return;
        }
        let pulse = c4_led_blink_pulse(c4.planted_age_sec, c4.timer_sec.max(5.0));
        if pulse <= 0.01 {
            return;
        }
        append_oriented_quad(
            &mut self.cpu_sprite_verts,
            &mut self.cpu_sprite_indices,
            c4.position_world + Vec3::Y * 0.8,
            Vec3::X * 31.0,
            Vec3::Z * 31.0,
            [0.0, 0.0, 1.0, 1.0],
            [1.8 * pulse, 0.04 * pulse, 0.02 * pulse, 0.48 * pulse],
            [0.0, 0.0, 0.0, 0.0],
        );
    }

    /// Renders all 3D instanced rigid-body props (casings, mags, flying grenades, debris) followed
    /// by all animated combat sprite billboards, ribbons, and C4 glow into the active HDR pass.
    pub fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };

        // 1) Draw 3D instanced meshes.
        let mut inst_cursor = 0u32;
        let mesh_groups: [(&StaticMeshGpu, usize); 4] = [
            (&self.casing_mesh, self.casing_instances.len()),
            (&self.mag_mesh, self.mag_instances.len()),
            (&self.grenade_mesh, self.grenade_instances.len()),
            (&self.debris_mesh, self.debris_instances.len()),
        ];
        let any_mesh = mesh_groups.iter().any(|(_, c)| *c > 0);
        if any_mesh {
            pass.set_pipeline(&self.pipelines.mesh_opaque);
            pass.set_bind_group(0, frame_bg, &[]);
            pass.set_vertex_buffer(1, self.instance_buf.slice(..));
            for (mesh, count) in mesh_groups {
                if count == 0 || inst_cursor as usize >= MAX_MESH_INSTANCES {
                    continue;
                }
                let draw_n = (count as u32).min(MAX_MESH_INSTANCES as u32 - inst_cursor);
                pass.set_vertex_buffer(0, mesh.vb.slice(..));
                pass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, inst_cursor..(inst_cursor + draw_n));
                inst_cursor += draw_n;
            }
        }

        // 2) Draw combat sprite billboards, ribbons & C4 glow.
        if !self.draw_batches.is_empty() {
            pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
            pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
            for batch in &self.draw_batches {
                if batch.additive {
                    pass.set_pipeline(&self.pipelines.sprite_additive);
                } else {
                    pass.set_pipeline(&self.pipelines.sprite_alpha);
                }
                pass.set_bind_group(0, frame_bg, &[]);
                pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
                pass.draw_indexed(
                    batch.index_start..(batch.index_start + batch.index_count),
                    0,
                    0..1,
                );
            }
        }
    }
}

/// Exact CS2 C4 accelerating red LED blink pulse in `[0.0, 1.0]`.
///
/// Matches CS2 client timing: starts at `plant + 1.0s`, skips final `1.0s`, and schedules each
/// beep after `max(0.15, 0.1 + 0.9 * time_left / timer_sec)`.
#[must_use]
pub fn c4_led_blink_pulse(planted_age_sec: f32, timer_sec: f32) -> f32 {
    if planted_age_sec < 1.0 || planted_age_sec >= timer_sec - 1.0 || timer_sec <= 2.0 {
        return 0.0;
    }
    let mut t = 1.0_f32;
    let mut last_beep = 1.0_f32;
    while t <= planted_age_sec {
        last_beep = t;
        let left = (timer_sec - t).max(0.0);
        let interval = (0.10 + 0.90 * (left / timer_sec)).max(0.15);
        t += interval;
    }
    let since = planted_age_sec - last_beep;
    if since < 0.0 || since > 0.32 {
        return 0.0;
    }
    1.0 - smoothstep(0.055, 0.32, since)
}

fn range_sample(range: Option<[f32; 2]>, fallback: [f32; 2], seed: u32) -> f32 {
    let [lo, hi] = range.unwrap_or(fallback);
    lo + (hi - lo) * hash01(seed)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn ortho_basis(n: Vec3) -> (Vec3, Vec3) {
    let up = if n.y.abs() < 0.92 { Vec3::Y } else { Vec3::X };
    let t = up.cross(n).normalize_or_zero();
    let b = n.cross(t).normalize_or_zero();
    (t, b)
}

fn hash01(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

fn build_cylinder_mesh(
    device: &wgpu::Device,
    sides: u32,
    r_bottom: f32,
    r_top: f32,
    height: f32,
) -> StaticMeshGpu {
    use wgpu::util::DeviceExt;
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    let half_h = height * 0.5;
    for i in 0..sides {
        let a = (i as f32 / sides as f32) * std::f32::consts::TAU;
        let (s, c) = a.sin_cos();
        let n = [c, 0.0, s];
        verts.push(FxMeshVertex {
            pos: [c * r_bottom, -half_h, s * r_bottom],
            normal: n,
        });
        verts.push(FxMeshVertex {
            pos: [c * r_top, half_h, s * r_top],
            normal: n,
        });
    }
    for i in 0..sides {
        let i0 = i * 2;
        let i1 = ((i + 1) % sides) * 2;
        indices.extend_from_slice(&[i0, i1, i1 + 1, i0, i1 + 1, i0 + 1]);
    }
    let top_center = verts.len() as u32;
    verts.push(FxMeshVertex {
        pos: [0.0, half_h, 0.0],
        normal: [0.0, 1.0, 0.0],
    });
    let bot_center = verts.len() as u32;
    verts.push(FxMeshVertex {
        pos: [0.0, -half_h, 0.0],
        normal: [0.0, -1.0, 0.0],
    });
    for i in 0..sides {
        let i0 = i * 2;
        let i1 = ((i + 1) % sides) * 2;
        indices.extend_from_slice(&[top_center, i0 + 1, i1 + 1]);
        indices.extend_from_slice(&[bot_center, i1, i0]);
    }
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-cyl-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-cyl-ib"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    StaticMeshGpu {
        vb,
        ib,
        index_count: indices.len() as u32,
    }
}

fn build_box_mesh(device: &wgpu::Device, half: Vec3) -> StaticMeshGpu {
    use wgpu::util::DeviceExt;
    let [hx, hy, hz] = half.to_array();
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        ([0.0, 0.0, 1.0], [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]]),
        ([0.0, 0.0, -1.0], [[hx, -hy, -hz], [-hx, -hy, -hz], [-hx, hy, -hz], [hx, hy, -hz]]),
        ([1.0, 0.0, 0.0], [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]]),
        ([-1.0, 0.0, 0.0], [[-hx, -hy, -hz], [-hx, -hy, hz], [-hx, hy, hz], [-hx, hy, -hz]]),
        ([0.0, 1.0, 0.0], [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]]),
        ([0.0, -1.0, 0.0], [[-hx, -hy, -hz], [hx, -hy, -hz], [hx, -hy, hz], [-hx, -hy, hz]]),
    ];
    let mut verts = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (n, corners) in faces {
        let base = verts.len() as u32;
        for p in corners {
            verts.push(FxMeshVertex { pos: p, normal: n });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-box-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fx-box-ib"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    StaticMeshGpu {
        vb,
        ib,
        index_count: indices.len() as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decals_gpu::CollisionTriangle;

    fn floor_bvh() -> WorldCollisionBvh {
        WorldCollisionBvh::from_triangles(vec![
            CollisionTriangle::new(
                Vec3::new(-500.0, 0.0, -500.0),
                Vec3::new(-500.0, 0.0, 500.0),
                Vec3::new(500.0, 0.0, 500.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
            CollisionTriangle::new(
                Vec3::new(-500.0, 0.0, -500.0),
                Vec3::new(500.0, 0.0, 500.0),
                Vec3::new(500.0, 0.0, -500.0),
                false,
                SurfaceMaterialKind::Concrete,
            ),
        ])
    }

    #[test]
    fn combat_fx_60hz_casing_bounce_90hz_debris_c4_tempo_and_vulkan_render() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let bvh = floor_bvh();
        let mut fx = CombatFxSystem::new_procedural(&gpu, 1);

        // 1) Fire AK-47 + drop magazine + shatter glass window + plant C4 + fly smoke grenade!
        let mut frame = CombatFrameInput {
            round_index: 1,
            tick: 100.0,
            tick_rate: 64.0,
            fire_events: vec![FireEvent {
                weapon: "weapon_ak47".to_owned(),
                muzzle_pos_world: Vec3::new(0.0, 48.0, 0.0),
                muzzle_forward: Vec3::NEG_Z,
                muzzle_right: Vec3::X,
                muzzle_up: Vec3::Y,
                suppressed: false,
                is_sniper: false,
                is_pistol: false,
                is_bolt_action: false,
                seed: 7,
            }],
            impact_events: vec![
                ImpactEvent {
                    start_world: Vec3::new(0.0, 48.0, 0.0),
                    end_world: Vec3::new(0.0, 10.0, -80.0),
                    normal_world: Vec3::Z,
                    material: SurfaceMaterialKind::Metal,
                    seed: 13,
                },
                ImpactEvent {
                    start_world: Vec3::new(0.0, 48.0, 0.0),
                    end_world: Vec3::new(20.0, 2.0, -60.0),
                    normal_world: Vec3::Y,
                    material: SurfaceMaterialKind::Water,
                    seed: 17,
                },
            ],
            hurt_events: vec![HurtEvent {
                victim_pos_world: Vec3::new(15.0, 58.0, -70.0),
                shot_dir_world: Vec3::NEG_Z,
                damage: 92.0,
                headshot: true,
                helmet_dink: true,
                seed: 23,
            }],
            mag_drops: vec![MagDropEvent {
                position_world: Vec3::new(2.0, 40.0, 0.0),
                velocity_world: Vec3::new(12.0, -5.0, 8.0),
                weapon: "weapon_ak47".to_owned(),
                seed: 31,
            }],
            breakables: vec![BreakableEvent {
                prop_id: 9,
                position_world: Vec3::new(-20.0, 45.0, -50.0),
                half_extents: Vec3::new(12.0, 18.0, 2.0),
                material: SurfaceMaterialKind::Glass,
                seed: 41,
            }],
            flying_grenades: vec![FlyingGrenadeState {
                id: 500,
                kind: GrenadeKind::HeGrenade,
                position_world: Vec3::new(0.0, 70.0, -30.0),
                velocity_world: Vec3::new(40.0, 10.0, -120.0),
                team_ct: true,
                age_sec: 0.3,
            }],
            planted_c4: Some(PlantedC4State {
                position_world: Vec3::new(30.0, 0.0, -40.0),
                planted_age_sec: 1.02,
                timer_sec: 40.0,
                detonated_age_sec: None,
                defused: false,
            }),
            ..Default::default()
        };
        fx.step(&frame, Some(&bvh));

        assert!(!fx.dynamic_point_lights().is_empty(), "muzzle + C4 LED should emit point lights");
        assert_eq!(fx.casings_and_mags().len(), 2, "1 ejected brass casing + 1 dropped mag");
        assert_eq!(fx.debris_shards().len(), 18, "18 glass shards from shattered window");

        // 2) Step forward 1.2s in 64Hz increments and verify 60Hz casings/mags & 90Hz debris bounce above floor y=0!
        frame.fire_events.clear();
        frame.impact_events.clear();
        frame.hurt_events.clear();
        frame.mag_drops.clear();
        frame.breakables.clear();
        for step_i in 1..=76 {
            frame.tick = 100.0 + f64::from(step_i);
            frame.flying_grenades[0].position_world += Vec3::new(1.5, -0.2, -3.5);
            frame.flying_grenades[0].age_sec += 1.0 / 64.0;
            fx.step(&frame, Some(&bvh));
        }

        let any_bounced_casing = fx.casings_and_mags().iter().any(|b| b.bounces > 0);
        let any_bounced_debris = fx.debris_shards().iter().any(|d| d.bounces > 0);
        assert!(any_bounced_casing, "60Hz shell casing / mag should bounce off floor");
        assert!(any_bounced_debris, "90Hz breakable debris should bounce off floor");
        for b in fx.casings_and_mags() {
            assert!(b.pos.y >= -0.5, "casing penetrated floor: y={}", b.pos.y);
        }

        // 3) Verify C4 LED accelerates: pulse at t=1.02s is bright, later interval is shorter.
        assert!(c4_led_blink_pulse(1.02, 40.0) > 0.8);
        assert_eq!(c4_led_blink_pulse(39.5, 40.0), 0.0, "final second is quiet");

        // 4) Execute full Vulkan render pass for `fx_particles.wgsl` (sprites + 3D meshes).
        let (w, h) = (128u32, 128u32);
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fx-hdr"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fx-depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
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

        let eye = Vec3::new(0.0, 55.0, 110.0);
        let view = crate::camera::look_at_rh(eye, Vec3::new(0.0, 25.0, -50.0), Vec3::Y);
        let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1.0, 2.0, 2000.0);
        fx.prepare(
            &gpu.device,
            &gpu.queue,
            &FxRenderParams {
                view_proj: proj * view,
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
                time_sec: 1.5,
                soft_depth_enabled: false,
            },
            None,
        );

        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-fx-enc"),
        });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-fx-pass"),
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
            fx.render(&mut pass);
        }
        gpu.queue.submit(Some(enc.finish()));
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());

        // 5) Deterministic backward-seek guard resets transient FX cleanly.
        frame.tick = 50.0;
        fx.step(&frame, Some(&bvh));
        assert!(fx.casings_and_mags().is_empty());
        assert!(fx.debris_shards().is_empty());
    }
}
