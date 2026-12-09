use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use super::procedural::smoothstep;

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
/// Decompiled CS2 client HE-in-smoke trail length (5 concurrent blast cavities).
pub const MAX_SMOKE_BLAST_HOLES: usize = 5;
/// Transient combat point lights evaluated inside volumetric smoke.
pub const MAX_SMOKE_POINT_LIGHTS: usize = 4;
/// Maximum concurrent bullet ray tunnels carved through smoke.
pub const MAX_SMOKE_BULLET_TUNNELS: usize = 32;

/// Transient lifetime of a CS2 HE smoke cavity (recovery curve reaches zero well before 7 s).
pub const DEFAULT_HE_RECLOSE_SEC: f32 = 7.0;
pub(super) const DEFAULT_BULLET_RECLOSE_SEC: f32 = 0.42;
/// CS2 HE cavity fully carved core radius in world units (decompiled client smoke shader).
pub const SMOKE_HE_CORE_RADIUS: f32 = 200.0;
/// CS2 HE cavity outer feather radius (`smoothstep(200, 240, dist)`).
pub const SMOKE_HE_FEATHER_RADIUS: f32 = 240.0;
/// CS2 HE cavity hard influence cutoff; blasts farther than this never touch a voxel.
pub const SMOKE_HE_INFLUENCE_RADIUS: f32 = 250.0;
/// Residual smoke density retained inside a fully open HE cavity (2%).
pub const SMOKE_HE_RESIDUAL_DENSITY: f32 = 0.02;
/// Age below which a bullet tunnel is treated as fresh: the networked 32^3 occupancy field has not
/// yet been re-keyed with the bullet edit, so the analytic tunnel is still carved on networked clouds.
/// Engineering choice (no published client constant); older tunnels are owned by the networked field.
pub const SMOKE_FIELD_TUNNEL_SYNC_SEC: f32 = 0.25;

pub(super) const SMOKE_LIGHT_MAX_CACHED_FIELDS: usize = 32;
pub(super) const HALF_FLOAT_ONE: u16 = 0x3C00;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

pub(super) fn push_run(runs: &mut Vec<SmokeVoxelRun>, idx: u16, density: u8) {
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
    /// Continuous server-time rolling turbulence clock in seconds (matches CS2 `smokeClock`).
    pub clock_sec: f32,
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
            clock_sec: age_sec,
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

/// Decompiled CS2 HE cavity density multiplier at `dist` world units from the blast centre for
/// recovery `strength`: `mix(1.0, 0.02, (1 - smoothstep(200, 240, dist)) * strength)` inside 250u.
#[must_use]
pub fn he_cavity_keep(dist: f32, strength: f32) -> f32 {
    if dist >= SMOKE_HE_INFLUENCE_RADIUS || strength <= 0.0 {
        return 1.0;
    }
    let cavity = 1.0 - smoothstep(SMOKE_HE_CORE_RADIUS, SMOKE_HE_FEATHER_RADIUS, dist);
    1.0 + (SMOKE_HE_RESIDUAL_DENSITY - 1.0) * cavity * strength.clamp(0.0, 1.0)
}

/// Active HE grenade blast cavity carved through volumetric smoke (fixed spherical CS2 law).
#[derive(Debug, Clone, Copy)]
pub struct SmokeBlastHole {
    pub position_world: Vec3,
    pub age_sec: f32,
}

impl SmokeBlastHole {
    /// New cavity detonating at `position_world`.
    #[must_use]
    pub const fn new(position_world: Vec3) -> Self {
        Self {
            position_world,
            age_sec: 0.0,
        }
    }

    /// Whether the cavity is still inside its 7 s transient lifetime.
    #[must_use]
    pub fn is_active(&self) -> bool {
        (0.0..DEFAULT_HE_RECLOSE_SEC).contains(&self.age_sec)
    }

    /// CS2 recovery curve `smoothstep(0, 0.06, age) * (1 - pow(smoothstep(0.5, 5.0, age), 1.8))`.
    #[must_use]
    pub fn carve_strength(&self) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        let open = smoothstep(0.0, 0.06, self.age_sec);
        let recovery = smoothstep(0.5, 5.0, self.age_sec).powf(1.8);
        (open * (1.0 - recovery)).clamp(0.0, 1.0)
    }

    /// Smoke density multiplier at world position `pos_world`.
    #[must_use]
    pub fn density_keep(&self, pos_world: Vec3) -> f32 {
        he_cavity_keep(pos_world.distance(self.position_world), self.carve_strength())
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

    /// Whether the networked 32^3 occupancy field may not yet contain this tunnel's edit.
    #[must_use]
    pub fn is_fresh(&self) -> bool {
        self.age_sec < SMOKE_FIELD_TUNNEL_SYNC_SEC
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
    /// Up to 4 transient combat point lights (same selection fed to `shadow_sample.wgsl`):
    /// `[x, y, z, radius]` world position + cutoff radius.
    pub point_pos_radius: [[f32; 4]; MAX_SMOKE_POINT_LIGHTS],
    /// `[r, g, b, intensity]` linear color + intensity for each point light.
    pub point_color_intensity: [[f32; 4]; MAX_SMOKE_POINT_LIGHTS],
    /// Number of valid entries in `point_pos_radius` / `point_color_intensity`.
    pub point_light_count: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct SmokeFrameUniforms {
    pub(super) inv_view_proj: [[f32; 4]; 4],
    pub(super) eye_pos: [f32; 4],
    pub(super) sun_dir: [f32; 4],
    pub(super) sun_color: [f32; 4],
    pub(super) sky_color: [f32; 4],
    pub(super) ground_color: [f32; 4],
    pub(super) counts: [u32; 4],
    pub(super) full_dims: [f32; 4],
    pub(super) point_pos_radius: [[f32; 4]; MAX_SMOKE_POINT_LIGHTS],
    pub(super) point_color_intensity: [[f32; 4]; MAX_SMOKE_POINT_LIGHTS],
    /// `x` = point light count.
    pub(super) point_counts: [u32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct SmokeCloudGpu {
    pub(super) origin_slot: [f32; 4],
    pub(super) aabb_min: [f32; 4],
    pub(super) aabb_max: [f32; 4],
    pub(super) state: [f32; 4],
    pub(super) dye_color: [f32; 4],
    pub(super) light_flags: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct SmokeBlastHoleGpu {
    pub(super) pos_radius: [f32; 4],
    pub(super) params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct SmokeBulletTunnelGpu {
    pub(super) start_radius: [f32; 4],
    pub(super) end_strength: [f32; 4],
    /// `x` = fresh flag (1 = carve even on clouds carrying a networked occupancy field).
    pub(super) params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct SmokeSceneBuffer {
    pub(super) clouds: [SmokeCloudGpu; MAX_SMOKE_CLOUDS],
    pub(super) blasts: [SmokeBlastHoleGpu; MAX_SMOKE_BLAST_HOLES],
    pub(super) bullets: [SmokeBulletTunnelGpu; MAX_SMOKE_BULLET_TUNNELS],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct ResolveUniforms {
    pub(super) dims: [f32; 4],
    pub(super) depth: [f32; 4],
}

#[derive(Debug, Clone)]
pub(super) struct CachedSlotVoxels {
    pub(super) cloud_id: u64,
    pub(super) voxel_key: u64,
    pub(super) aabb_min: Vec3,
    pub(super) aabb_max: Vec3,
    /// Flat 32³ current expanded density bytes for fast CPU queries (`density_at_world`).
    pub(super) density_grid: Vec<u8>,
    /// Flat 32³ current core density bytes for shadow atlas & fire bloom queries.
    pub(super) core_grid: Vec<u8>,
    /// Current core/expanded sparse runs kept ready for `shadows_gpu` with zero per-frame re-encoding.
    pub(super) core_runs: Vec<SmokeVoxelRun>,
    pub(super) expanded_runs: Vec<SmokeVoxelRun>,
    pub(super) runs_revision: u64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CpuCloudSlot {
    pub(super) id: u64,
    pub(super) slot: u32,
    pub(super) origin_source: [f32; 3],
    pub(super) origin_world: Vec3,
    pub(super) aabb_min: Vec3,
    pub(super) aabb_max: Vec3,
    pub(super) radius: f32,
    pub(super) opacity: f32,
    pub(super) field_mix: f32,
    pub(super) age_sec: f32,
}

pub(super) struct HalfResTargets {
    pub(super) full_width: u32,
    pub(super) full_height: u32,
    pub(super) half_width: u32,
    pub(super) half_height: u32,
    pub(super) _color_tex: wgpu::Texture,
    pub(super) color_view: wgpu::TextureView,
    pub(super) _moments_tex: wgpu::Texture,
    pub(super) moments_view: wgpu::TextureView,
    /// Full-resolution depth-resolved smoke opacity mask (`R8Unorm`) used to attenuate post-pass
    /// SAO & contact AO behind opaque smoke so occluded players/doorways never bleed through.
    pub(super) _mask_tex: wgpu::Texture,
    pub(super) mask_view: wgpu::TextureView,
    pub(super) cached_depth_view: Option<wgpu::TextureView>,
    pub(super) cached_ray_bg: Option<wgpu::BindGroup>,
    pub(super) cached_resolve_bg: Option<wgpu::BindGroup>,
}
