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

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeNoiseTexture2d, NativeNoiseVolume3d, NativeUtilitySprites,
    generate_procedural_blue_noise_2d, generate_procedural_smoke_noise_3d,
};

use crate::{
    camera::source_to_world,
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
    origin_world: Vec3,
    aabb_min: Vec3,
    aabb_max: Vec3,
    radius: f32,
    opacity: f32,
    age_sec: f32,
    /// Flat 32³ current expanded density bytes for fast CPU queries (`density_at_world`).
    density_grid: Vec<u8>,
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
    _noise_3d_tex: wgpu::Texture,
    noise_3d_view: wgpu::TextureView,
    _blue_noise_tex: wgpu::Texture,
    blue_noise_view: wgpu::TextureView,
    linear_clamp: wgpu::Sampler,
    linear_repeat: wgpu::Sampler,

    targets: Option<HalfResTargets>,
    active_clouds: Vec<CpuCloudSlot>,
    blast_holes: Vec<SmokeBlastHole>,
    bullet_tunnels: Vec<SmokeBulletTunnel>,
    frame_index: u32,
    /// Reusable staging buffer for one padded `34×34×34×4` slot upload.
    slot_staging: Vec<u8>,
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

    /// Creates a new volumetric smoke system uploading CS2's 128³ Worley-Perlin noise and
    /// 256² blue-noise dither textures from `NativeUtilitySprites`.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites) -> Self {
        Self::from_noise(gpu, &sprites.smoke_noise_3d, &sprites.blue_noise)
    }

    /// Creates a volumetric smoke system backed by procedural noise textures (useful when no
    /// CS2 VPK installation is mounted or in headless tests).
    pub fn new_procedural(gpu: &GpuContext) -> Self {
        let noise_3d = generate_procedural_smoke_noise_3d(32);
        let blue_noise = generate_procedural_blue_noise_2d(64);
        Self::from_noise(gpu, &noise_3d, &blue_noise)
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

        let (noise_3d_tex, noise_3d_view) = upload_noise_3d(device, queue, noise_3d);
        let (blue_noise_tex, blue_noise_view) = upload_blue_noise_2d(device, queue, blue_noise);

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
            _noise_3d_tex: noise_3d_tex,
            noise_3d_view,
            _blue_noise_tex: blue_noise_tex,
            blue_noise_view,
            linear_clamp,
            linear_repeat,
            targets: None,
            active_clouds: Vec::new(),
            blast_holes: Vec::new(),
            bullet_tunnels: Vec::new(),
            frame_index: 0,
            slot_staging: vec![0u8; SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * SMOKE_SLOT_EDGE * 4],
            gpu_clouds: [SmokeCloudGpu::zeroed(); MAX_SMOKE_CLOUDS],
            gpu_cloud_count: 0,
        }
    }

    /// Adds a temporary HE blast cavity through volumetric smoke (re-closes over `duration_sec`,
    /// defaulting to `~0.85s` if `duration_sec <= 0.0`).
    pub fn add_he_blast_hole(&mut self, position_world: Vec3, radius: f32, duration_sec: f32) {
        if self.blast_holes.len() >= MAX_SMOKE_BLAST_HOLES {
            self.blast_holes.remove(0);
        }
        self.blast_holes.push(SmokeBlastHole {
            position_world,
            radius: radius.max(32.0),
            age_sec: 0.0,
            duration_sec: if duration_sec > 0.0 {
                duration_sec
            } else {
                DEFAULT_HE_RECLOSE_SEC
            },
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

    /// Uploads active smoke cloud 32³ voxel grids into the GPU 3D atlas and updates occupied AABBs.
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
            let (prev_core, prev_exp, curr_core, curr_exp, field_mix) =
                if let Some((cc, ce)) = &cloud.curr_voxels {
                    if let Some((pc, pe)) = &cloud.prev_voxels {
                        (
                            pc.as_slice(),
                            pe.as_slice(),
                            cc.as_slice(),
                            ce.as_slice(),
                            cloud.field_mix.clamp(0.0, 1.0),
                        )
                    } else {
                        (cc.as_slice(), ce.as_slice(), cc.as_slice(), ce.as_slice(), 1.0)
                    }
                } else {
                    // Procedural 32^3 flood-fill ellipsoid when demo `smoke_field` cells are absent.
                    let (core, expanded) =
                        generate_procedural_smoke_voxels(cloud.id, cloud.radius, cloud.age_sec);
                    let (aabb_min, aabb_max, density_grid) =
                        self.upload_slot(queue, slot, &core, &expanded, &core, &expanded);
                    let world_min = origin_world + aabb_min;
                    let world_max = origin_world + aabb_max;
                    let dye = cloud.custom_dye.unwrap_or_else(|| cloud.team.dye_rgb());
                    let dye_strength = 0.65 * smoothstep(0.0, 2.5, cloud.age_sec).max(0.25);
                    self.gpu_clouds[slot] = SmokeCloudGpu {
                        origin_slot: [origin_world.x, origin_world.y, origin_world.z, slot as f32],
                        aabb_min: [world_min.x, world_min.y, world_min.z, 1.0],
                        aabb_max: [world_max.x, world_max.y, world_max.z, opacity],
                        state: [cloud.age_sec, cloud.radius.max(32.0), 1.0, cloud.age_sec],
                        dye_color: [dye[0], dye[1], dye[2], dye_strength],
                    };
                    self.active_clouds.push(CpuCloudSlot {
                        origin_world,
                        aabb_min: world_min,
                        aabb_max: world_max,
                        radius: cloud.radius.max(32.0),
                        opacity,
                        age_sec: cloud.age_sec,
                        density_grid,
                    });
                    self.gpu_cloud_count = (slot + 1) as u32;
                    continue;
                };

            let (aabb_min, aabb_max, density_grid) =
                self.upload_slot(queue, slot, prev_core, prev_exp, curr_core, curr_exp);
            let world_min = origin_world + aabb_min;
            let world_max = origin_world + aabb_max;
            let dye = cloud.custom_dye.unwrap_or_else(|| cloud.team.dye_rgb());
            let dye_strength = 0.65 * smoothstep(0.0, 2.5, cloud.age_sec).max(0.25);

            self.gpu_clouds[slot] = SmokeCloudGpu {
                origin_slot: [origin_world.x, origin_world.y, origin_world.z, slot as f32],
                aabb_min: [world_min.x, world_min.y, world_min.z, field_mix],
                aabb_max: [world_max.x, world_max.y, world_max.z, opacity],
                state: [cloud.age_sec, cloud.radius.max(32.0), 1.0, cloud.age_sec],
                dye_color: [dye[0], dye[1], dye[2], dye_strength],
            };
            self.active_clouds.push(CpuCloudSlot {
                origin_world,
                aabb_min: world_min,
                aabb_max: world_max,
                radius: cloud.radius.max(32.0),
                opacity,
                age_sec: cloud.age_sec,
                density_grid,
            });
            self.gpu_cloud_count = (slot + 1) as u32;
        }
    }

    fn upload_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: usize,
        prev_core: &[SmokeVoxelRun],
        prev_exp: &[SmokeVoxelRun],
        curr_core: &[SmokeVoxelRun],
        curr_exp: &[SmokeVoxelRun],
    ) -> (Vec3, Vec3, Vec<u8>) {
        self.slot_staging.fill(0);
        let mut density_grid = vec![0u8; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE];

        let mut min_x = SMOKE_GRID_EDGE;
        let mut min_y = SMOKE_GRID_EDGE;
        let mut min_z = SMOKE_GRID_EDGE;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut max_z = 0usize;
        let mut any_vox = false;

        let channels: [(usize, &[SmokeVoxelRun], bool); 4] = [
            (0, prev_exp, false),
            (1, curr_exp, true),
            (2, prev_core, false),
            (3, curr_core, false),
        ];

        for (ch, runs, record_cpu) in channels {
            for run in runs {
                let start = usize::from(run.start);
                let end = (start + usize::from(run.length))
                    .min(SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE);
                for (idx, cell) in density_grid.iter_mut().enumerate().take(end).skip(start) {
                    let x = idx % SMOKE_GRID_EDGE;
                    let y = (idx / SMOKE_GRID_EDGE) % SMOKE_GRID_EDGE;
                    let z = idx / (SMOKE_GRID_EDGE * SMOKE_GRID_EDGE);
                    let px = x + 1;
                    let py = y + 1;
                    let pz = z + 1;
                    let dst = ((pz * SMOKE_SLOT_EDGE + py) * SMOKE_SLOT_EDGE + px) * 4 + ch;
                    self.slot_staging[dst] = run.density;
                    if record_cpu {
                        *cell = (*cell).max(run.density);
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
            return (Vec3::ZERO, Vec3::ZERO, density_grid);
        }

        let half = SMOKE_SPAN * 0.5;
        let lo = |c: usize| ((c as f32 - 0.5) * SMOKE_CELL_SIZE - half).max(-half);
        let hi = |c: usize| ((c as f32 + 1.5) * SMOKE_CELL_SIZE - half).min(half);
        // Convert Source Z-up cell bounds (x, y, z) to renderer Y-up (x, z, -y).
        let aabb_min = Vec3::new(lo(min_x), lo(min_z), -hi(max_y));
        let aabb_max = Vec3::new(hi(max_x), hi(max_z), -lo(min_y));
        (aabb_min, aabb_max, density_grid)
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
                params: [carve, hole.glow_strength(), 0.85, 0.0],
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

fn upload_noise_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    vol: &NativeNoiseVolume3d,
) -> (wgpu::Texture, wgpu::TextureView) {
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
    (tex, view)
}

fn upload_blue_noise_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bn: &NativeNoiseTexture2d,
) -> (wgpu::Texture, wgpu::TextureView) {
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
    (tex, view)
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
}
