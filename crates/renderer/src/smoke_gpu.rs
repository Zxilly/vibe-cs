//! Full CS2 32³ Voxel Volumetric Raymarched Smoke (`VolumetricSmokeSystem`).
//!
//! Renders up to 8 concurrent 32³ volumetric smoke clouds packed into a padded 3D GPU atlas
//! (`34 × 34 × (34 * 8)` RGBA8), perturbed by CS2's 128³ 3D Worley-Perlin turbulence volume
//! and 256² blue-noise ray jitter. Supports:
//! - Direct demo `smoke_field` RLE voxel keyframes OR procedural 32³ flood-fill expansion.
//! - CT cool-slate vs T warm-beige dye tinting, smooth bloom-in, and dissipation lifecycle.
//! - Dynamic HE blast cavities (~0.85s re-close) and bullet ray tunnels (~0.42s re-close).
//! - Half-resolution volumetric raymarch (`smoke_ray.wgsl`) + depth-aware bilateral resolve
//!   and premultiplied HDR composite (`smoke_resolve.wgsl`).
//! - Shadow-caster sphere export (`active_shadow_spheres`) for `shadows_gpu`.

use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use rayon::prelude::*;
use vibe_cs_source_assets::{
    NativeActorProbes, NativeNoiseTexture2d, NativeNoiseVolume3d, NativeProbeVolume,
    NativeUtilitySprites, generate_procedural_blue_noise_2d,
};

use crate::{
    camera::source_to_world,
    decals_gpu::WorldCollisionBvh,
    gpu::GpuContext,
    pipelines::HDR_FORMAT,
};

/// Voxel grid dimension per smoke cloud axis (`32 × 32 × 32`).
pub const SMOKE_GRID_EDGE: usize = 32;
/// Padded slot dimension in the 3D atlas (`1`-voxel zero border on each side).
pub const SMOKE_SLOT_EDGE: usize = SMOKE_GRID_EDGE + 2;
/// CS2 world units per smoke voxel cell (`32 * 20 = 640` unit span).
pub const SMOKE_CELL_SIZE: f32 = 20.0;
/// Total world span of a 32³ smoke grid.
pub const SMOKE_SPAN: f32 = SMOKE_GRID_EDGE as f32 * SMOKE_CELL_SIZE;
/// Maximum concurrent volumetric smoke clouds rendered simultaneously.
pub const MAX_SMOKE_CLOUDS: usize = 8;
/// Maximum concurrent HE blast cavities carved through smoke.
pub const MAX_SMOKE_BLAST_HOLES: usize = 8;
/// Maximum concurrent bullet ray tunnels carved through smoke.
pub const MAX_SMOKE_BULLET_TUNNELS: usize = 32;

const DEFAULT_HE_RECLOSE_SEC: f32 = 0.85;
const DEFAULT_BULLET_RECLOSE_SEC: f32 = 0.42;

/// Minimum overhead clearance (CS2 units) below which an HE blast is fully roof-covered (`968dc392:smokeBlast.ts`).
pub const SMOKE_BLAST_ROOF_CLEARANCE_MIN: f32 = 150.0;
/// Maximum upward ray distance checked for HE blast roof cover (`968dc392:smokeBlast.ts`).
pub const SMOKE_BLAST_ROOF_REACH: f32 = 280.0;
/// Open-air HE blast cavity radius in CS2 units (`968dc392:smokeBlast.ts`).
pub const SMOKE_BLAST_OPEN_AIR_RADIUS: f32 = 179.0;
/// Roof-covered HE blast cavity radius in CS2 units (`968dc392:smokeBlast.ts`).
pub const SMOKE_BLAST_COVERED_RADIUS: f32 = 265.0;

const SMOKE_LIGHT_MAX_CACHED_FIELDS: usize = 32;
const HALF_FLOAT_ONE: u16 = 0x3C00;

/// Team identity controlling CS2's subtle cool-slate (CT) vs warm-beige (T) smoke dye.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmokeTeam {
    Ct,
    T,
    #[default]
    Neutral,
}

impl SmokeTeam {
    /// Linear RGB dye color matching CS2 CT/T smoke tinting.
    #[must_use]
    pub const fn dye_rgb(self) -> [f32; 3] {
        match self {
            Self::Ct => [0.80, 0.89, 1.00],
            Self::T => [1.00, 0.90, 0.76],
            Self::Neutral => [0.94, 0.95, 0.96],
        }
    }
}

/// Sparse run of consecutive 32³ smoke voxels (index `x + 32*(y + 32*z)` in Source Z-up space).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmokeVoxelRun {
    pub start: u16,
    pub length: u16,
    pub density: u8,
}

/// Decodes a CS2 demo `smoke_field` keyframe byte payload into `(core_runs, expanded_runs)`.
///
/// Follows the exact Source 2 wire layout (`u16 tagged_start`, `u16 count`, `count` density bytes,
/// high bit `0x8000` indicating expanded edge cells).
#[must_use]
pub fn decode_smoke_field_cells(bytes: &[u8]) -> (Vec<SmokeVoxelRun>, Vec<SmokeVoxelRun>) {
    let mut core: Vec<SmokeVoxelRun> = Vec::new();
    let mut expanded: Vec<SmokeVoxelRun> = Vec::new();
    let mut i = 0usize;
    let mut has_edge = false;
    while i + 4 <= bytes.len() {
        let tagged_start = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let count = usize::from(u16::from_le_bytes([bytes[i + 2], bytes[i + 3]]));
        i += 4;
        if i + count > bytes.len() {
            break;
        }
        let start = tagged_start & 0x7FFF;
        let is_edge = (tagged_start & 0x8000) != 0;
        has_edge |= is_edge;
        for offset in 0..count {
            let idx = start.saturating_add(offset as u16);
            if usize::from(idx) >= SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE {
                continue;
            }
            let val = bytes[i + offset];
            if val == 0 {
                continue;
            }
            push_run(&mut expanded, idx, val);
            if !is_edge {
                push_run(&mut core, idx, val);
            }
        }
        i += count;
    }
    if !has_edge {
        core.clone_from(&expanded);
    }
    (core, expanded)
}

fn push_run(runs: &mut Vec<SmokeVoxelRun>, idx: u16, density: u8) {
    if let Some(last) = runs.last_mut()
        && last.density == density
        && last.start.saturating_add(last.length) == idx
    {
        last.length = last.length.saturating_add(1);
        return;
    }
    runs.push(SmokeVoxelRun {
        start: idx,
        length: 1,
        density,
    });
}

/// High-level input describing one active CS2 smoke cloud for a frame.
#[derive(Debug, Clone)]
pub struct SmokeCloudInput {
    pub id: u64,
    /// Origin in Source Z-up coordinates.
    pub origin_source: [f32; 3],
    /// Nominal cloud radius in CS2 world units (typically `~144.0`).
    pub radius: f32,
    /// Elapsed seconds since smoke bloom started.
    pub age_sec: f32,
    /// Total lifetime in seconds (CS2 standard is `18.0`s).
    pub duration_sec: f32,
    /// Overall opacity multiplier (`0.0..=1.0`).
    pub opacity: f32,
    pub team: SmokeTeam,
    /// Optional custom linear RGB dye override.
    pub custom_dye: Option<[f32; 3]>,
    /// Optional previous keyframe voxel runs (`core`, `expanded`).
    pub prev_voxels: Option<(Vec<SmokeVoxelRun>, Vec<SmokeVoxelRun>)>,
    /// Optional current keyframe voxel runs (`core`, `expanded`).
    pub curr_voxels: Option<(Vec<SmokeVoxelRun>, Vec<SmokeVoxelRun>)>,
    /// Keyframe blend factor (`0.0..=1.0`) between `prev_voxels` and `curr_voxels`.
    pub field_mix: f32,
}

impl SmokeCloudInput {
    /// Creates a procedural smoke cloud at `origin_source` with CS2 defaults.
    #[must_use]
    pub fn procedural(id: u64, origin_source: [f32; 3], age_sec: f32, team: SmokeTeam) -> Self {
        Self {
            id,
            origin_source,
            radius: 144.0,
            age_sec,
            duration_sec: 18.0,
            opacity: 1.0,
            team,
            custom_dye: None,
            prev_voxels: None,
            curr_voxels: None,
            field_mix: 1.0,
        }
    }
}

/// Active HE grenade blast cavity carved through volumetric smoke.
#[derive(Debug, Clone, Copy)]
pub struct SmokeBlastHole {
    pub position_world: Vec3,
    pub radius: f32,
    pub age_sec: f32,
    pub duration_sec: f32,
    /// Overhead solid clearance in CS2 units (`[0, SMOKE_BLAST_ROOF_REACH]`).
    pub roof_clearance: f32,
    /// Roof cover factor in `[0, 1]` (`0` = open air, `1` = ceiling `<= 150u` above blast).
    pub roof_cover: f32,
}

impl SmokeBlastHole {
    /// Current cavity carve strength in `[0.0, 1.0]` (rapid opening, smooth re-close over `duration_sec`).
    #[must_use]
    pub fn carve_strength(&self) -> f32 {
        if self.age_sec < 0.0 || self.age_sec >= self.duration_sec || self.duration_sec <= 1e-4 {
            return 0.0;
        }
        let open = smoothstep(0.0, 0.08, self.age_sec);
        let close = 1.0 - smoothstep(self.duration_sec * 0.25, self.duration_sec, self.age_sec);
        (open * close).clamp(0.0, 1.0)
    }

    /// Warm orange blast rim glow intensity during the first ~0.35s of detonation.
    #[must_use]
    pub fn glow_strength(&self) -> f32 {
        if self.age_sec < 0.0 || self.age_sec >= 0.45 {
            return 0.0;
        }
        let rise = smoothstep(0.0, 0.04, self.age_sec);
        let fade = 1.0 - smoothstep(0.06, 0.45, self.age_sec);
        (rise * fade).clamp(0.0, 1.0)
    }
}

/// Active cylindrical bullet tunnel carved through volumetric smoke.
#[derive(Debug, Clone, Copy)]
pub struct SmokeBulletTunnel {
    pub start_world: Vec3,
    pub end_world: Vec3,
    pub radius: f32,
    pub age_sec: f32,
    pub duration_sec: f32,
}

impl SmokeBulletTunnel {
    /// Current cylindrical carve strength in `[0.0, 1.0]` (re-closes over `duration_sec`, ~0.42s).
    #[must_use]
    pub fn carve_strength(&self) -> f32 {
        if self.age_sec < 0.0 || self.age_sec >= self.duration_sec || self.duration_sec <= 1e-4 {
            return 0.0;
        }
        let open = smoothstep(0.0, 0.025, self.age_sec);
        let close = 1.0 - smoothstep(self.duration_sec * 0.18, self.duration_sec, self.age_sec);
        (open * close).clamp(0.0, 1.0)
    }
}

/// Shadow-caster sphere exported for `shadows_gpu` so active smokes attenuate sunlight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeShadowSphere {
    pub center_world: Vec3,
    pub radius: f32,
    pub density: f32,
    pub opacity: f32,
}

/// CPU voxel snapshot of one active volumetric smoke cloud for `shadows_gpu` (48x48x2ch atlas)
/// and diagnostics.
#[derive(Debug, Clone)]
pub struct SmokeVoxelSnapshot {
    pub slot: u32,
    pub origin_world: Vec3,
    pub aabb_min: Vec3,
    pub aabb_max: Vec3,
    pub radius: f32,
    pub opacity: f32,
    pub field_mix: f32,
    pub age_sec: f32,
    /// Flat 32³ current expanded density bytes (Source Z-up index `x + 32*(y + 32*z)`).
    pub density_grid: Vec<u8>,
    /// Flat 32³ current core density bytes (Source Z-up index `x + 32*(y + 32*z)`).
    pub core_grid: Vec<u8>,
}

/// Compact active smoke slot descriptor consumed by `fire_gpu` for smoke-occluded fire bloom
/// (`968dc392:fireBloomSmoke.ts`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SmokeBloomSlot {
    pub origin_world: Vec3,
    pub slot: u32,
    pub aabb_min: Vec3,
    pub aabb_max: Vec3,
    pub opacity: f32,
    pub field_mix: f32,
}

/// Per-frame camera & lighting inputs for volumetric smoke rendering.
#[derive(Debug, Clone, Copy)]
pub struct SmokeRenderParams {
    pub inv_view_proj: Mat4,
    pub eye_pos: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    pub z_near: f32,
    pub z_far: f32,
    pub time_sec: f32,
    pub full_width: u32,
    pub full_height: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SmokeFrameUniforms {
    inv_view_proj: [[f32; 4]; 4],
    eye_pos: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    sky_color: [f32; 4],
    ground_color: [f32; 4],
    counts: [u32; 4],
    full_dims: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SmokeCloudGpu {
    origin_slot: [f32; 4],
    aabb_min: [f32; 4],
    aabb_max: [f32; 4],
    state: [f32; 4],
    dye_color: [f32; 4],
    light_flags: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SmokeBlastHoleGpu {
    pos_radius: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SmokeBulletTunnelGpu {
    start_radius: [f32; 4],
    end_strength: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SmokeSceneBuffer {
    clouds: [SmokeCloudGpu; MAX_SMOKE_CLOUDS],
    blasts: [SmokeBlastHoleGpu; MAX_SMOKE_BLAST_HOLES],
    bullets: [SmokeBulletTunnelGpu; MAX_SMOKE_BULLET_TUNNELS],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ResolveUniforms {
    dims: [f32; 4],
    depth: [f32; 4],
}

#[derive(Debug, Clone)]
struct CpuCloudSlot {
    slot: u32,
    origin_world: Vec3,
    aabb_min: Vec3,
    aabb_max: Vec3,
    radius: f32,
    opacity: f32,
    field_mix: f32,
    age_sec: f32,
    /// Flat 32³ current expanded density bytes for fast CPU queries (`density_at_world`).
    density_grid: Vec<u8>,
    /// Flat 32³ current core density bytes for shadow atlas & fire bloom queries.
    core_grid: Vec<u8>,
}

struct HalfResTargets {
    full_width: u32,
    full_height: u32,
    half_width: u32,
    half_height: u32,
    _color_tex: wgpu::Texture,
    color_view: wgpu::TextureView,
    _moments_tex: wgpu::Texture,
    moments_view: wgpu::TextureView,
}

/// Complete CS2 32³ volumetric smoke raymarching and bilateral resolve GPU subsystem.
pub struct VolumetricSmokeSystem {
    ray_pipeline: wgpu::RenderPipeline,
    resolve_pipeline: wgpu::RenderPipeline,
    ray_bgl: wgpu::BindGroupLayout,
    resolve_bgl: wgpu::BindGroupLayout,

    frame_uniform_buf: wgpu::Buffer,
    scene_uniform_buf: wgpu::Buffer,
    resolve_uniform_buf: wgpu::Buffer,

    atlas_tex: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    light_atlas_tex: wgpu::Texture,
    light_atlas_view: wgpu::TextureView,
    _noise_3d_tex: wgpu::Texture,
    noise_3d_view: wgpu::TextureView,
    noise_3d_dims: [u32; 3],
    _blue_noise_tex: wgpu::Texture,
    blue_noise_view: wgpu::TextureView,
    blue_noise_dims: [u32; 2],
    linear_clamp: wgpu::Sampler,
    linear_repeat: wgpu::Sampler,

    targets: Option<HalfResTargets>,
    active_clouds: Vec<CpuCloudSlot>,
    blast_holes: Vec<SmokeBlastHole>,
    bullet_tunnels: Vec<SmokeBulletTunnel>,
    frame_index: u32,
    /// Reusable staging buffer for one padded `34×34×34×4` density slot upload.
    slot_staging: Vec<u8>,
    /// Reusable staging buffer for one padded `34×34×34×4` RGBA16F light probe slot upload.
    light_slot_staging: Vec<u16>,
    /// Map 6-face actor probes used to bake per-cloud 32³ irradiance + sun visibility fields.
    actor_probes: Option<NativeActorProbes>,
    /// LRU cache of baked 32³ RGBA16F smoke light fields keyed by quantized Source center.
    light_field_cache: HashMap<[i32; 3], Vec<u16>>,
    light_field_order: VecDeque<[i32; 3]>,
    /// Last uploaded light-field center key per atlas slot to avoid redundant GPU uploads.
    uploaded_light_keys: [Option<[i32; 3]>; MAX_SMOKE_CLOUDS],
    /// Cached GPU cloud records updated on `update_clouds`.
    gpu_clouds: [SmokeCloudGpu; MAX_SMOKE_CLOUDS],
    gpu_cloud_count: u32,
}

impl std::fmt::Debug for VolumetricSmokeSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolumetricSmokeSystem")
            .field("active_clouds", &self.active_clouds.len())
            .field("blast_holes", &self.blast_holes.len())
            .field("bullet_tunnels", &self.bullet_tunnels.len())
            .field("frame_index", &self.frame_index)
            .finish_non_exhaustive()
    }
}

impl VolumetricSmokeSystem {
    /// Shared 128³ Worley-Perlin 3D noise texture view (also sampled by CS2 ground fire field).
    #[must_use]
    pub fn noise_3d_view(&self) -> &wgpu::TextureView {
        &self.noise_3d_view
    }

    /// Padded 3D smoke voxel density atlas view (`34 × 34 × (34 * 8)` RGBA8), shared with
    /// `GroundFireSystem` for smoke-occluded fire bloom transmission (`968dc392:fireBloomSmoke.ts`).
    #[must_use]
    pub fn atlas_view(&self) -> &wgpu::TextureView {
        &self.atlas_view
    }

    /// Dimensions of the active 3D Worley-Perlin turbulence noise volume (`[w, h, d]`).
    #[must_use]
    pub fn noise_3d_dims(&self) -> [u32; 3] {
        self.noise_3d_dims
    }

    /// Dimensions of the active 2D blue-noise dither texture (`[w, h]`).
    #[must_use]
    pub fn blue_noise_dims(&self) -> [u32; 2] {
        self.blue_noise_dims
    }

    /// Sets the map's 6-face light probe volumes (`968dc392:smokeLightProbe.ts`) so each active
    /// smoke cloud bakes a per-voxel 32³ RGBA16F irradiance + sun visibility field.
    pub fn set_actor_probes(&mut self, probes: Option<&NativeActorProbes>) {
        self.actor_probes = probes.cloned();
        self.light_field_cache.clear();
        self.light_field_order.clear();
        self.uploaded_light_keys = [None; MAX_SMOKE_CLOUDS];
    }

    /// Creates a new volumetric smoke system uploading CS2's 128³ Worley-Perlin noise and
    /// 256² blue-noise dither textures from `NativeUtilitySprites`.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites) -> Self {
        Self::from_noise(gpu, &sprites.smoke_noise_3d, &sprites.blue_noise)
    }

    /// Creates a volumetric smoke system backed by full-resolution `128³ / 256²` procedural
    /// noise textures (cached once per process for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext) -> Self {
        let (noise_3d, blue_noise) = cached_procedural_smoke_noise();
        Self::from_noise(gpu, noise_3d, blue_noise)
    }

    /// Creates a volumetric smoke system from explicit 3D noise and 2D blue-noise volumes.
    pub fn from_noise(
        gpu: &GpuContext,
        noise_3d: &NativeNoiseVolume3d,
        blue_noise: &NativeNoiseTexture2d,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = gpu.pipeline_cache.as_ref();

        let ray_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke-ray-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/smoke_ray.wgsl").into()),
        });
        let resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smoke-resolve-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/smoke_resolve.wgsl").into()),
        });

        let ray_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smoke-ray-bgl"),
            entries: &[
                uniform_entry(0),
                uniform_entry(1),
                tex_3d_entry(2),
                tex_3d_entry(3),
                tex_2d_entry(4, wgpu::TextureSampleType::Float { filterable: true }),
                tex_2d_entry(5, wgpu::TextureSampleType::Depth),
                sampler_entry(6),
                sampler_entry(7),
                tex_3d_entry(8),
            ],
        });

        let resolve_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smoke-resolve-bgl"),
            entries: &[
                uniform_entry(0),
                tex_2d_entry(1, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(3, wgpu::TextureSampleType::Depth),
            ],
        });

        let ray_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smoke-ray-pl"),
            bind_group_layouts: &[Some(&ray_bgl)],
            immediate_size: 0,
        });
        let resolve_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smoke-resolve-pl"),
            bind_group_layouts: &[Some(&resolve_bgl)],
            immediate_size: 0,
        });

        let ray_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smoke-ray-pipeline"),
            layout: Some(&ray_pl),
            vertex: wgpu::VertexState {
                module: &ray_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ray_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba16Float,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
            }),
            multiview_mask: None,
            cache,
        });

        let resolve_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smoke-resolve-pipeline"),
            layout: Some(&resolve_pl),
            vertex: wgpu::VertexState {
                module: &resolve_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &resolve_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });

        let frame_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-frame-uniforms"),
            size: std::mem::size_of::<SmokeFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let scene_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-scene-uniforms"),
            size: std::mem::size_of::<SmokeSceneBuffer>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let resolve_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-resolve-uniforms"),
            size: std::mem::size_of::<ResolveUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Padded 3D smoke voxel atlas: 34 x 34 x (34 * 8) RGBA8.
        let atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-voxel-atlas-3d"),
            size: wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: (SMOKE_SLOT_EDGE * MAX_SMOKE_CLOUDS) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
        });
        let atlas_view = atlas_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });

        // Padded 3D smoke light probe atlas: 34 x 34 x (34 * 8) RGBA16F (irradiance RGB + sun visibility A).
        let light_atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-light-atlas-3d"),
            size: wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: (SMOKE_SLOT_EDGE * MAX_SMOKE_CLOUDS) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
        });
        let light_atlas_view = light_atlas_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });

        let (noise_3d_tex, noise_3d_view, noise_3d_dims) = upload_noise_3d(device, queue, noise_3d);
        let (blue_noise_tex, blue_noise_view, blue_noise_dims) =
            upload_blue_noise_2d(device, queue, blue_noise);

        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("smoke-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let linear_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("smoke-linear-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        Self {
            ray_pipeline,
            resolve_pipeline,
            ray_bgl,
            resolve_bgl,
            frame_uniform_buf,
            scene_uniform_buf,
            resolve_uniform_buf,
            atlas_tex,
            atlas_view,
            light_atlas_tex,
            light_atlas_view,
            _noise_3d_tex: noise_3d_tex,
            noise_3d_view,
            noise_3d_dims,
            _blue_noise_tex: blue_noise_tex,
            blue_noise_view,
            blue_noise_dims,
            linear_clamp,
            linear_repeat,
            targets: None,
            active_clouds: Vec::new(),
            blast_holes: Vec::new(),
            bullet_tunnels: Vec::new(),
            frame_index: 0,
            slot_staging: vec![0u8; SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * 4],
            light_slot_staging: vec![
                HALF_FLOAT_ONE;
                SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * 4
            ],
            actor_probes: None,
            light_field_cache: HashMap::new(),
            light_field_order: VecDeque::new(),
            uploaded_light_keys: [None; MAX_SMOKE_CLOUDS],
            gpu_clouds: [SmokeCloudGpu::zeroed(); MAX_SMOKE_CLOUDS],
            gpu_cloud_count: 0,
        }
    }

    /// Adds a temporary HE blast cavity through volumetric smoke (re-closes over `duration_sec`,
    /// defaulting to `~0.85s` if `duration_sec <= 0.0`).
    pub fn add_he_blast_hole(&mut self, position_world: Vec3, radius: f32, duration_sec: f32) {
        self.add_he_blast_hole_with_bvh(position_world, radius, duration_sec, None);
    }

    /// Adds a roof-clearance-aware HE blast cavity through volumetric smoke matching
    /// `968dc392:smokeBlast.ts:402-404` & `mapRoof.ts::roofClearance`.
    ///
    /// When an overhead ceiling lies within `150..280` units above `position_world`, the blast
    /// expands toward the covered cavity radius (`265 / 179 ≈ 1.48x`) and refills faster
    /// (`1.94 / 3.85 ≈ 0.504x`).
    pub fn add_he_blast_hole_with_bvh(
        &mut self,
        position_world: Vec3,
        radius: f32,
        duration_sec: f32,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        if self.blast_holes.len() >= MAX_SMOKE_BLAST_HOLES {
            self.blast_holes.remove(0);
        }
        let (roof_clearance, roof_cover) = eval_he_roof_clearance(bvh, position_world);
        let base_radius = radius.max(32.0);
        let cover_radius_scale =
            1.0 + (SMOKE_BLAST_COVERED_RADIUS / SMOKE_BLAST_OPEN_AIR_RADIUS - 1.0) * roof_cover;
        let base_duration = if duration_sec > 0.0 {
            duration_sec
        } else {
            DEFAULT_HE_RECLOSE_SEC
        };
        let cover_duration_scale = 1.0 + (1.94 / 3.85 - 1.0) * roof_cover;
        self.blast_holes.push(SmokeBlastHole {
            position_world,
            radius: base_radius * cover_radius_scale,
            age_sec: 0.0,
            duration_sec: (base_duration * cover_duration_scale).max(0.25),
            roof_clearance,
            roof_cover,
        });
    }

    /// Adds a temporary cylindrical bullet ray tunnel through volumetric smoke (re-closes over
    /// `duration_sec`, defaulting to `~0.42s` if `duration_sec <= 0.0`).
    pub fn add_bullet_tunnel(
        &mut self,
        start_world: Vec3,
        end_world: Vec3,
        radius: f32,
        duration_sec: f32,
    ) {
        if (end_world - start_world).length_squared() < 1.0 {
            return;
        }
        if self.bullet_tunnels.len() >= MAX_SMOKE_BULLET_TUNNELS {
            self.bullet_tunnels.remove(0);
        }
        self.bullet_tunnels.push(SmokeBulletTunnel {
            start_world,
            end_world,
            radius: radius.max(6.0),
            age_sec: 0.0,
            duration_sec: if duration_sec > 0.0 {
                duration_sec
            } else {
                DEFAULT_BULLET_RECLOSE_SEC
            },
        });
    }

    /// Advances active HE blast holes and bullet tunnels by `dt_sec`, pruning expired cavities.
    pub fn step_holes(&mut self, dt_sec: f32) {
        let dt = dt_sec.max(0.0);
        for hole in &mut self.blast_holes {
            hole.age_sec += dt;
        }
        self.blast_holes
            .retain(|h| h.age_sec >= 0.0 && h.age_sec < h.duration_sec);

        for tunnel in &mut self.bullet_tunnels {
            tunnel.age_sec += dt;
        }
        self.bullet_tunnels
            .retain(|t| t.age_sec >= 0.0 && t.age_sec < t.duration_sec);
    }

    /// Clears all active blast holes and bullet tunnels (e.g. on round reset or backward seek).
    pub fn clear_holes(&mut self) {
        self.blast_holes.clear();
        self.bullet_tunnels.clear();
    }

    /// Active HE blast holes currently carving smoke.
    #[must_use]
    pub fn blast_holes(&self) -> &[SmokeBlastHole] {
        &self.blast_holes
    }

    /// Active bullet ray tunnels currently carving smoke.
    #[must_use]
    pub fn bullet_tunnels(&self) -> &[SmokeBulletTunnel] {
        &self.bullet_tunnels
    }

    /// Uploads active smoke cloud 32³ voxel grids (and per-cloud 6-face light probe fields when
    /// map probes are loaded) into the GPU 3D atlases and updates occupied AABBs.
    pub fn update_clouds(&mut self, queue: &wgpu::Queue, clouds: &[SmokeCloudInput]) {
        self.active_clouds.clear();
        self.gpu_clouds = [SmokeCloudGpu::zeroed(); MAX_SMOKE_CLOUDS];
        self.gpu_cloud_count = 0;

        for (slot, cloud) in clouds.iter().take(MAX_SMOKE_CLOUDS).enumerate() {
            let lifecycle = smoke_lifecycle_opacity(cloud.age_sec, cloud.duration_sec);
            let opacity = (cloud.opacity * lifecycle).clamp(0.0, 1.0);
            if opacity <= 0.002 {
                continue;
            }

            let origin_world = source_to_world(cloud.origin_source);
            let (aabb_min, aabb_max, density_grid, core_grid, field_mix) =
                if let Some((cc, ce)) = &cloud.curr_voxels {
                    let (prev_core, prev_exp, fmix) = if let Some((pc, pe)) = &cloud.prev_voxels {
                        (pc.as_slice(), pe.as_slice(), cloud.field_mix.clamp(0.0, 1.0))
                    } else {
                        (cc.as_slice(), ce.as_slice(), 1.0)
                    };
                    let (bmin, bmax, dg, cg) =
                        self.upload_slot(queue, slot, prev_core, prev_exp, cc.as_slice(), ce.as_slice());
                    (bmin, bmax, dg, cg, fmix)
                } else {
                    // Procedural 32^3 flood-fill ellipsoid when demo `smoke_field` cells are absent.
                    let (core, expanded) =
                        generate_procedural_smoke_voxels(cloud.id, cloud.radius, cloud.age_sec);
                    let (bmin, bmax, dg, cg) =
                        self.upload_slot(queue, slot, &core, &expanded, &core, &expanded);
                    (bmin, bmax, dg, cg, 1.0)
                };

            let has_light_probe = self.upload_light_slot(queue, slot, cloud.origin_source);
            let world_min = origin_world + aabb_min;
            let world_max = origin_world + aabb_max;
            let dye = cloud.custom_dye.unwrap_or_else(|| cloud.team.dye_rgb());
            let dye_strength = 0.50 * smoothstep(0.0, 2.5, cloud.age_sec).max(0.25);

            self.gpu_clouds[slot] = SmokeCloudGpu {
                origin_slot: [origin_world.x, origin_world.y, origin_world.z, slot as f32],
                aabb_min: [world_min.x, world_min.y, world_min.z, field_mix],
                aabb_max: [world_max.x, world_max.y, world_max.z, opacity],
                state: [cloud.age_sec, cloud.radius.max(32.0), 1.0, cloud.age_sec],
                dye_color: [dye[0], dye[1], dye[2], dye_strength],
                light_flags: [if has_light_probe { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
            };
            self.active_clouds.push(CpuCloudSlot {
                slot: slot as u32,
                origin_world,
                aabb_min: world_min,
                aabb_max: world_max,
                radius: cloud.radius.max(32.0),
                opacity,
                field_mix,
                age_sec: cloud.age_sec,
                density_grid,
                core_grid,
            });
            self.gpu_cloud_count = (slot + 1) as u32;
        }
    }

    fn upload_light_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: usize,
        origin_source: [f32; 3],
    ) -> bool {
        let Some(probes) = &self.actor_probes else {
            return false;
        };
        if probes.volumes.is_empty() && probes.grid.is_none() {
            return false;
        }

        let key = [
            origin_source[0].round() as i32,
            origin_source[1].round() as i32,
            origin_source[2].round() as i32,
        ];
        if self.uploaded_light_keys[slot] == Some(key) {
            return true;
        }

        let field = if let Some(cached) = self.light_field_cache.get(&key) {
            cached.clone()
        } else {
            let mut baked = vec![HALF_FLOAT_ONE; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4];
            if !probes.volumes.is_empty() {
                bake_smoke_light(&probes.volumes, origin_source, &mut baked);
            } else if let Some(grid) = &probes.grid {
                bake_smoke_light_from_grid(grid, origin_source, &mut baked);
            }
            if self.light_field_cache.len() >= SMOKE_LIGHT_MAX_CACHED_FIELDS
                && let Some(oldest) = self.light_field_order.pop_front()
            {
                self.light_field_cache.remove(&oldest);
            }
            self.light_field_cache.insert(key, baked.clone());
            self.light_field_order.push_back(key);
            baked
        };

        // Pack 32³ RGBA16F field into padded 34³ slot with clamped edge borders so trilinear
        // filtering near the boundary never bleeds zeros.
        for pz in 0..SMOKE_SLOT_EDGE {
            let sz = pz.saturating_sub(1).min(SMOKE_GRID_EDGE - 1);
            for py in 0..SMOKE_SLOT_EDGE {
                let sy = py.saturating_sub(1).min(SMOKE_GRID_EDGE - 1);
                for px in 0..SMOKE_SLOT_EDGE {
                    let sx = px.saturating_sub(1).min(SMOKE_GRID_EDGE - 1);
                    let src_idx = (sx + SMOKE_GRID_EDGE * (sy + SMOKE_GRID_EDGE * sz)) * 4;
                    let dst_idx = ((pz * SMOKE_SLOT_EDGE + py) * SMOKE_SLOT_EDGE + px) * 4;
                    self.light_slot_staging[dst_idx..dst_idx + 4]
                        .copy_from_slice(&field[src_idx..src_idx + 4]);
                }
            }
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.light_atlas_tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: (slot * SMOKE_SLOT_EDGE) as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&self.light_slot_staging),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((SMOKE_SLOT_EDGE * 8) as u32),
                rows_per_image: Some(SMOKE_SLOT_EDGE as u32),
            },
            wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: SMOKE_SLOT_EDGE as u32,
            },
        );
        self.uploaded_light_keys[slot] = Some(key);
        true
    }

    fn upload_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: usize,
        prev_core: &[SmokeVoxelRun],
        prev_exp: &[SmokeVoxelRun],
        curr_core: &[SmokeVoxelRun],
        curr_exp: &[SmokeVoxelRun],
    ) -> (Vec3, Vec3, Vec<u8>, Vec<u8>) {
        self.slot_staging.fill(0);
        let mut density_grid = vec![0u8; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE];
        let mut core_grid = vec![0u8; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE];

        let mut min_x = SMOKE_GRID_EDGE;
        let mut min_y = SMOKE_GRID_EDGE;
        let mut min_z = SMOKE_GRID_EDGE;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut max_z = 0usize;
        let mut any_vox = false;

        let channels: [(usize, &[SmokeVoxelRun]); 4] = [
            (0, prev_exp),
            (1, curr_exp),
            (2, prev_core),
            (3, curr_core),
        ];

        for (ch, runs) in channels {
            for run in runs {
                let start = usize::from(run.start);
                let end = (start + usize::from(run.length))
                    .min(SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE);
                for idx in start..end {
                    let x = idx % SMOKE_GRID_EDGE;
                    let y = (idx / SMOKE_GRID_EDGE) % SMOKE_GRID_EDGE;
                    let z = idx / (SMOKE_GRID_EDGE * SMOKE_GRID_EDGE);
                    let px = x + 1;
                    let py = y + 1;
                    let pz = z + 1;
                    let dst = ((pz * SMOKE_SLOT_EDGE + py) * SMOKE_SLOT_EDGE + px) * 4 + ch;
                    self.slot_staging[dst] = run.density;
                    if ch == 1 {
                        density_grid[idx] = density_grid[idx].max(run.density);
                    } else if ch == 3 {
                        core_grid[idx] = core_grid[idx].max(run.density);
                    }
                    if ch <= 1 && run.density > 0 {
                        any_vox = true;
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                        min_z = min_z.min(z);
                        max_z = max_z.max(z);
                    }
                }
            }
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas_tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: (slot * SMOKE_SLOT_EDGE) as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &self.slot_staging,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((SMOKE_SLOT_EDGE * 4) as u32),
                rows_per_image: Some(SMOKE_SLOT_EDGE as u32),
            },
            wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: SMOKE_SLOT_EDGE as u32,
            },
        );

        if !any_vox {
            return (Vec3::ZERO, Vec3::ZERO, density_grid, core_grid);
        }

        let half = SMOKE_SPAN * 0.5;
        let lo = |c: usize| ((c as f32 - 0.5) * SMOKE_CELL_SIZE - half).max(-half);
        let hi = |c: usize| ((c as f32 + 1.5) * SMOKE_CELL_SIZE - half).min(half);
        // Convert Source Z-up cell bounds (x, y, z) to renderer Y-up (x, z, -y).
        let aabb_min = Vec3::new(lo(min_x), lo(min_z), -hi(max_y));
        let aabb_max = Vec3::new(hi(max_x), hi(max_z), -lo(min_y));
        (aabb_min, aabb_max, density_grid, core_grid)
    }

    /// Returns real per-cloud 32³ voxel occupancy snapshots for `shadows_gpu` (48×48×2ch smoke
    /// shadow atlas) and diagnostics.
    #[must_use]
    pub fn voxel_grid_snapshot(&self) -> Vec<SmokeVoxelSnapshot> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.01)
            .map(|c| SmokeVoxelSnapshot {
                slot: c.slot,
                origin_world: c.origin_world,
                aabb_min: c.aabb_min,
                aabb_max: c.aabb_max,
                radius: c.radius,
                opacity: c.opacity,
                field_mix: c.field_mix,
                age_sec: c.age_sec,
                density_grid: c.density_grid.clone(),
                core_grid: c.core_grid.clone(),
            })
            .collect()
    }

    /// Returns compact active smoke slot descriptors for `GroundFireSystem` smoke-occluded bloom
    /// transmission (`968dc392:fireBloomSmoke.ts`).
    #[must_use]
    pub fn smoke_slots_for_fire_bloom(&self) -> Vec<SmokeBloomSlot> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.01)
            .map(|c| SmokeBloomSlot {
                origin_world: c.origin_world,
                slot: c.slot,
                aabb_min: c.aabb_min,
                aabb_max: c.aabb_max,
                opacity: c.opacity,
                field_mix: c.field_mix,
            })
            .collect()
    }

    /// Returns world-space shadow spheres for active smokes so Wave 3 can feed them into `shadows_gpu`.
    #[must_use]
    pub fn active_shadow_spheres(&self) -> Vec<SmokeShadowSphere> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.02)
            .map(|c| {
                let center_world = (c.aabb_min + c.aabb_max) * 0.5;
                let half_ext = (c.aabb_max - c.aabb_min) * 0.5;
                let radius = half_ext.x.max(half_ext.y).max(half_ext.z).max(c.radius * 0.5);
                let growth = smoothstep(0.0, 1.2, c.age_sec);
                SmokeShadowSphere {
                    center_world,
                    radius,
                    density: (0.85 * growth * c.opacity).clamp(0.0, 1.0),
                    opacity: c.opacity,
                }
            })
            .collect()
    }

    /// Evaluates effective smoke density at a world-space point (accounting for HE blast holes and
    /// bullet tunnels). Used by `GroundFireSystem` to extinguish/dim fire inside smoke and by tests.
    #[must_use]
    pub fn density_at_world(&self, pos_world: Vec3) -> f32 {
        let mut total = 0.0_f32;
        for cloud in &self.active_clouds {
            if pos_world.x < cloud.aabb_min.x
                || pos_world.y < cloud.aabb_min.y
                || pos_world.z < cloud.aabb_min.z
                || pos_world.x > cloud.aabb_max.x
                || pos_world.y > cloud.aabb_max.y
                || pos_world.z > cloud.aabb_max.z
            {
                continue;
            }
            let rel = pos_world - cloud.origin_world;
            // Renderer Y-up -> Source Z-up.
            let sx = rel.x / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            let sy = -rel.z / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            let sz = rel.y / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            if sx < 0.0
                || sy < 0.0
                || sz < 0.0
                || sx >= SMOKE_GRID_EDGE as f32
                || sy >= SMOKE_GRID_EDGE as f32
                || sz >= SMOKE_GRID_EDGE as f32
            {
                continue;
            }
            let idx = (sx as usize)
                + SMOKE_GRID_EDGE * ((sy as usize) + SMOKE_GRID_EDGE * (sz as usize));
            let base = f32::from(cloud.density_grid[idx]) / 255.0 * cloud.opacity;
            total = total.max(base);
        }
        if total <= 0.0 {
            return 0.0;
        }

        // Apply active HE blast holes and bullet ray tunnels.
        let mut keep = 1.0_f32;
        for hole in &self.blast_holes {
            let s = hole.carve_strength();
            if s <= 0.001 {
                continue;
            }
            let dist = (pos_world - hole.position_world).length();
            let cavity = 1.0 - smoothstep(hole.radius * 0.45, hole.radius * 1.05, dist);
            keep *= 1.0 - cavity * s;
        }
        for tun in &self.bullet_tunnels {
            let s = tun.carve_strength();
            if s <= 0.001 {
                continue;
            }
            let dist = dist_point_segment(pos_world, tun.start_world, tun.end_world);
            let cavity = 1.0 - smoothstep(tun.radius * 0.35, tun.radius * 1.15, dist);
            keep *= 1.0 - cavity * s;
        }
        (total * keep).clamp(0.0, 1.0)
    }

    /// Whether any volumetric smoke clouds are currently active.
    #[must_use]
    pub fn has_active_smoke(&self) -> bool {
        self.gpu_cloud_count > 0
    }

    /// Number of active smoke clouds currently uploaded.
    #[must_use]
    pub fn active_cloud_count(&self) -> usize {
        self.active_clouds.len()
    }

    /// Renders half-resolution volumetric raymarching (`smoke_ray.wgsl`) followed by full-res
    /// depth-aware bilateral resolve & composite (`smoke_resolve.wgsl`) onto `hdr_target_view`.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &SmokeRenderParams,
        scene_depth_view: &wgpu::TextureView,
        hdr_target_view: &wgpu::TextureView,
    ) {
        if self.gpu_cloud_count == 0 || params.full_width == 0 || params.full_height == 0 {
            return;
        }
        self.ensure_targets(device, params.full_width, params.full_height);
        let targets = self.targets.as_ref().expect("half-res targets initialized");

        self.frame_index = self.frame_index.wrapping_add(1);

        let mut blasts = [SmokeBlastHoleGpu::zeroed(); MAX_SMOKE_BLAST_HOLES];
        let mut blast_count = 0usize;
        for hole in &self.blast_holes {
            if blast_count >= MAX_SMOKE_BLAST_HOLES {
                break;
            }
            let carve = hole.carve_strength();
            if carve <= 0.001 {
                continue;
            }
            blasts[blast_count] = SmokeBlastHoleGpu {
                pos_radius: [
                    hole.position_world.x,
                    hole.position_world.y,
                    hole.position_world.z,
                    hole.radius,
                ],
                params: [carve, hole.glow_strength(), 0.85, hole.roof_cover],
            };
            blast_count += 1;
        }

        let mut bullets = [SmokeBulletTunnelGpu::zeroed(); MAX_SMOKE_BULLET_TUNNELS];
        let mut bullet_count = 0usize;
        for tun in &self.bullet_tunnels {
            if bullet_count >= MAX_SMOKE_BULLET_TUNNELS {
                break;
            }
            let carve = tun.carve_strength();
            if carve <= 0.001 {
                continue;
            }
            bullets[bullet_count] = SmokeBulletTunnelGpu {
                start_radius: [
                    tun.start_world.x,
                    tun.start_world.y,
                    tun.start_world.z,
                    tun.radius,
                ],
                end_strength: [tun.end_world.x, tun.end_world.y, tun.end_world.z, carve],
            };
            bullet_count += 1;
        }

        let frame_u = SmokeFrameUniforms {
            inv_view_proj: params.inv_view_proj.to_cols_array_2d(),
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
                targets.half_width as f32,
            ],
            ground_color: [
                params.ground_color.x,
                params.ground_color.y,
                params.ground_color.z,
                targets.half_height as f32,
            ],
            counts: [
                self.gpu_cloud_count,
                blast_count as u32,
                bullet_count as u32,
                self.frame_index,
            ],
            full_dims: [
                params.full_width as f32,
                params.full_height as f32,
                1.0 / params.full_width as f32,
                1.0 / params.full_height as f32,
            ],
        };
        let scene_u = SmokeSceneBuffer {
            clouds: self.gpu_clouds,
            blasts,
            bullets,
        };
        let resolve_u = ResolveUniforms {
            dims: [
                params.full_width as f32,
                params.full_height as f32,
                targets.half_width as f32,
                targets.half_height as f32,
            ],
            depth: [params.z_near, params.z_far, 0.0012, 1.0],
        };

        queue.write_buffer(&self.frame_uniform_buf, 0, bytemuck::bytes_of(&frame_u));
        queue.write_buffer(&self.scene_uniform_buf, 0, bytemuck::bytes_of(&scene_u));
        queue.write_buffer(&self.resolve_uniform_buf, 0, bytemuck::bytes_of(&resolve_u));

        let ray_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smoke-ray-bg"),
            layout: &self.ray_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.frame_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.scene_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.noise_3d_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.blue_noise_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(scene_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&self.linear_repeat),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&self.light_atlas_view),
                },
            ],
        });

        let resolve_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smoke-resolve-bg"),
            layout: &self.resolve_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.resolve_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&targets.color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&targets.moments_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(scene_depth_view),
                },
            ],
        });

        // Pass 1: Half-resolution volumetric raymarch.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke-raymarch-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.moments_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.ray_pipeline);
            pass.set_bind_group(0, &ray_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Pass 2: Full-resolution depth-aware bilateral resolve & premultiplied HDR composite.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke-resolve-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hdr_target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.resolve_pipeline);
            pass.set_bind_group(0, &resolve_bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, full_w: u32, full_h: u32) {
        if let Some(t) = &self.targets
            && t.full_width == full_w
            && t.full_height == full_h
        {
            return;
        }
        let half_w = full_w.div_ceil(2).max(1);
        let half_h = full_h.div_ceil(2).max(1);

        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-half-color"),
            size: wgpu::Extent3d {
                width: half_w,
                height: half_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let moments_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-half-moments"),
            size: wgpu::Extent3d {
                width: half_w,
                height: half_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let moments_view = moments_tex.create_view(&wgpu::TextureViewDescriptor::default());

        self.targets = Some(HalfResTargets {
            full_width: full_w,
            full_height: full_h,
            half_width: half_w,
            half_height: half_h,
            _color_tex: color_tex,
            color_view,
            _moments_tex: moments_tex,
            moments_view,
        });
    }
}

/// Generates a CS2-style billowing 32³ procedural flood-fill smoke volume (`(core, expanded)`)
/// when demo `smoke_field` voxel cells are unavailable.
#[must_use]
pub fn generate_procedural_smoke_voxels(
    seed: u64,
    radius: f32,
    age_sec: f32,
) -> (Vec<SmokeVoxelRun>, Vec<SmokeVoxelRun>) {
    let bloom = smoothstep(0.0, 1.15, age_sec).max(0.18);
    let r = (radius.clamp(48.0, 220.0) * bloom).max(24.0);
    let r_z = r * 0.78;
    let phase = ((seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as f32) * 1e-6;

    let mut core = Vec::new();
    let mut expanded = Vec::new();
    let half = SMOKE_GRID_EDGE as f32 * 0.5;

    for z in 0..SMOKE_GRID_EDGE {
        // CS2 smoke rests slightly above its ground detonation point (z offset ~ +28 Source units).
        let sz = (z as f32 + 0.5 - half) * SMOKE_CELL_SIZE - r_z * 0.28;
        if sz < -r_z * 0.85 || sz > r_z * 1.18 {
            continue;
        }
        for y in 0..SMOKE_GRID_EDGE {
            let sy = (y as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
            if sy.abs() > r * 1.25 {
                continue;
            }
            for x in 0..SMOKE_GRID_EDGE {
                let sx = (x as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
                if sx.abs() > r * 1.25 {
                    continue;
                }
                let nx = sx / r;
                let ny = sy / r;
                let nz = sz / r_z;
                // Deterministic multi-lobe CS2 billowing shape.
                let lobe = 0.14
                    * ((nx * 2.4 + phase).sin() * (ny * 2.1 - phase * 0.7).cos()
                        + (nz * 2.7 + phase * 1.3).sin() * 0.65);
                let dist = (nx * nx + ny * ny + nz * nz).sqrt() - lobe;
                if dist > 1.12 {
                    continue;
                }
                let idx = (x + SMOKE_GRID_EDGE * (y + SMOKE_GRID_EDGE * z)) as u16;
                let exp_d = ((1.0 - smoothstep(0.55, 1.12, dist)) * 255.0).round() as u8;
                if exp_d > 0 {
                    push_run(&mut expanded, idx, exp_d);
                }
                let core_d = ((1.0 - smoothstep(0.32, 0.86, dist)) * 255.0).round() as u8;
                if core_d > 0 {
                    push_run(&mut core, idx, core_d);
                }
            }
        }
    }
    (core, expanded)
}

/// Smooth CS2 smoke bloom-in (`0..0.45s`) and dissipation fade-out (`duration - 2.2s .. duration`).
#[must_use]
pub fn smoke_lifecycle_opacity(age_sec: f32, duration_sec: f32) -> f32 {
    if age_sec < 0.0 || duration_sec <= 0.0 || age_sec >= duration_sec {
        return 0.0;
    }
    let fade_in = smoothstep(0.0, 0.45, age_sec);
    let fade_start = (duration_sec - 2.2).max(0.5);
    let fade_out = 1.0 - smoothstep(fade_start, duration_sec, age_sec);
    (fade_in * fade_out).clamp(0.0, 1.0)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn dist_point_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared().max(1e-6);
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Evaluates overhead solid roof clearance and cover factor (`[0, 1]`) for an HE grenade blast
/// at `position_world` matching `968dc392:smokeBlast.ts:402-404` & `mapRoof.ts::roofClearance`.
///
/// Returns `(clearance_units, cover)` where `cover = 1.0 - smoothstep(150.0, 280.0, clearance)`.
#[must_use]
pub fn eval_he_roof_clearance(bvh: Option<&WorldCollisionBvh>, position_world: Vec3) -> (f32, f32) {
    let Some(bvh) = bvh else {
        return (SMOKE_BLAST_ROOF_REACH, 0.0);
    };
    let clearance = bvh
        .raycast(
            position_world + Vec3::Y * 0.5,
            Vec3::Y,
            SMOKE_BLAST_ROOF_REACH,
        )
        .map_or(SMOKE_BLAST_ROOF_REACH, |hit| {
            (hit.t + 0.5).clamp(0.0, SMOKE_BLAST_ROOF_REACH)
        });
    let cover = 1.0 - smoothstep(SMOKE_BLAST_ROOF_CLEARANCE_MIN, SMOKE_BLAST_ROOF_REACH, clearance);
    (clearance, cover)
}

/// Converts a finite `f32` to IEEE-754 binary16 (`f16`) bits for RGBA16F GPU light probe upload.
#[must_use]
pub fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;

    if exp == 0xFF {
        return sign | 0x7C00 | u16::from(mant != 0);
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 31 {
        return sign | 0x7C00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - half_exp);
        return sign | ((m + 0x0000_1000) >> 13) as u16;
    }
    let rounded = mant + 0x0000_1000;
    if (rounded & 0x0080_0000) != 0 {
        let next_exp = half_exp + 1;
        if next_exp >= 31 {
            return sign | 0x7C00;
        }
        return sign | ((next_exp as u16) << 10);
    }
    sign | ((half_exp as u16) << 10) | ((rounded >> 13) as u16)
}

/// Converts IEEE-754 binary16 (`f16`) bits back to `f32`.
#[must_use]
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let exp = u32::from((h >> 10) & 0x1F);
    let mant = u32::from(h & 0x03FF);
    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign);
        }
        let mut m = mant;
        let mut e = 127 - 14;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03FF;
        return f32::from_bits(sign | (e << 23) | (m << 13));
    }
    if exp == 31 {
        return f32::from_bits(sign | 0x7F80_0000 | (mant << 13));
    }
    f32::from_bits(sign | ((exp + 127 - 15) << 23) | (mant << 13))
}

#[derive(Clone, Copy)]
struct ProbeAxis {
    origin: f64,
    dx: f64,
    dy: f64,
    dz: f64,
    extent: f64,
}

struct ProjectedProbeBox<'a> {
    probe: &'a NativeProbeVolume,
    axes: [ProbeAxis; 3],
}

#[inline]
fn probe_box_distance_sq(u: f64, v: f64, w: f64, axes: &[ProbeAxis; 3]) -> f64 {
    let dx = (-u).max(u - 1.0).max(0.0) * axes[0].extent;
    let dy = (-v).max(v - 1.0).max(0.0) * axes[1].extent;
    let dz = (-w).max(w - 1.0).max(0.0) * axes[2].extent;
    dx * dx + dy * dy + dz * dz
}

struct SmokeCellDirections {
    weights: Vec<[f32; 3]>,
    faces: Vec<[usize; 3]>,
}

fn smoke_cell_directions() -> &'static SmokeCellDirections {
    static DIRS: OnceLock<SmokeCellDirections> = OnceLock::new();
    DIRS.get_or_init(|| {
        let total = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
        let half_edge = (SMOKE_GRID_EDGE as f32 - 1.0) * 0.5;
        let mut weights = Vec::with_capacity(total);
        let mut faces = Vec::with_capacity(total);
        for cell in 0..total {
            let x = (cell % SMOKE_GRID_EDGE) as f32 - half_edge;
            let y = ((cell / SMOKE_GRID_EDGE) % SMOKE_GRID_EDGE) as f32 - half_edge;
            let z = (cell / (SMOKE_GRID_EDGE * SMOKE_GRID_EDGE)) as f32 - half_edge;
            let len_sq = x * x + y * y + z * z;
            weights.push([x * x / len_sq, y * y / len_sq, z * z / len_sq]);
            faces.push([
                if x < 0.0 { 3 } else { 0 },
                if y < 0.0 { 4 } else { 1 },
                if z < 0.0 { 5 } else { 2 },
            ]);
        }
        SmokeCellDirections { weights, faces }
    })
}

fn sample_probe_cell(
    pbox: &ProjectedProbeBox<'_>,
    u: f64,
    v: f64,
    w: f64,
    cell: usize,
    dirs: &SmokeCellDirections,
    target: &mut [u16],
) {
    let probe = pbox.probe;
    let [nx_u32, ny_u32, nz_u32] = probe.dimensions;
    if nx_u32 == 0 || ny_u32 == 0 || nz_u32 == 0 {
        let out = cell * 4;
        target[out..out + 4].fill(HALF_FLOAT_ONE);
        return;
    }
    let nx = nx_u32 as usize;
    let ny = ny_u32 as usize;
    let nz = nz_u32 as usize;
    let tx = (u * nx as f64 - 0.5).clamp(0.0, (nx - 1) as f64);
    let ty = (v * ny as f64 - 0.5).clamp(0.0, (ny - 1) as f64);
    let tz = (w * nz as f64 - 0.5).clamp(0.0, (nz - 1) as f64);
    let x0 = tx.floor() as usize;
    let y0 = ty.floor() as usize;
    let z0 = tz.floor() as usize;
    let base = x0 + nx * (y0 + ny * z0);
    let dx = (x0 + 1).min(nx - 1) - x0;
    let dy = ((y0 + 1).min(ny - 1) - y0) * nx;
    let dz = ((z0 + 1).min(nz - 1) - z0) * nx * ny;
    let fx = (tx - x0 as f64) as f32;
    let fy = (ty - y0 as f64) as f32;
    let fz = (tz - z0 as f64) as f32;

    let [face_x, face_y, face_z] = dirs.faces[cell];
    let [weight_x, weight_y, weight_z] = dirs.weights[cell];
    let irr = &probe.irradiance_rgb9e5;
    let sun = &probe.sun;

    let mut irr_r = 0.0f32;
    let mut irr_g = 0.0f32;
    let mut irr_b = 0.0f32;
    let mut visibility = 0.0f32;

    for corner in 0..8usize {
        let weight = (if corner & 1 != 0 { fx } else { 1.0 - fx })
            * (if corner & 2 != 0 { fy } else { 1.0 - fy })
            * (if corner & 4 != 0 { fz } else { 1.0 - fz });
        if weight == 0.0 {
            continue;
        }
        let index = base
            + if corner & 1 != 0 { dx } else { 0 }
            + if corner & 2 != 0 { dy } else { 0 }
            + if corner & 4 != 0 { dz } else { 0 };
        if sun.len() > 1 && index < sun.len() {
            visibility += weight * f32::from(sun[index]);
        }
        let base_word = index * 6;
        if base_word + 5 < irr.len() {
            let wx = irr[base_word + face_x];
            let wy = irr[base_word + face_y];
            let wz = irr[base_word + face_z];
            let kx = 2.0f32.powi(((wx >> 27) as i32) - 24) * weight_x * weight;
            let ky = 2.0f32.powi(((wy >> 27) as i32) - 24) * weight_y * weight;
            let kz = 2.0f32.powi(((wz >> 27) as i32) - 24) * weight_z * weight;
            irr_r += (wx & 0x1ff) as f32 * kx
                + (wy & 0x1ff) as f32 * ky
                + (wz & 0x1ff) as f32 * kz;
            irr_g += ((wx >> 9) & 0x1ff) as f32 * kx
                + ((wy >> 9) & 0x1ff) as f32 * ky
                + ((wz >> 9) & 0x1ff) as f32 * kz;
            irr_b += ((wx >> 18) & 0x1ff) as f32 * kx
                + ((wy >> 18) & 0x1ff) as f32 * ky
                + ((wz >> 18) & 0x1ff) as f32 * kz;
        }
    }

    let sun_vis = if sun.len() == 1 {
        f32::from(sun[0]) / 255.0
    } else if sun.is_empty() {
        1.0
    } else {
        visibility / 255.0
    };
    let out = cell * 4;
    target[out] = f32_to_f16(irr_r);
    target[out + 1] = f32_to_f16(irr_g);
    target[out + 2] = f32_to_f16(irr_b);
    target[out + 3] = f32_to_f16(sun_vis.clamp(0.0, 1.0));
}

/// Bakes a 32³ RGBA16F per-voxel irradiance + sun visibility field from the map's 6-face light
/// probe volumes around `center_source`, matching `968dc392:smokeLightProbe.ts::bakeSmokeLight`.
pub fn bake_smoke_light(
    probes: &[NativeProbeVolume],
    center_source: [f32; 3],
    target_rgba16f: &mut [u16],
) {
    let required = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4;
    debug_assert!(target_rgba16f.len() >= required);
    if probes.is_empty() {
        target_rgba16f[..required].fill(HALF_FLOAT_ONE);
        return;
    }

    let half = (SMOKE_GRID_EDGE as f64 - 1.0) * 0.5;
    let cell = f64::from(SMOKE_CELL_SIZE);
    let boxes: Vec<ProjectedProbeBox<'_>> = probes
        .iter()
        .map(|probe| {
            let mut axes = [ProbeAxis {
                origin: 0.0,
                dx: 0.0,
                dy: 0.0,
                dz: 0.0,
                extent: 1.0,
            }; 3];
            for (i, axis_out) in axes.iter_mut().enumerate() {
                let row = probe.rows[i];
                let extent =
                    (f64::from(probe.maxs[i]) - f64::from(probe.mins[i])) * f64::from(probe.scales[i]);
                let extent = extent.max(1e-4);
                let mid = (f64::from(row[0]) * (f64::from(center_source[0]) - f64::from(probe.origin[0]))
                    + f64::from(row[1]) * (f64::from(center_source[1]) - f64::from(probe.origin[1]))
                    + f64::from(row[2]) * (f64::from(center_source[2]) - f64::from(probe.origin[2]))
                    - f64::from(probe.mins[i]) * f64::from(probe.scales[i]))
                    / extent;
                let dx = f64::from(row[0]) * cell / extent;
                let dy = f64::from(row[1]) * cell / extent;
                let dz = f64::from(row[2]) * cell / extent;
                *axis_out = ProbeAxis {
                    origin: mid - half * (dx + dy + dz),
                    dx,
                    dy,
                    dz,
                    extent,
                };
            }
            ProjectedProbeBox { probe, axes }
        })
        .collect();

    let dirs = smoke_cell_directions();
    let tile = 8usize;
    let radius = (tile as f64 - 1.0) * 0.5;
    let diameter = 2.0 * 3.0f64.sqrt() * radius * cell;
    let mut distances = vec![0.0f64; boxes.len()];
    let mut candidates: Vec<&ProjectedProbeBox<'_>> = Vec::with_capacity(boxes.len());

    for z in (0..SMOKE_GRID_EDGE).step_by(tile) {
        for y in (0..SMOKE_GRID_EDGE).step_by(tile) {
            for x in (0..SMOKE_GRID_EDGE).step_by(tile) {
                let mut nearest = f64::INFINITY;
                let mut covering: Option<usize> = None;
                for (i, pbox) in boxes.iter().enumerate() {
                    let axes = &pbox.axes;
                    let lx = axes[0].origin
                        + (x as f64 + radius) * axes[0].dx
                        + (y as f64 + radius) * axes[0].dy
                        + (z as f64 + radius) * axes[0].dz;
                    let ly = axes[1].origin
                        + (x as f64 + radius) * axes[1].dx
                        + (y as f64 + radius) * axes[1].dy
                        + (z as f64 + radius) * axes[1].dz;
                    let lz = axes[2].origin
                        + (x as f64 + radius) * axes[2].dx
                        + (y as f64 + radius) * axes[2].dy
                        + (z as f64 + radius) * axes[2].dz;
                    let distance = probe_box_distance_sq(lx, ly, lz, axes).sqrt();
                    distances[i] = distance;
                    nearest = nearest.min(distance);

                    let local = [lx, ly, lz];
                    let fully_covered = (0..3).all(|axis| {
                        let a = axes[axis];
                        let reach = radius * (a.dx.abs() + a.dy.abs() + a.dz.abs());
                        local[axis] - reach >= 0.0 && local[axis] + reach <= 1.0
                    });
                    if fully_covered {
                        covering = Some(i);
                        break;
                    }
                }

                candidates.clear();
                if let Some(cov) = covering {
                    for i in 0..=cov {
                        if distances[i] <= diameter * 0.5 {
                            candidates.push(&boxes[i]);
                        }
                    }
                } else {
                    for (i, pbox) in boxes.iter().enumerate() {
                        if distances[i] <= nearest + diameter {
                            candidates.push(pbox);
                        }
                    }
                }
                if candidates.is_empty() {
                    candidates.push(&boxes[0]);
                }

                let single = (candidates.len() == 1).then_some(candidates[0]);
                for iz in z..(z + tile) {
                    for iy in y..(y + tile) {
                        let row = SMOKE_GRID_EDGE * (iy + SMOKE_GRID_EDGE * iz);
                        if let Some(pbox) = single {
                            let [ax0, ax1, ax2] = pbox.axes;
                            let mut cu =
                                ax0.origin + x as f64 * ax0.dx + iy as f64 * ax0.dy + iz as f64 * ax0.dz;
                            let mut cv =
                                ax1.origin + x as f64 * ax1.dx + iy as f64 * ax1.dy + iz as f64 * ax1.dz;
                            let mut cw =
                                ax2.origin + x as f64 * ax2.dx + iy as f64 * ax2.dy + iz as f64 * ax2.dz;
                            for ix in x..(x + tile) {
                                sample_probe_cell(pbox, cu, cv, cw, row + ix, dirs, target_rgba16f);
                                cu += ax0.dx;
                                cv += ax1.dx;
                                cw += ax2.dx;
                            }
                            continue;
                        }
                        for ix in x..(x + tile) {
                            let mut best = f64::INFINITY;
                            let mut selected = candidates[0];
                            let mut sel_u = 0.0;
                            let mut sel_v = 0.0;
                            let mut sel_w = 0.0;
                            for &pbox in &candidates {
                                let [ax0, ax1, ax2] = pbox.axes;
                                let cu = ax0.origin
                                    + ix as f64 * ax0.dx
                                    + iy as f64 * ax0.dy
                                    + iz as f64 * ax0.dz;
                                let cv = ax1.origin
                                    + ix as f64 * ax1.dx
                                    + iy as f64 * ax1.dy
                                    + iz as f64 * ax1.dz;
                                let cw = ax2.origin
                                    + ix as f64 * ax2.dx
                                    + iy as f64 * ax2.dy
                                    + iz as f64 * ax2.dz;
                                let dist_sq = probe_box_distance_sq(cu, cv, cw, &pbox.axes);
                                if dist_sq < best {
                                    best = dist_sq;
                                    selected = pbox;
                                    sel_u = cu;
                                    sel_v = cv;
                                    sel_w = cw;
                                    if dist_sq == 0.0 {
                                        break;
                                    }
                                }
                            }
                            sample_probe_cell(
                                selected,
                                sel_u,
                                sel_v,
                                sel_w,
                                row + ix,
                                dirs,
                                target_rgba16f,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn bake_smoke_light_from_grid(
    grid: &vibe_cs_source_assets::NativeActorLightingGrid,
    center_source: [f32; 3],
    target_rgba16f: &mut [u16],
) {
    let [nx, ny, nz] = grid.dimensions;
    if nx == 0 || ny == 0 || nz == 0 || grid.step <= 1e-4 {
        target_rgba16f.fill(HALF_FLOAT_ONE);
        return;
    }
    let half = (SMOKE_GRID_EDGE as f32 - 1.0) * 0.5;
    for z in 0..SMOKE_GRID_EDGE {
        let sz = center_source[2] + (z as f32 - half) * SMOKE_CELL_SIZE;
        let gz = ((sz - grid.origin[2]) / grid.step).clamp(0.0, (nz - 1) as f32).round() as usize;
        for y in 0..SMOKE_GRID_EDGE {
            let sy = center_source[1] + (y as f32 - half) * SMOKE_CELL_SIZE;
            let gy =
                ((sy - grid.origin[1]) / grid.step).clamp(0.0, (ny - 1) as f32).round() as usize;
            for x in 0..SMOKE_GRID_EDGE {
                let sx = center_source[0] + (x as f32 - half) * SMOKE_CELL_SIZE;
                let gx = ((sx - grid.origin[0]) / grid.step)
                    .clamp(0.0, (nx - 1) as f32)
                    .round() as usize;
                let gidx = gx + nx as usize * (gy + ny as usize * gz);
                let px = grid.data.get(gidx).copied().unwrap_or([128, 128, 128, 255]);
                let r = (f32::from(px[0]) / 255.0).powi(2) * 4.0;
                let g = (f32::from(px[1]) / 255.0).powi(2) * 4.0;
                let b = (f32::from(px[2]) / 255.0).powi(2) * 4.0;
                let a = f32::from(px[3]) / 255.0;
                let out = (x + SMOKE_GRID_EDGE * (y + SMOKE_GRID_EDGE * z)) * 4;
                target_rgba16f[out] = f32_to_f16(r);
                target_rgba16f[out + 1] = f32_to_f16(g);
                target_rgba16f[out + 2] = f32_to_f16(b);
                target_rgba16f[out + 3] = f32_to_f16(a);
            }
        }
    }
}

/// Process-cached `128³` tileable 3D turbulence noise and `256²` blue-noise dither fallback
/// matching CS2 native texture dimensions (Part A P2).
fn cached_procedural_smoke_noise() -> &'static (NativeNoiseVolume3d, NativeNoiseTexture2d) {
    static CACHE: OnceLock<(NativeNoiseVolume3d, NativeNoiseTexture2d)> = OnceLock::new();
    CACHE.get_or_init(|| {
        let noise_3d = generate_fast_procedural_smoke_noise_128();
        let blue_noise = generate_fast_procedural_blue_noise_256();
        (noise_3d, blue_noise)
    })
}

fn generate_fast_procedural_smoke_noise_128() -> NativeNoiseVolume3d {
    const EDGE: usize = 128;
    let inv = 1.0 / EDGE as f32;
    let mut data = vec![0u8; EDGE * EDGE * EDGE * 2];
    data.par_chunks_mut(EDGE * EDGE * 2)
        .enumerate()
        .for_each(|(z, slice)| {
            let w = (z as f32 + 0.5) * inv;
            for y in 0..EDGE {
                let v = (y as f32 + 0.5) * inv;
                let row_off = y * EDGE * 2;
                for x in 0..EDGE {
                    let u = (x as f32 + 0.5) * inv;
                    let low = tileable_value_noise_3d(u, v, w, 4, 0x1A2B_3C4D);
                    let mid = tileable_value_noise_3d(u, v, w, 8, 0x5E6F_7081);
                    let hi = tileable_value_noise_3d(u, v, w, 16, 0x92A3_B4C5);
                    let fine = tileable_value_noise_3d(u, v, w, 32, 0xD6E7_F809);
                    let shape = (low * 0.52 + mid * 0.32 + hi * 0.16).clamp(0.0, 1.0);
                    let detail = (mid * 0.45 + hi * 0.35 + fine * 0.20).clamp(0.0, 1.0);
                    slice[row_off + x * 2] = (shape * 255.0).round() as u8;
                    slice[row_off + x * 2 + 1] = (detail * 255.0).round() as u8;
                }
            }
        });
    NativeNoiseVolume3d {
        dims: [EDGE as u32, EDGE as u32, EDGE as u32],
        data,
    }
}

fn generate_fast_procedural_blue_noise_256() -> NativeNoiseTexture2d {
    // Expand a true toroidal Void-and-Cluster 64² blue-noise tile to 256² with golden-ratio
    // per-tile phase offsets so it stays <5ms while providing full 256² blue-noise dithering.
    const TILE: usize = 64;
    const EDGE: usize = 256;
    let base = generate_procedural_blue_noise_2d(TILE as u32);
    let mut data = vec![0u8; EDGE * EDGE];
    for y in 0..EDGE {
        let ty = y / TILE;
        let ly = y % TILE;
        for x in 0..EDGE {
            let tx = x / TILE;
            let lx = x % TILE;
            let base_val = f32::from(base.data[ly * TILE + lx]) / 255.0;
            let shift = ((tx * 7 + ty * 13) as f32 * 0.618_034).fract();
            let v = (base_val + shift).fract();
            data[y * EDGE + x] = (v * 255.0).round() as u8;
        }
    }
    NativeNoiseTexture2d {
        dims: [EDGE as u32, EDGE as u32],
        data,
    }
}

#[inline]
fn hash_lattice_3d(x: u32, y: u32, z: u32, seed: u32) -> f32 {
    let mut h = x
        .wrapping_mul(0x27D4_EB2D)
        ^ y.wrapping_mul(0x1656_67B1)
        ^ z.wrapping_mul(0x9E37_79B9)
        ^ seed;
    h ^= h >> 15;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[inline]
fn tileable_value_noise_3d(u: f32, v: f32, w: f32, freq: u32, seed: u32) -> f32 {
    let f = freq as f32;
    let px = u * f;
    let py = v * f;
    let pz = w * f;
    let x0 = (px.floor() as u32) % freq;
    let y0 = (py.floor() as u32) % freq;
    let z0 = (pz.floor() as u32) % freq;
    let x1 = (x0 + 1) % freq;
    let y1 = (y0 + 1) % freq;
    let z1 = (z0 + 1) % freq;
    let fx = px.fract();
    let fy = py.fract();
    let fz = pz.fract();
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let sz = fz * fz * (3.0 - 2.0 * fz);

    let c000 = hash_lattice_3d(x0, y0, z0, seed);
    let c100 = hash_lattice_3d(x1, y0, z0, seed);
    let c010 = hash_lattice_3d(x0, y1, z0, seed);
    let c110 = hash_lattice_3d(x1, y1, z0, seed);
    let c001 = hash_lattice_3d(x0, y0, z1, seed);
    let c101 = hash_lattice_3d(x1, y0, z1, seed);
    let c011 = hash_lattice_3d(x0, y1, z1, seed);
    let c111 = hash_lattice_3d(x1, y1, z1, seed);

    let c00 = c000 + (c100 - c000) * sx;
    let c10 = c010 + (c110 - c010) * sx;
    let c01 = c001 + (c101 - c001) * sx;
    let c11 = c011 + (c111 - c011) * sx;
    let c0 = c00 + (c10 - c00) * sy;
    let c1 = c01 + (c11 - c01) * sy;
    c0 + (c1 - c0) * sz
}

fn upload_noise_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    vol: &NativeNoiseVolume3d,
) -> (wgpu::Texture, wgpu::TextureView, [u32; 3]) {
    let [w, h, d] = vol.dims;
    let (w, h, d, bytes) = if w > 0 && h > 0 && d > 0 && vol.data.len() == (w * h * d * 2) as usize
    {
        (w, h, d, vol.data.as_slice())
    } else {
        (1, 1, 1, [128u8, 128u8].as_slice())
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-noise-3d"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rg8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 2),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    });
    (tex, view, [w, h, d])
}

fn upload_blue_noise_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bn: &NativeNoiseTexture2d,
) -> (wgpu::Texture, wgpu::TextureView, [u32; 2]) {
    let [w, h] = bn.dims;
    let (w, h, bytes) = if w > 0 && h > 0 && bn.data.len() == (w * h) as usize {
        (w, h, bn.data.as_slice())
    } else {
        (1, 1, [128u8].as_slice())
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke-blue-noise-2d"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view, [w, h])
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn tex_3d_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        count: None,
    }
}

fn tex_2d_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipelines::DEPTH_FORMAT;

    #[test]
    fn smoke_shaders_compile_and_render_voxel_cloud_with_he_and_bullet_holes() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

        // 1) Upload a procedural CT smoke cloud and verify density & shadow sphere export.
        let cloud = SmokeCloudInput::procedural(42, [100.0, 200.0, 50.0], 3.0, SmokeTeam::Ct);
        sys.update_clouds(&gpu.queue, &[cloud]);
        assert_eq!(sys.active_cloud_count(), 1);

        let spheres = sys.active_shadow_spheres();
        assert_eq!(spheres.len(), 1);
        assert!(spheres[0].radius > 60.0);
        assert!(spheres[0].density > 0.5);

        let center_world = source_to_world([100.0, 200.0, 75.0]);
        let before = sys.density_at_world(center_world);
        assert!(before > 0.5, "expected dense smoke core, got {before}");

        // 2) Carve an HE blast hole through the center and verify density drops then re-closes.
        sys.add_he_blast_hole(center_world, 120.0, 0.85);
        sys.step_holes(0.10);
        let carved_he = sys.density_at_world(center_world);
        assert!(
            carved_he < before * 0.2,
            "HE blast should carve smoke core: before={before} carved={carved_he}"
        );
        sys.step_holes(0.80);
        assert!(sys.blast_holes().is_empty(), "HE blast hole should re-close after 0.85s");
        assert!(sys.density_at_world(center_world) > 0.5);

        // 3) Carve a bullet ray tunnel and verify cylindrical hole & ~0.42s re-close.
        let ray_start = center_world - Vec3::X * 200.0;
        let ray_end = center_world + Vec3::X * 200.0;
        sys.add_bullet_tunnel(ray_start, ray_end, 20.0, 0.42);
        sys.step_holes(0.05);
        let carved_bullet = sys.density_at_world(center_world);
        assert!(
            carved_bullet < before * 0.2,
            "bullet tunnel should carve smoke along ray: before={before} carved={carved_bullet}"
        );
        // Point far off the bullet line remains dense.
        let off_ray = center_world + Vec3::Z * 60.0;
        assert!(sys.density_at_world(off_ray) > 0.4);

        // 4) Execute full half-res raymarch + bilateral resolve pass on real Vulkan GPU!
        let (w, h) = (160u32, 90u32);
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-smoke-hdr"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-smoke-depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let eye = center_world + Vec3::new(0.0, 40.0, 320.0);
        let view = crate::camera::look_at_rh(eye, center_world, Vec3::Y);
        let proj = crate::camera::perspective_rh(60_f32.to_radians(), w as f32 / h as f32, 4.0, 8000.0);
        let inv_vp = (proj * view).inverse();

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("test-smoke-enc"),
            });
        // Clear depth to 1.0 (far plane) so smoke renders in front of sky.
        {
            let _clear = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear-depth"),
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
        }
        sys.render(
            &gpu.device,
            &gpu.queue,
            &mut enc,
            &SmokeRenderParams {
                inv_view_proj: inv_vp,
                eye_pos: eye,
                sun_dir: Vec3::new(0.4, 0.8, 0.4).normalize(),
                sun_color: Vec3::splat(2.0),
                sky_color: Vec3::new(0.4, 0.55, 0.8),
                ground_color: Vec3::new(0.2, 0.18, 0.16),
                z_near: 4.0,
                z_far: 8000.0,
                time_sec: 3.0,
                full_width: w,
                full_height: h,
            },
            &depth_view,
            &hdr_view,
        );
        gpu.queue.submit(Some(enc.finish()));
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    }

    #[test]
    fn decodes_demo_smoke_field_wire_runs() {
        // Core run at index 100 (len 2, densities 200, 200) + edge run at index 102 (high bit set, len 1, density 90).
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&100u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&[200, 200]);
        bytes.extend_from_slice(&(0x0066_u16 | 0x8000).to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.push(90);

        let (core, expanded) = decode_smoke_field_cells(&bytes);
        assert_eq!(core.len(), 1);
        assert_eq!(core[0], SmokeVoxelRun { start: 100, length: 2, density: 200 });
        assert_eq!(expanded.len(), 2);
        assert_eq!(expanded[1], SmokeVoxelRun { start: 102, length: 1, density: 90 });
    }

    fn pack_rgb9e5(r: f32, g: f32, b: f32) -> u32 {
        let max_c = r.max(g).max(b).max(1e-7);
        let exp = (max_c.log2().floor() as i32 + 16).clamp(0, 31);
        let scale = 2.0f32.powi(exp - 24);
        let rm = ((r / scale).round() as u32).min(511);
        let gm = ((g / scale).round() as u32).min(511);
        let bm = ((b / scale).round() as u32).min(511);
        ((exp as u32) << 27) | (bm << 18) | (gm << 9) | rm
    }

    #[test]
    fn smoke_probe_bake_roof_clearance_and_128_procedural_noise() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let mut sys = VolumetricSmokeSystem::new_procedural(&gpu);

        // Verify Part A P2: procedural noise fallback bumped to 128^3 / 256^2.
        assert_eq!(sys.noise_3d_dims(), [128, 128, 128]);
        assert_eq!(sys.blue_noise_dims(), [256, 256]);

        // Verify 6-face light probe bake (`bake_smoke_light`) decodes RGB9E5 irradiance + sun vis.
        let warm_sun = pack_rgb9e5(0.8, 0.5, 0.25);
        let cool_shade = pack_rgb9e5(0.1, 0.2, 0.4);
        let probe = NativeProbeVolume {
            origin: [0.0, 0.0, 0.0],
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            scales: [1.0, 1.0, 1.0],
            mins: [-512.0, -512.0, -512.0],
            maxs: [512.0, 512.0, 512.0],
            dimensions: [2, 2, 2],
            irradiance_rgb9e5: (0..8)
                .flat_map(|_| [warm_sun, warm_sun, warm_sun, cool_shade, cool_shade, cool_shade])
                .collect(),
            sun_dimensions: [1, 1, 1],
            sun: vec![128],
        };
        let mut baked = vec![0u16; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4];
        bake_smoke_light(std::slice::from_ref(&probe), [0.0, 0.0, 0.0], &mut baked);

        // +X/+Y/+Z corner cell (31,31,31) uses positive faces (warm_sun); (0,0,0) uses negative faces (cool_shade).
        let pos_cell = (31 + 32 * (31 + 32 * 31)) * 4;
        let neg_cell = 0;
        let pos_r = f16_to_f32(baked[pos_cell]);
        let pos_b = f16_to_f32(baked[pos_cell + 2]);
        let pos_sun = f16_to_f32(baked[pos_cell + 3]);
        let neg_r = f16_to_f32(baked[neg_cell]);
        let neg_b = f16_to_f32(baked[neg_cell + 2]);
        assert!(pos_r > pos_b * 2.0, "positive corner should be warm: r={pos_r} b={pos_b}");
        assert!(neg_b > neg_r * 2.0, "negative corner should be cool: r={neg_r} b={neg_b}");
        assert!((pos_sun - 128.0 / 255.0).abs() < 0.02, "sun visibility mismatch: {pos_sun}");

        // Upload probes to smoke system and verify snapshot + fire bloom slot exports.
        sys.set_actor_probes(Some(&NativeActorProbes {
            volumes: vec![probe],
            grid: None,
        }));
        sys.update_clouds(
            &gpu.queue,
            &[SmokeCloudInput::procedural(7, [0.0, 0.0, 20.0], 3.0, SmokeTeam::T)],
        );
        let snap = sys.voxel_grid_snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].density_grid.len(), SMOKE_GRID_EDGE.pow(3));
        assert_eq!(snap[0].core_grid.len(), SMOKE_GRID_EDGE.pow(3));
        let bloom_slots = sys.smoke_slots_for_fire_bloom();
        assert_eq!(bloom_slots.len(), 1);
        assert_eq!(bloom_slots[0].slot, 0);

        // Verify HE blast roof clearance (`mapRoof.ts::roofClearance` + `smokeBlast.ts:402-404`).
        let ceiling_bvh = WorldCollisionBvh::from_triangles(vec![
            crate::decals_gpu::CollisionTriangle::new(
                Vec3::new(-200.0, 100.0, -200.0),
                Vec3::new(200.0, 100.0, -200.0),
                Vec3::new(200.0, 100.0, 200.0),
                true,
                crate::decals_gpu::SurfaceMaterialKind::Concrete,
            ),
            crate::decals_gpu::CollisionTriangle::new(
                Vec3::new(-200.0, 100.0, -200.0),
                Vec3::new(200.0, 100.0, 200.0),
                Vec3::new(-200.0, 100.0, 200.0),
                true,
                crate::decals_gpu::SurfaceMaterialKind::Concrete,
            ),
        ]);
        let (open_clear, open_cover) = eval_he_roof_clearance(None, Vec3::ZERO);
        assert!((open_clear - SMOKE_BLAST_ROOF_REACH).abs() < 1e-3);
        assert_eq!(open_cover, 0.0);

        let (low_clear, low_cover) = eval_he_roof_clearance(Some(&ceiling_bvh), Vec3::ZERO);
        assert!((low_clear - 100.0).abs() < 1.0);
        assert!((low_cover - 1.0).abs() < 1e-4);

        let (mid_clear, mid_cover) =
            eval_he_roof_clearance(Some(&ceiling_bvh), Vec3::new(0.0, -115.0, 0.0));
        assert!((mid_clear - 215.0).abs() < 1.0);
        assert!(mid_cover > 0.3 && mid_cover < 0.7, "expected mid smoothstep cover, got {mid_cover}");

        sys.add_he_blast_hole_with_bvh(Vec3::ZERO, SMOKE_BLAST_OPEN_AIR_RADIUS, 3.85, Some(&ceiling_bvh));
        let hole = sys.blast_holes().last().expect("added covered HE blast");
        assert!((hole.radius - SMOKE_BLAST_COVERED_RADIUS).abs() < 1.0);
        assert!(hole.duration_sec < 2.1, "covered HE blast should refill faster: {}", hole.duration_sec);
    }
}
