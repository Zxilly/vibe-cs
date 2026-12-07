//! Native Vulkan/DX12 `wgpu` dynamic shadow & combat point-light system.
//!
//! Implements the complete Source 2 / CS2 dynamic shadowing and transient combat light pipeline:
//! - **Dual-Cascade Sun Shadow Map (CSM)**: Cascade 0 (near, 2048×2048) + Cascade 1 (far,
//!   1024×1024) in a 2-layer `Depth32Float` `Texture2DArray` with hardware comparison sampling
//!   (`LessEqual`), texel-snapped orthographic frustums, and a hardware-copied static-world depth
//!   cache so only dynamic props, skinned actors, and smoke clouds render every frame.
//! - **2×2 512px Local Dynamic Shadow Atlas**: 1024×1024 `Depth32Float` atlas split into four
//!   512×512 quadrants for the up to 4 nearest / highest-priority shadow-casting Source 2 local
//!   lights (`Barn`, `Omni`, `Rect`, `Spot`).
//! - **Volumetric Smoke Sun Shadows (48×48×2ch Voxel Atlas)**: Exact 1:1 port of CS2
//!   `968dc392:smokeSunShadows.ts` projecting up to 16 active 32³ smoke voxel fields along the
//!   sun direction into a `48 × 48 × 16` `Rg8Unorm` tile array (preserving HE blast cavities and
//!   bullet tunnels), with a clean 16-sphere analytic chord fallback and zero double-occlusion
//!   with the sun CSM cascades.
//! - **4-Slot Dynamic Combat Point Lights**: GPU uniforms for transient muzzle flashes, planted C4
//!   LED pulses, molotov/incendiary fire glow, and HE detonation flashes with smooth quadratic
//!   falloff.
//!
//! Exposes a single `@group(3)` bind group ([`ShadowSystem::bind_group_layout`] /
//! [`ShadowSystem::bind_group`]) and [`SHADOW_SAMPLE_WGSL`] for direct inclusion in map and actor
//! fragment shaders.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use vibe_cs_source_assets::{NativeLocalLight, NativeLocalLightKind, NativeSunShadow};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::{ActorVertexFull, GpuCosmeticModel},
    camera::{CameraMatrices, look_at_rh, perspective_rh, source_dir_to_world, source_to_world},
    engine::ShadowMode,
    gpu::GpuContext,
    map_gpu::{DrawBucket, GpuBatch, GpuDynamicProp, GpuMapScene},
    map_lighting_gpu::ExtendedDrawBucket,
    pipelines::{DEPTH_FORMAT, MapVertex},
    smoke_gpu::{
        SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SmokeBlastHole, SmokeBulletTunnel, SmokeVoxelRun,
    },
};

/// Shared WGSL shadow uniform definitions and sampling functions (`@group(3)`) for direct
/// composition into `map.wgsl` and `actor.wgsl` / `actor_pbr.wgsl`.
pub const SHADOW_SAMPLE_WGSL: &str = include_str!("shaders/shadow_sample.wgsl");

/// Depth-only caster pipelines WGSL source (`shadow.wgsl`).
pub const SHADOW_CASTER_WGSL: &str = include_str!("shaders/shadow.wgsl");

/// Cascade 0 (near, tight around camera/players) resolution in texels.
pub const SUN_CASCADE_0_SIZE: u32 = 2048;
/// Cascade 1 (far, world overview) resolution in texels (rendered inside layer 1 of the 2048 array).
pub const SUN_CASCADE_1_SIZE: u32 = 1024;
/// Resolution of each quadrant inside the 2×2 local dynamic shadow atlas.
pub const LOCAL_SHADOW_TILE_SIZE: u32 = 512;
/// Total resolution of the 2×2 local dynamic shadow atlas (`2 * 512`).
pub const LOCAL_SHADOW_ATLAS_SIZE: u32 = LOCAL_SHADOW_TILE_SIZE * 2;
/// Maximum number of simultaneous local dynamic shadow casters (4 quadrants).
pub const MAX_LOCAL_SHADOW_SLOTS: usize = 4;
/// Maximum number of transient dynamic combat point lights.
pub const MAX_DYNAMIC_POINT_LIGHTS: usize = 4;
/// Per-caster tile edge resolution (`48 × 48`) of the voxel-projected smoke sun shadow atlas.
pub const SMOKE_SHADOW_TILE_EDGE: u32 = 48;
/// Number of channels per smoke shadow atlas texel (`R = weight`, `G = premultiplied blocker depth`).
pub const SMOKE_SHADOW_CHANNELS: usize = 2;
/// Byte size of one `48 × 48 × 2ch` `Rg8Unorm` smoke shadow atlas layer.
pub const SMOKE_SHADOW_TILE_BYTES: usize =
    (SMOKE_SHADOW_TILE_EDGE as usize) * (SMOKE_SHADOW_TILE_EDGE as usize) * SMOKE_SHADOW_CHANNELS;
/// Maximum number of simultaneous volumetric smoke sun shadow casters (`968dc392:smokeSunShadows.ts`).
pub const MAX_SMOKE_SHADOW_CASTERS: usize = 16;
/// Maximum number of volumetric smoke shadow spheres uploaded per frame (analytic fallback).
pub const MAX_SMOKE_SHADOW_SPHERES: usize = MAX_SMOKE_SHADOW_CASTERS;

// Exact `SMOKE_SUN_SHADOW_CONFIG` projection & ranking constants (`968dc392:smokeSunShadows.ts`).
const SMOKE_PROJ_CORE_HIT_DENSITY: f32 = 0.025;
const SMOKE_PROJ_BLOCKER_TAP_COUNT: usize = 4;
const SMOKE_PROJ_BLOCKER_SAMPLE_STEP: f32 = 1.5;
const SMOKE_PROJ_BLOCKER_DEPTH_BIAS: f32 = 5.0 / SMOKE_CELL_SIZE;
const SMOKE_PROJ_DENSITY_GAIN: f32 = 6.0;
const SMOKE_PROJ_VERTICAL_SUN_DOT_THRESHOLD: f32 = 0.99;
const SMOKE_RANK_CAP_FADE_MARGIN: f32 = 0.25;
const SMOKE_RANK_VISIBILITY_FADE: f32 = 4.0 * SMOKE_CELL_SIZE;
const SMOKE_RANK_DISTANCE_SCALE_SQ: f32 = (8.0 * SMOKE_CELL_SIZE) * (8.0 * SMOKE_CELL_SIZE);
const SMOKE_RANK_OFFSCREEN_BASE_WEIGHT: f32 = 0.25;
const SMOKE_RANK_IN_VIEW_BONUS_WEIGHT: f32 = 0.75;

const SUN_DEFAULT_NEAR_RECEIVER_DISTANCE: f32 = 144.0;
const SUN_DEFAULT_FAR_RECEIVER_DISTANCE: f32 = 700.0;
const SUN_CASCADE_CROSSFADE: f32 = 32.0;
const SUN_SHADOW_REACH: f32 = 650.0;
const SUN_CASCADE_PADDING: f32 = 8.0;
const SUN_CASCADE_EXTENT_STEP: f32 = 32.0;
const SUN_CACHE_MARGIN: f32 = 0.125;
const SUN_XY_FADE: f32 = 0.035;
const SUN_DEPTH_FADE: f32 = 0.02;
const SUN_CAMERA_NEAR: f32 = 1.0;
const SUN_PENUMBRA_CASTER_DISTANCE: f32 = 150.0;
const SUN_DEFAULT_ANGULAR_DIAMETER_DEG: f32 = 0.53;
const SUN_UP_POLE_THRESHOLD: f32 = 0.99;
const SUN_DIR_LEN_SQ_EPS: f32 = 1e-8;

const LOCAL_OMNI_FOV_DEG: f32 = 95.0;
const LOCAL_RECT_FOV_DEG: f32 = 110.0;
const LOCAL_SPOT_DEFAULT_FOV_DEG: f32 = 90.0;
const LOCAL_SPOT_MIN_FOV_DEG: f32 = 20.0;
const LOCAL_SPOT_MAX_FOV_DEG: f32 = 150.0;
const LOCAL_BARN_MIN_FOV_DEG: f32 = 30.0;
const LOCAL_BARN_MAX_FOV_DEG: f32 = 140.0;
const LOCAL_SPOT_CULL_MAX_DEG: f32 = 179.0;
const LOCAL_FULL_CONE_DEG: f32 = 180.0;
const LOCAL_MIN_NEAR: f32 = 4.0;
const LOCAL_MAX_NEAR: f32 = 16.0;
const LOCAL_NEAR_RANGE_SCALE: f32 = 0.02;
const LOCAL_MIN_FAR_MARGIN: f32 = 16.0;
const LOCAL_UP_POLE_THRESHOLD: f32 = 0.98;

const LOCAL_ATLAS_TILES: [[f32; 4]; MAX_LOCAL_SHADOW_SLOTS] = [
    [0.0, 0.0, 0.5, 0.5],
    [0.5, 0.0, 0.5, 0.5],
    [0.0, 0.5, 0.5, 0.5],
    [0.5, 0.5, 0.5, 0.5],
];

const LOCAL_ATLAS_VIEWPORTS: [(u32, u32); MAX_LOCAL_SHADOW_SLOTS] = [
    (0, 0),
    (LOCAL_SHADOW_TILE_SIZE, 0),
    (0, LOCAL_SHADOW_TILE_SIZE),
    (LOCAL_SHADOW_TILE_SIZE, LOCAL_SHADOW_TILE_SIZE),
];

/// Converts right-handed `wgpu`/Vulkan clip coordinates (`x, y in [-1, 1]`, `z in [0, 1]`)
/// into top-left-origin texture coordinates (`u, v, z in [0, 1]`).
const CLIP_TO_TEX_WGPU: Mat4 = Mat4::from_cols(
    Vec4::new(0.5, 0.0, 0.0, 0.0),
    Vec4::new(0.0, -0.5, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 1.0, 0.0),
    Vec4::new(0.5, 0.5, 0.0, 1.0),
);

/// Dynamic shadow quality level governing cascade count and PCF kernel complexity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShadowQuality {
    /// Dynamic shadows disabled; sampling functions return `1.0`.
    Off,
    /// Single near/mid cascade with 4-tap rotated PCF.
    Fast,
    /// Full dual-cascade CSM with 12-tap IGN-rotated Vogel-disk PCF, normal-offset + slope bias,
    /// and smooth cascade crossfade.
    #[default]
    Full,
}

impl ShadowQuality {
    #[inline]
    const fn mode_f32(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Fast => 1.0,
            Self::Full => 2.0,
        }
    }
}

impl From<ShadowMode> for ShadowQuality {
    fn from(mode: ShadowMode) -> Self {
        match mode {
            ShadowMode::Sun | ShadowMode::All => Self::Full,
        }
    }
}

/// Volumetric smoke cloud shadow caster exposed for analytical fallback sun occlusion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowSmokeSphere {
    /// World-space center (renderer Y-up coordinates).
    pub center: Vec3,
    /// Cloud sphere radius in world units.
    pub radius: f32,
    /// Cloud optical opacity in `[0.0, 1.0]`.
    pub opacity: f32,
}

/// Active 32³ volumetric smoke voxel cloud submitted to [`ShadowSystem::update_smoke_voxel_casters`]
/// for exact `48 × 48 × 2ch` light-space projection (`968dc392:smokeSunShadows.ts`).
#[derive(Debug, Clone)]
pub struct ShadowSmokeVoxelCaster<'a> {
    /// Stable smoke cloud ID used for atlas layer caching and deterministic tie-breaking.
    pub id: u64,
    /// Smoke volume center in Source Z-up coordinates.
    pub origin_source: [f32; 3],
    /// Cloud optical opacity in `[0.0, 1.0]`.
    pub opacity: f32,
    /// Core 32³ voxel runs (unexpanded interior cells).
    pub core_runs: &'a [SmokeVoxelRun],
    /// Expanded 32³ voxel runs (pass the same slice as `core_runs` when identical).
    pub expanded_runs: &'a [SmokeVoxelRun],
    /// Monotonic shape revision for cache reuse when static voxel runs have not changed.
    pub revision: u64,
}

/// Projected light-space bounds returned by [`project_smoke_voxels_to_tile`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeVoxelShadowProjection {
    /// Minimum light-space `(u, v, depth)` coordinates in Source world units relative to cloud origin.
    pub minimum: [f32; 3],
    /// Inverse `(u, v, depth)` spans in `1 / Source world units`.
    pub inverse_span: [f32; 3],
    /// Approximate voxel optical mass used for >16 caster priority ranking.
    pub shadow_density: f32,
}

/// Transient combat dynamic point light (muzzle flash, C4 LED, molotov glow, HE detonation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicPointLight {
    /// World-space position (renderer Y-up coordinates).
    pub position: Vec3,
    /// Influence cutoff radius in world units.
    pub radius: f32,
    /// Linear RGB color.
    pub color: Vec3,
    /// Luminous intensity multiplier.
    pub intensity: f32,
}

impl DynamicPointLight {
    /// Builds a transient weapon muzzle-flash point light matching CS2 `combatEffects.ts`.
    pub fn muzzle_flash(
        position: Vec3,
        age_sec: f32,
        suppressed: bool,
        bolt_action: bool,
    ) -> Option<Self> {
        const MAX_AGE_SEC: f32 = 0.065;
        if !(0.0..MAX_AGE_SEC).contains(&age_sec) {
            return None;
        }
        let fade = (1.0 - age_sec / MAX_AGE_SEC).powi(2);
        let (radius, base_intensity) = if suppressed {
            (43.0, 0.55)
        } else if bolt_action {
            (148.0, 8.0)
        } else {
            (110.0, 5.2)
        };
        Some(Self {
            position,
            radius,
            color: Vec3::new(1.0, 0.55, 0.22),
            intensity: base_intensity * fade,
        })
    }

    /// Builds a planted C4 blinking red LED point light (`pulse` in `[0.0, 1.0]`).
    pub fn c4_led(position: Vec3, pulse: f32) -> Option<Self> {
        let p = pulse.clamp(0.0, 1.0);
        if p <= 0.01 {
            return None;
        }
        Some(Self {
            position,
            radius: 72.0,
            color: Vec3::new(1.0, 0.08, 0.05),
            intensity: 3.2 * p,
        })
    }

    /// Builds a warm molotov / incendiary ground-fire point light.
    pub fn molotov_fire(position: Vec3, radius: f32, alpha: f32) -> Option<Self> {
        let a = alpha.clamp(0.0, 1.0);
        if a <= 0.01 || radius <= 1.0 {
            return None;
        }
        Some(Self {
            position: position + Vec3::Y * 22.0,
            radius: (radius * 2.1).clamp(110.0, 320.0),
            color: Vec3::new(1.0, 0.36, 0.08),
            intensity: 3.8 * a,
        })
    }

    /// Builds a high-explosive grenade detonation flash point light.
    pub fn he_detonation(position: Vec3, radius: f32, alpha: f32) -> Option<Self> {
        let a = alpha.clamp(0.0, 1.0);
        if a <= 0.01 || radius <= 1.0 {
            return None;
        }
        Some(Self {
            position: position + Vec3::Y * 18.0,
            radius: (radius * 3.0).clamp(180.0, 460.0),
            color: Vec3::new(1.0, 0.72, 0.34),
            intensity: 9.5 * a,
        })
    }
}

/// Bounding cylinder/sphere of a dynamic shadow caster (player, weapon, prop) used to rank
/// nearby local shadow-casting lights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowCasterBounds {
    /// World-space center of the caster (renderer Y-up coordinates).
    pub center: Vec3,
    /// Bounding sphere radius in world units.
    pub radius: f32,
}

/// Per-frame inputs for [`ShadowSystem::prepare_frame`].
#[derive(Debug, Clone)]
pub struct ShadowFrameInput<'a> {
    pub quality: ShadowQuality,
    /// Whether the 2×2 local dynamic light shadow atlas is enabled for this frame.
    pub enable_local_shadows: bool,
    pub camera: &'a CameraMatrices,
    pub camera_near: f32,
    pub camera_far: f32,
    /// Unit vector pointing toward the sun in renderer Y-up space.
    pub sun_dir: Vec3,
    /// Optional Source 2 sun shadow metadata (cast flag + angular diameter in degrees).
    pub sun_shadow: Option<NativeSunShadow>,
    /// Cutaway clip plane `[nx, ny, nz, d]` applied to static world shadow casters.
    pub clip_plane: [f32; 4],
    /// Monotonic generation ID for the loaded map; changing it invalidates static depth caches.
    pub map_generation: u64,
    /// Near cascade receiver distance along view forward (defaults to 144 world units).
    pub near_receiver_distance: f32,
    /// Far cascade receiver distance along view forward (defaults to 700 world units).
    pub far_receiver_distance: f32,
    /// Source 2 baked local lights from `NativeLighting::baked_local_lights`.
    pub local_lights: &'a [NativeLocalLight],
    /// Active player / dynamic caster bounds in world space for local light selection.
    pub dynamic_casters: &'a [ShadowCasterBounds],
    /// Candidate dynamic combat point lights (top 4 closest to camera are uploaded).
    pub point_lights: &'a [DynamicPointLight],
    /// Active volumetric smoke clouds casting shadows into the sun cascades.
    pub smoke_spheres: &'a [ShadowSmokeSphere],
}

impl<'a> ShadowFrameInput<'a> {
    /// Constructs a [`ShadowFrameInput`] using the engine's [`ShadowMode`] (`Sun` or `All`)
    /// and standard CS2 cascade distances.
    pub fn from_engine_mode(
        mode: ShadowMode,
        camera: &'a CameraMatrices,
        sun_dir: Vec3,
        sun_shadow: Option<NativeSunShadow>,
    ) -> Self {
        Self {
            quality: ShadowQuality::from(mode),
            enable_local_shadows: mode == ShadowMode::All,
            camera,
            camera_near: 4.0,
            camera_far: 24_000.0,
            sun_dir,
            sun_shadow,
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            map_generation: 0,
            near_receiver_distance: SUN_DEFAULT_NEAR_RECEIVER_DISTANCE,
            far_receiver_distance: SUN_DEFAULT_FAR_RECEIVER_DISTANCE,
            local_lights: &[],
            dynamic_casters: &[],
            point_lights: &[],
            smoke_spheres: &[],
        }
    }
}

/// Summary returned by [`ShadowSystem::prepare_frame`] describing active cascades, cache hits,
/// local atlas assignments, and uploaded dynamic point lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowFrameReport {
    pub sun_enabled: bool,
    pub active_cascades: usize,
    pub static_redraw_needed: [bool; 2],
    pub local_shadow_count: usize,
    pub local_light_indices: [i32; MAX_LOCAL_SHADOW_SLOTS],
    pub point_light_count: usize,
    pub smoke_sphere_count: usize,
}

/// One GPU-skinned cosmetic actor or weapon draw scheduled for shadow depth passes.
#[derive(Debug, Clone, Copy)]
pub struct ShadowCosmeticDraw<'a> {
    pub model: &'a GpuCosmeticModel,
    pub base_slot: u32,
}

/// Borrowed GPU skinned actor draw state for shadow depth passes.
#[derive(Debug, Clone, Copy)]
pub struct ShadowActorRenderList<'a> {
    pub draws: &'a [ShadowCosmeticDraw<'a>],
    pub skin_bg: &'a wgpu::BindGroup,
}

/// Creates the shared `@group(3)` bind group layout for [`SHADOW_SAMPLE_WGSL`] consumed by
/// `map_full.wgsl` and `actor_pbr.wgsl`.
pub fn create_shadow_sample_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("shadow-sample-bgl"),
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
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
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
        ],
    })
}

/// Exact 16-byte-aligned uniform block matching `ShadowSystemUniforms` in `shadow_sample.wgsl`
/// (1600 bytes total, zero implicit padding).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ShadowSystemUniforms {
    /// World-to-shadow-texture matrices for Cascade 0 (near, 2048px) and Cascade 1 (far, 1024px).
    pub sun_cascade_matrices: [[[f32; 4]; 4]; 2],
    /// Per-cascade `[texel_world_size, texel_world_size / depth_range, active_uv_scale, resolution_px]`.
    pub sun_cascade_params: [[f32; 4]; 2],
    /// `xyz` = unit vector toward sun (Y-up), `w` = penumbra world radius.
    pub sun_dir_penumbra: [f32; 4],
    /// `xyz` = light-space right basis, `w` = sun mode (`0=Off`, `1=Fast`, `2=Full`).
    pub sun_right_mode: [f32; 4],
    /// `xyz` = light-space up basis, `w` = active local atlas slot count (`0..=4`).
    pub sun_up_local_count: [f32; 4],
    /// Forward camera view-depth dot vector (`dot(vec4(world_pos, 1.0), sun_view_depth)`).
    pub sun_view_depth: [f32; 4],
    /// `[crossfade_start, crossfade_end, point_light_count, smoke_sphere_count]`.
    pub sun_crossfade_counts: [f32; 4],
    /// Up to 4 local dynamic shadow world-to-texture matrices.
    pub local_matrices: [[[f32; 4]; 4]; MAX_LOCAL_SHADOW_SLOTS],
    /// 4 atlas tile rects `[u_min, v_min, u_size, v_size]` inside the local shadow atlas.
    pub local_tiles: [[f32; 4]; MAX_LOCAL_SHADOW_SLOTS],
    /// Baked local light index assigned to each quadrant (`-1` when unused).
    pub local_slots: [i32; MAX_LOCAL_SHADOW_SLOTS],
    /// `[1.0 / LOCAL_SHADOW_ATLAS_SIZE, LOCAL_SHADOW_ATLAS_SIZE, 0.0, 0.0]`.
    pub local_atlas_params: [f32; 4],
    /// 4 dynamic combat point lights: `xyz` = world pos, `w` = radius.
    pub point_pos_radius: [[f32; 4]; MAX_DYNAMIC_POINT_LIGHTS],
    /// 4 dynamic combat point lights: `rgb` = linear color, `w` = intensity.
    pub point_color_intensity: [[f32; 4]; MAX_DYNAMIC_POINT_LIGHTS],
    /// Up to 16 volumetric smoke spheres (analytic fallback): `xyz` = world center, `w` = radius.
    pub smoke_pos_radius: [[f32; 4]; MAX_SMOKE_SHADOW_CASTERS],
    /// Packed opacities for up to 16 smoke spheres: `[op0..3]`, `[op4..7]`, `[op8..11]`, `[op12..15]`.
    pub smoke_opacities: [[f32; 4]; 4],
    /// Voxel-projected smoke shadow U basis in Source Z-up space (`w` = active voxel caster count).
    pub smoke_shadow_u: [f32; 4],
    /// Voxel-projected smoke shadow V basis in Source Z-up space.
    pub smoke_shadow_v: [f32; 4],
    /// Voxel-projected smoke shadow unit sun direction in Source Z-up space.
    pub smoke_shadow_sun: [f32; 4],
    /// Up to 16 voxel-projected smoke shadow tile rects `[u_min, v_min, inv_u_span, inv_v_span]`.
    pub smoke_shadow_rects: [[f32; 4]; MAX_SMOKE_SHADOW_CASTERS],
    /// Up to 16 voxel-projected smoke shadow depth intervals `[depth_start, inv_depth_span, weight, layer]`.
    pub smoke_shadow_depths: [[f32; 4]; MAX_SMOKE_SHADOW_CASTERS],
}

impl Default for ShadowSystemUniforms {
    fn default() -> Self {
        Self {
            sun_cascade_matrices: [Mat4::IDENTITY.to_cols_array_2d(); 2],
            sun_cascade_params: [
                [1.0, 1e-3, 1.0, SUN_CASCADE_0_SIZE as f32],
                [
                    1.0,
                    1e-3,
                    SUN_CASCADE_1_SIZE as f32 / SUN_CASCADE_0_SIZE as f32,
                    SUN_CASCADE_1_SIZE as f32,
                ],
            ],
            sun_dir_penumbra: [0.0, 1.0, 0.0, 0.7],
            sun_right_mode: [1.0, 0.0, 0.0, 0.0],
            sun_up_local_count: [0.0, 0.0, 1.0, 0.0],
            sun_view_depth: [0.0, 0.0, -1.0, 0.0],
            sun_crossfade_counts: [0.0; 4],
            local_matrices: [Mat4::IDENTITY.to_cols_array_2d(); MAX_LOCAL_SHADOW_SLOTS],
            local_tiles: LOCAL_ATLAS_TILES,
            local_slots: [-1; MAX_LOCAL_SHADOW_SLOTS],
            local_atlas_params: [
                1.0 / LOCAL_SHADOW_ATLAS_SIZE as f32,
                LOCAL_SHADOW_ATLAS_SIZE as f32,
                0.0,
                0.0,
            ],
            point_pos_radius: [[0.0; 4]; MAX_DYNAMIC_POINT_LIGHTS],
            point_color_intensity: [[0.0; 4]; MAX_DYNAMIC_POINT_LIGHTS],
            smoke_pos_radius: [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
            smoke_opacities: [[0.0; 4]; 4],
            smoke_shadow_u: [1.0, 0.0, 0.0, 0.0],
            smoke_shadow_v: [0.0, 1.0, 0.0, 0.0],
            smoke_shadow_sun: [0.0, 0.0, 1.0, 0.0],
            smoke_shadow_rects: [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
            smoke_shadow_depths: [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
        }
    }
}

/// Depth-pass frame uniform block matching `ShadowPassUniforms` in `shadow.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ShadowPassUniforms {
    pub light_view_proj: [[f32; 4]; 4],
    pub clip_plane: [f32; 4],
    pub light_dir_flags: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
struct SmokeShadowTileSlot {
    id: u64,
    revision: u64,
    carved: bool,
    projection: SmokeVoxelShadowProjection,
}

#[derive(Debug, Clone)]
struct CascadeState {
    size: u32,
    static_valid: bool,
    combined_is_static: bool,
    needs_static_redraw: bool,
    cached_receiver_min: Vec3,
    cached_receiver_max: Vec3,
    cached_sun_dir: Vec3,
    cached_clip_plane: [f32; 4],
    cached_map_generation: u64,
    light_view_proj: Mat4,
    shadow_matrix: Mat4,
    texel_world: f32,
    depth_range: f32,
}

impl CascadeState {
    fn new(size: u32) -> Self {
        Self {
            size,
            static_valid: false,
            combined_is_static: false,
            needs_static_redraw: true,
            cached_receiver_min: Vec3::splat(f32::INFINITY),
            cached_receiver_max: Vec3::splat(f32::NEG_INFINITY),
            cached_sun_dir: Vec3::ZERO,
            cached_clip_plane: [0.0; 4],
            cached_map_generation: u64::MAX,
            light_view_proj: Mat4::IDENTITY,
            shadow_matrix: Mat4::IDENTITY,
            texel_world: 1.0,
            depth_range: 1000.0,
        }
    }

    fn invalidate(&mut self) {
        self.static_valid = false;
        self.combined_is_static = false;
        self.needs_static_redraw = true;
    }
}

#[derive(Debug, Clone, Copy)]
struct LocalShadowSlotState {
    light_index: i32,
    light_view_proj: Mat4,
    shadow_matrix: Mat4,
    light_dir: Vec3,
}

impl Default for LocalShadowSlotState {
    fn default() -> Self {
        Self {
            light_index: -1,
            light_view_proj: Mat4::IDENTITY,
            shadow_matrix: Mat4::IDENTITY,
            light_dir: Vec3::NEG_Y,
        }
    }
}

/// Complete native Vulkan/DX12 `wgpu` dynamic shadow & combat point-light subsystem.
pub struct ShadowSystem {
    // Publicly consumed `@group(3)` sampling bind group layout & bind group.
    sample_bgl: wgpu::BindGroupLayout,
    sample_bg: wgpu::BindGroup,
    sample_uniform_buf: wgpu::Buffer,
    uniforms: ShadowSystemUniforms,
    actor_skin_bgl: wgpu::BindGroupLayout,

    // Sun dual-cascade depth array (active + cached static depth).
    sun_depth_tex: wgpu::Texture,
    sun_depth_layer_views: [wgpu::TextureView; 2],
    static_sun_depth_tex: wgpu::Texture,
    static_sun_depth_layer_views: [wgpu::TextureView; 2],

    // 2x2 512px local light dynamic shadow atlas (1024x1024 Depth32Float).
    local_depth_tex: wgpu::Texture,
    local_depth_view: wgpu::TextureView,

    // Pre-allocated per-pass uniform buffers & bind groups (2 sun cascades + 4 local quadrants).
    sun_pass_uniform_bufs: [wgpu::Buffer; 2],
    sun_pass_bgs: [wgpu::BindGroup; 2],
    local_pass_uniform_bufs: [wgpu::Buffer; MAX_LOCAL_SHADOW_SLOTS],
    local_pass_bgs: [wgpu::BindGroup; MAX_LOCAL_SHADOW_SLOTS],

    // Depth-only caster pipelines.
    map_opaque_pipeline: wgpu::RenderPipeline,
    map_cutout_pipeline: wgpu::RenderPipeline,
    actor_opaque_pipeline: wgpu::RenderPipeline,
    actor_cutout_pipeline: wgpu::RenderPipeline,

    // 48x48x16 Rg8Unorm voxel-projected smoke sun shadow atlas (`968dc392:smokeSunShadows.ts`).
    smoke_atlas_tex: wgpu::Texture,
    smoke_tiles: [Option<SmokeShadowTileSlot>; MAX_SMOKE_SHADOW_CASTERS],
    smoke_voxel_sun_src: Vec3,
    smoke_voxel_u: Vec3,
    smoke_voxel_v: Vec3,
    active_smoke_voxel_count: usize,
    smoke_core_grid: Vec<f32>,
    smoke_expanded_grid: Vec<f32>,
    smoke_tile_scratch: Vec<u8>,

    // Frame & cache state.
    cascades: [CascadeState; 2],
    active_sun_cascades: usize,
    sun_enabled: bool,
    local_slots: [LocalShadowSlotState; MAX_LOCAL_SHADOW_SLOTS],
    active_local_count: usize,
}

impl std::fmt::Debug for ShadowSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShadowSystem")
            .field("sun_enabled", &self.sun_enabled)
            .field("active_sun_cascades", &self.active_sun_cascades)
            .field("active_local_count", &self.active_local_count)
            .field("active_smoke_voxel_count", &self.active_smoke_voxel_count)
            .finish_non_exhaustive()
    }
}

impl ShadowSystem {
    /// Initializes all GPU shadow textures, comparison samplers, depth-only pipelines,
    /// smoke sphere geometry, and the `@group(3)` shadow sampling bind group.
    pub fn new(
        gpu: &GpuContext,
        map_batch_bgl: &wgpu::BindGroupLayout,
        actor_mat_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        // 1. Sun 2-layer 2048x2048 Depth32Float active & static-cache textures.
        let sun_size = wgpu::Extent3d {
            width: SUN_CASCADE_0_SIZE,
            height: SUN_CASCADE_0_SIZE,
            depth_or_array_layers: 2,
        };
        let sun_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-sun-csm-depth"),
            size: sun_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let sun_depth_array_view = sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow-sun-csm-array-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(2),
            ..Default::default()
        });
        let sun_depth_layer_views = [
            sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-csm-layer0"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 0,
                array_layer_count: Some(1),
                ..Default::default()
            }),
            sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-csm-layer1"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 1,
                array_layer_count: Some(1),
                ..Default::default()
            }),
        ];

        let static_sun_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-sun-static-cache-depth"),
            size: sun_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let static_sun_depth_layer_views = [
            static_sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-static-layer0"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 0,
                array_layer_count: Some(1),
                ..Default::default()
            }),
            static_sun_depth_tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shadow-sun-static-layer1"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: 1,
                array_layer_count: Some(1),
                ..Default::default()
            }),
        ];

        // 2. 2x2 512px Local Dynamic Shadow Atlas (1024x1024 Depth32Float).
        let local_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-local-2x2-atlas-depth"),
            size: wgpu::Extent3d {
                width: LOCAL_SHADOW_ATLAS_SIZE,
                height: LOCAL_SHADOW_ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let local_depth_view = local_depth_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow-local-2x2-atlas-view"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            ..Default::default()
        });

        // 3. Hardware comparison sampler (`LessEqual`, bilinear PCF) + alpha-cutout sampler.
        let cmp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-cmp-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let alpha_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-alpha-cutout-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        // 3b. 48x48x16 Rg8Unorm Voxel-Projected Smoke Sun Shadow Atlas + linear clamp sampler.
        let smoke_atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-smoke-voxel-atlas"),
            size: wgpu::Extent3d {
                width: SMOKE_SHADOW_TILE_EDGE,
                height: SMOKE_SHADOW_TILE_EDGE,
                depth_or_array_layers: MAX_SMOKE_SHADOW_CASTERS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let smoke_atlas_view = smoke_atlas_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow-smoke-voxel-atlas-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(MAX_SMOKE_SHADOW_CASTERS as u32),
            ..Default::default()
        });
        let smoke_atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-smoke-voxel-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        // 4. `@group(3)` Shadow sampling uniforms & bind group.
        let uniforms = ShadowSystemUniforms::default();
        let sample_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow-system-uniforms"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let sample_bgl = create_shadow_sample_bgl(device);
        let sample_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow-sample-bg"),
            layout: &sample_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sample_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&sun_depth_array_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&local_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&cmp_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&smoke_atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&smoke_atlas_sampler),
                },
            ],
        });

        // 5. Depth-only caster bind group layouts (structurally matching `PipelineSet`).
        let pass_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow-pass-bgl"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let actor_skin_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow-actor-skin-bgl"),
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

        let zero_pass = ShadowPassUniforms {
            light_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            light_dir_flags: [0.0, 1.0, 0.0, 0.0],
        };
        let make_pass_buf_bg = |label_buf: &str, label_bg: &str| {
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label_buf),
                contents: bytemuck::bytes_of(&zero_pass),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label_bg),
                layout: &pass_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&alpha_sampler),
                    },
                ],
            });
            (buf, bg)
        };
        let (sun_buf0, sun_bg0) = make_pass_buf_bg("shadow-sun-pass-u0", "shadow-sun-pass-bg0");
        let (sun_buf1, sun_bg1) = make_pass_buf_bg("shadow-sun-pass-u1", "shadow-sun-pass-bg1");
        let (loc_buf0, loc_bg0) = make_pass_buf_bg("shadow-local-pass-u0", "shadow-local-pass-bg0");
        let (loc_buf1, loc_bg1) = make_pass_buf_bg("shadow-local-pass-u1", "shadow-local-pass-bg1");
        let (loc_buf2, loc_bg2) = make_pass_buf_bg("shadow-local-pass-u2", "shadow-local-pass-bg2");
        let (loc_buf3, loc_bg3) = make_pass_buf_bg("shadow-local-pass-u3", "shadow-local-pass-bg3");

        // 6. Compile depth-only shadow pipelines from `shadow.wgsl`.
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow-depth-casters-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADOW_CASTER_WGSL.into()),
        });

        let map_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-map-pl"),
            bind_group_layouts: &[Some(&pass_bgl), Some(map_batch_bgl)],
            immediate_size: 0,
        });
        let actor_opaque_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-actor-opaque-pl"),
            bind_group_layouts: &[Some(&pass_bgl), Some(&actor_skin_bgl)],
            immediate_size: 0,
        });
        let actor_cutout_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-actor-cutout-pl"),
            bind_group_layouts: &[
                Some(&pass_bgl),
                Some(&actor_skin_bgl),
                Some(actor_mat_bgl),
            ],
            immediate_size: 0,
        });

        let depth_state = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        };
        let double_sided_primitive = wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        };
        let single_sample = wgpu::MultisampleState {
            count: 1,
            mask: !0,
            alpha_to_coverage_enabled: false,
        };

        let map_opaque_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow-map-opaque-pipeline"),
                layout: Some(&map_pl),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_map_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(MapVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_map_opaque"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[],
                }),
                primitive: double_sided_primitive,
                depth_stencil: Some(depth_state.clone()),
                multisample: single_sample,
                multiview_mask: None,
                cache,
            });

        let map_cutout_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow-map-cutout-pipeline"),
                layout: Some(&map_pl),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_map_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(MapVertex::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_map_cutout"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[],
                }),
                primitive: double_sided_primitive,
                depth_stencil: Some(depth_state.clone()),
                multisample: single_sample,
                multiview_mask: None,
                cache,
            });

        let actor_opaque_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow-actor-opaque-pipeline"),
                layout: Some(&actor_opaque_pl),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_actor_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                fragment: None,
                primitive: double_sided_primitive,
                depth_stencil: Some(depth_state.clone()),
                multisample: single_sample,
                multiview_mask: None,
                cache,
            });

        let actor_cutout_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow-actor-cutout-pipeline"),
                layout: Some(&actor_cutout_pl),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_actor_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_actor_cutout"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[],
                }),
                primitive: double_sided_primitive,
                depth_stencil: Some(depth_state),
                multisample: single_sample,
                multiview_mask: None,
                cache,
            });

        let smoke_voxels = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
        Self {
            sample_bgl,
            sample_bg,
            sample_uniform_buf,
            uniforms,
            actor_skin_bgl,
            sun_depth_tex,
            sun_depth_layer_views,
            static_sun_depth_tex,
            static_sun_depth_layer_views,
            local_depth_tex,
            local_depth_view,
            sun_pass_uniform_bufs: [sun_buf0, sun_buf1],
            sun_pass_bgs: [sun_bg0, sun_bg1],
            local_pass_uniform_bufs: [loc_buf0, loc_buf1, loc_buf2, loc_buf3],
            local_pass_bgs: [loc_bg0, loc_bg1, loc_bg2, loc_bg3],
            map_opaque_pipeline,
            map_cutout_pipeline,
            actor_opaque_pipeline,
            actor_cutout_pipeline,
            smoke_atlas_tex,
            smoke_tiles: [None; MAX_SMOKE_SHADOW_CASTERS],
            smoke_voxel_sun_src: Vec3::ZERO,
            smoke_voxel_u: Vec3::X,
            smoke_voxel_v: Vec3::Y,
            active_smoke_voxel_count: 0,
            smoke_core_grid: vec![0.0; smoke_voxels],
            smoke_expanded_grid: vec![0.0; smoke_voxels],
            smoke_tile_scratch: vec![0u8; SMOKE_SHADOW_TILE_BYTES],
            cascades: [
                CascadeState::new(SUN_CASCADE_0_SIZE),
                CascadeState::new(SUN_CASCADE_1_SIZE),
            ],
            active_sun_cascades: 0,
            sun_enabled: false,
            local_slots: [LocalShadowSlotState::default(); MAX_LOCAL_SHADOW_SLOTS],
            active_local_count: 0,
        }
    }

    /// Bind group layout for `@group(3)` in consumer shaders (`map_full.wgsl`, `actor_pbr.wgsl`).
    pub fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.sample_bgl
    }

    /// Bind group for `@group(3)` in consumer shaders (`map_full.wgsl`, `actor_pbr.wgsl`).
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.sample_bg
    }

    /// Bind group layout for `@group(1)` actor bone storage buffer during shadow depth passes.
    pub fn actor_skin_bgl(&self) -> &wgpu::BindGroupLayout {
        &self.actor_skin_bgl
    }

    /// Forces both sun cascades to redraw static world geometry on the next frame.
    pub fn invalidate_static_cache(&mut self) {
        for cascade in &mut self.cascades {
            cascade.invalidate();
        }
    }

    /// Returns the most recently prepared GPU uniform block.
    pub fn uniforms(&self) -> &ShadowSystemUniforms {
        &self.uniforms
    }

    /// Returns the active 2-layer sun CSM `Depth32Float` texture (useful for diagnostics/tests).
    pub fn sun_depth_texture(&self) -> &wgpu::Texture {
        &self.sun_depth_tex
    }

    /// Returns the 2×2 512px local light `Depth32Float` atlas texture.
    pub fn local_depth_texture(&self) -> &wgpu::Texture {
        &self.local_depth_tex
    }

    /// Returns the `48 × 48 × 16` `Rg8Unorm` voxel-projected smoke sun shadow atlas texture.
    pub fn smoke_atlas_texture(&self) -> &wgpu::Texture {
        &self.smoke_atlas_tex
    }

    /// Returns the number of currently active voxel-projected smoke shadow casters (`0..=16`).
    pub const fn active_smoke_voxel_count(&self) -> usize {
        self.active_smoke_voxel_count
    }

    /// Returns the vertex-only skinned actor depth pipeline (exposed for callers with purely
    /// opaque actor meshes and pipeline compilation verification).
    pub fn actor_opaque_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.actor_opaque_pipeline
    }

    /// Projects up to [`MAX_SMOKE_SHADOW_CASTERS`] (`16`) active 32³ volumetric smoke voxel fields
    /// along `sun_dir_world` into the `48 × 48 × 16` `Rg8Unorm` shadow atlas and updates `@group(3)`
    /// uniforms (`968dc392:smokeSunShadows.ts`).
    ///
    /// Active HE [`SmokeBlastHole`]s and [`SmokeBulletTunnel`]s are carved directly into the
    /// projected 32³ density grids so grenade blast holes and bullet tunnels punch light straight
    /// through the smoke shadow.
    pub fn update_smoke_voxel_casters(
        &mut self,
        queue: &wgpu::Queue,
        sun_dir_world: Vec3,
        camera: Option<&CameraMatrices>,
        casters: &[ShadowSmokeVoxelCaster<'_>],
        blast_holes: &[SmokeBlastHole],
        bullet_tunnels: &[SmokeBulletTunnel],
    ) -> usize {
        let sun_len_sq = sun_dir_world.length_squared();
        if !sun_len_sq.is_finite() || sun_len_sq < SUN_DIR_LEN_SQ_EPS || casters.is_empty() {
            self.active_smoke_voxel_count = 0;
            self.uniforms.smoke_shadow_u[3] = 0.0;
            queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
            return 0;
        }

        let sun_w = sun_dir_world / sun_len_sq.sqrt();
        // Convert renderer Y-up sun direction to Source Z-up: `(x, -z, y)`.
        let sun_src = Vec3::new(sun_w.x, -sun_w.z, sun_w.y).normalize();
        if self.smoke_voxel_sun_src.distance_squared(sun_src) > 1e-8 {
            self.smoke_tiles = [None; MAX_SMOKE_SHADOW_CASTERS];
            let (u, v) = build_smoke_shadow_basis(sun_src);
            self.smoke_voxel_sun_src = sun_src;
            self.smoke_voxel_u = u;
            self.smoke_voxel_v = v;
        }
        let basis = [self.smoke_voxel_u, self.smoke_voxel_v, self.smoke_voxel_sun_src];

        // Collect valid casters with non-empty voxel runs and positive opacity.
        let mut eligible: Vec<usize> = casters
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| {
                if c.opacity.is_finite() && c.opacity > 0.01 && !c.core_runs.is_empty() {
                    Some(idx)
                } else {
                    None
                }
            })
            .collect();

        if eligible.is_empty() {
            self.active_smoke_voxel_count = 0;
            self.uniforms.smoke_shadow_u[3] = 0.0;
            queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
            return 0;
        }

        // Rank casters when over budget (> 16) matching `SMOKE_SUN_SHADOW_CONFIG.ranking`.
        let mut selected: Vec<(usize, f32)> = if eligible.len() > MAX_SMOKE_SHADOW_CASTERS {
            let frustum = camera.map(|cam| extract_shadow_frustum_planes(cam.view_proj));
            let eye = camera.map(|cam| cam.eye);
            let mut ranked: Vec<(usize, f32)> = eligible
                .drain(..)
                .map(|idx| {
                    let c = &casters[idx];
                    let score = smoke_caster_rank_score(c, frustum.as_ref(), eye);
                    (idx, score)
                })
                .collect();
            ranked.sort_by(|a, b| {
                b.1.total_cmp(&a.1)
                    .then_with(|| casters[b.0].id.cmp(&casters[a.0].id))
            });
            let cutoff = ranked[MAX_SMOKE_SHADOW_CASTERS].1;
            ranked
                .into_iter()
                .take(MAX_SMOKE_SHADOW_CASTERS)
                .map(|(idx, score)| {
                    let w = if cutoff > 0.0 {
                        smoothstep_f32(
                            cutoff,
                            cutoff * (1.0 + SMOKE_RANK_CAP_FADE_MARGIN),
                            score,
                        )
                    } else {
                        1.0
                    };
                    (idx, w)
                })
                .collect()
        } else {
            eligible.into_iter().map(|idx| (idx, 1.0)).collect()
        };

        // Evict dead tile slots so stable smoke IDs retain their atlas layer across frames.
        for slot in &mut self.smoke_tiles {
            if let Some(tile) = slot
                && !selected.iter().any(|&(idx, _)| casters[idx].id == tile.id)
            {
                *slot = None;
            }
        }

        let mut rects = [[0.0_f32; 4]; MAX_SMOKE_SHADOW_CASTERS];
        let mut depths = [[0.0_f32; 4]; MAX_SMOKE_SHADOW_CASTERS];
        let mut count = 0usize;

        for (idx, rank_weight) in selected.drain(..) {
            let caster = &casters[idx];
            let has_cavities = smoke_volume_intersects_cavities(
                caster.origin_source,
                blast_holes,
                bullet_tunnels,
            );

            let layer = if let Some(pos) = self
                .smoke_tiles
                .iter()
                .position(|t| t.is_some_and(|slot| slot.id == caster.id))
            {
                pos
            } else if let Some(free) = self.smoke_tiles.iter().position(Option::is_none) {
                free
            } else {
                continue;
            };

            let cache_hit = !has_cavities
                && self.smoke_tiles[layer].is_some_and(|slot| {
                    slot.id == caster.id && slot.revision == caster.revision && !slot.carved
                });

            let projection = if cache_hit {
                self.smoke_tiles[layer].expect("cache hit").projection
            } else {
                let Some(proj) = project_smoke_voxels_into_scratch(
                    caster.origin_source,
                    caster.core_runs,
                    caster.expanded_runs,
                    basis,
                    if has_cavities { blast_holes } else { &[] },
                    if has_cavities { bullet_tunnels } else { &[] },
                    &mut self.smoke_core_grid,
                    &mut self.smoke_expanded_grid,
                    &mut self.smoke_tile_scratch,
                ) else {
                    self.smoke_tiles[layer] = None;
                    continue;
                };
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.smoke_atlas_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer as u32,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &self.smoke_tile_scratch,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(SMOKE_SHADOW_TILE_EDGE * SMOKE_SHADOW_CHANNELS as u32),
                        rows_per_image: Some(SMOKE_SHADOW_TILE_EDGE),
                    },
                    wgpu::Extent3d {
                        width: SMOKE_SHADOW_TILE_EDGE,
                        height: SMOKE_SHADOW_TILE_EDGE,
                        depth_or_array_layers: 1,
                    },
                );
                self.smoke_tiles[layer] = Some(SmokeShadowTileSlot {
                    id: caster.id,
                    revision: caster.revision,
                    carved: has_cavities,
                    projection: proj,
                });
                proj
            };

            let src = Vec3::from_array(caster.origin_source);
            let op = caster.opacity.clamp(0.0, 1.0);
            rects[count] = [
                self.smoke_voxel_u.dot(src) + projection.minimum[0],
                self.smoke_voxel_v.dot(src) + projection.minimum[1],
                projection.inverse_span[0],
                projection.inverse_span[1],
            ];
            depths[count] = [
                self.smoke_voxel_sun_src.dot(src) + projection.minimum[2],
                projection.inverse_span[2],
                op * op * rank_weight,
                layer as f32,
            ];
            count += 1;
        }

        self.active_smoke_voxel_count = count;
        self.uniforms.smoke_shadow_u = [
            self.smoke_voxel_u.x,
            self.smoke_voxel_u.y,
            self.smoke_voxel_u.z,
            count as f32,
        ];
        self.uniforms.smoke_shadow_v = [
            self.smoke_voxel_v.x,
            self.smoke_voxel_v.y,
            self.smoke_voxel_v.z,
            0.0,
        ];
        self.uniforms.smoke_shadow_sun = [
            self.smoke_voxel_sun_src.x,
            self.smoke_voxel_sun_src.y,
            self.smoke_voxel_sun_src.z,
            0.0,
        ];
        self.uniforms.smoke_shadow_rects = rects;
        self.uniforms.smoke_shadow_depths = depths;
        queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
        count
    }

    /// Computes texel-snapped sun cascade frustums, checks static-world depth cache validity,
    /// selects up to 4 local shadow-casting lights, selects up to 4 combat point lights, and
    /// uploads all uniforms and smoke caster instances to the GPU.
    pub fn prepare_frame(
        &mut self,
        queue: &wgpu::Queue,
        input: &ShadowFrameInput<'_>,
    ) -> ShadowFrameReport {
        let sun_len_sq = input.sun_dir.length_squared();
        let sun_casts = input.sun_shadow.is_none_or(|s| s.cast_shadows);
        let sun_valid = input.quality != ShadowQuality::Off
            && sun_casts
            && sun_len_sq.is_finite()
            && sun_len_sq >= SUN_DIR_LEN_SQ_EPS;

        let sun_dir = if sun_valid {
            input.sun_dir / sun_len_sq.sqrt()
        } else {
            Vec3::Y
        };
        let (right, up) = build_light_basis(sun_dir);

        let angular_deg = input
            .sun_shadow
            .map_or(SUN_DEFAULT_ANGULAR_DIAMETER_DEG, |s| s.angular_diameter)
            .clamp(0.05, 10.0);
        let penumbra_world =
            SUN_PENUMBRA_CASTER_DISTANCE * (angular_deg * std::f32::consts::PI / 360.0).tan();

        let active_cascades = if !sun_valid {
            0
        } else if input.quality == ShadowQuality::Fast {
            1
        } else {
            2
        };
        self.sun_enabled = sun_valid;
        self.active_sun_cascades = active_cascades;

        let near_dist = input
            .near_receiver_distance
            .max(input.camera_near + 8.0)
            .min(input.camera_far);
        let far_dist = input
            .far_receiver_distance
            .max(near_dist + 32.0)
            .min(input.camera_far);
        let cascade_distances = [near_dist, far_dist];

        let mut static_redraw_needed = [false; 2];

        for c in 0..active_cascades {
            let (recv_min, recv_max) = fit_receiver_bounds(
                input.camera,
                input.camera_near,
                cascade_distances[c],
                right,
                up,
                sun_dir,
            );
            let cascade = &mut self.cascades[c];
            let cache_hit = cascade.static_valid
                && cascade.cached_map_generation == input.map_generation
                && cascade.cached_sun_dir.distance_squared(sun_dir) < 1e-8
                && cascade.cached_clip_plane == input.clip_plane
                && aabb_contains(
                    cascade.cached_receiver_min,
                    cascade.cached_receiver_max,
                    recv_min,
                    recv_max,
                );

            if cache_hit {
                cascade.needs_static_redraw = false;
                static_redraw_needed[c] = false;
            } else {
                let fitted = fit_texel_snapped_cascade(
                    cascade.size,
                    recv_min,
                    recv_max,
                    right,
                    up,
                    sun_dir,
                );
                cascade.static_valid = false;
                cascade.combined_is_static = false;
                cascade.needs_static_redraw = true;
                cascade.cached_receiver_min = fitted.cached_min;
                cascade.cached_receiver_max = fitted.cached_max;
                cascade.cached_sun_dir = sun_dir;
                cascade.cached_clip_plane = input.clip_plane;
                cascade.cached_map_generation = input.map_generation;
                cascade.light_view_proj = fitted.light_view_proj;
                cascade.shadow_matrix = fitted.shadow_matrix;
                cascade.texel_world = fitted.texel_world;
                cascade.depth_range = fitted.depth_range;
                static_redraw_needed[c] = true;
            }

            let pass_u = ShadowPassUniforms {
                light_view_proj: cascade.light_view_proj.to_cols_array_2d(),
                clip_plane: input.clip_plane,
                light_dir_flags: [sun_dir.x, sun_dir.y, sun_dir.z, 1.0],
            };
            queue.write_buffer(&self.sun_pass_uniform_bufs[c], 0, bytemuck::bytes_of(&pass_u));
        }

        // Local 2x2 512px dynamic shadow atlas selection.
        self.local_slots = [LocalShadowSlotState::default(); MAX_LOCAL_SHADOW_SLOTS];
        let local_enabled = input.quality != ShadowQuality::Off && input.enable_local_shadows;
        let selected_local = if local_enabled && !input.local_lights.is_empty() {
            select_local_shadow_lights(
                input.local_lights,
                input.camera.eye,
                input.dynamic_casters,
            )
        } else {
            Vec::new()
        };
        self.active_local_count = selected_local.len();
        for (slot, cand) in selected_local.into_iter().enumerate() {
            self.local_slots[slot] = cand;
            let pass_u = ShadowPassUniforms {
                light_view_proj: cand.light_view_proj.to_cols_array_2d(),
                clip_plane: [0.0, -1.0, 0.0, 1e9],
                light_dir_flags: [cand.light_dir.x, cand.light_dir.y, cand.light_dir.z, 0.0],
            };
            queue.write_buffer(
                &self.local_pass_uniform_bufs[slot],
                0,
                bytemuck::bytes_of(&pass_u),
            );
        }

        // Select up to 4 closest active combat dynamic point lights.
        let selected_points = select_dynamic_point_lights(input.point_lights, input.camera.eye);

        // Pack up to 16 volumetric smoke shadow spheres for analytic fallback (when voxel atlas is inactive).
        let mut smoke_pos_radius = [[0.0_f32; 4]; MAX_SMOKE_SHADOW_CASTERS];
        let mut smoke_opacities = [[0.0_f32; 4]; 4];
        let mut smoke_count = 0usize;
        for sphere in input.smoke_spheres {
            if smoke_count >= MAX_SMOKE_SHADOW_CASTERS {
                break;
            }
            if !sphere.radius.is_finite()
                || sphere.radius <= 1.0
                || !sphere.opacity.is_finite()
                || sphere.opacity <= 0.02
            {
                continue;
            }
            let opacity = sphere.opacity.clamp(0.0, 1.0);
            smoke_pos_radius[smoke_count] = [
                sphere.center.x,
                sphere.center.y,
                sphere.center.z,
                sphere.radius,
            ];
            smoke_opacities[smoke_count / 4][smoke_count % 4] = opacity;
            smoke_count += 1;
        }

        // Preserve any active voxel-projected smoke shadow uniforms unless sun shadows are disabled.
        let (smoke_shadow_u, smoke_shadow_v, smoke_shadow_sun, smoke_shadow_rects, smoke_shadow_depths) =
            if sun_valid {
                (
                    self.uniforms.smoke_shadow_u,
                    self.uniforms.smoke_shadow_v,
                    self.uniforms.smoke_shadow_sun,
                    self.uniforms.smoke_shadow_rects,
                    self.uniforms.smoke_shadow_depths,
                )
            } else {
                self.active_smoke_voxel_count = 0;
                (
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
                    [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
                )
            };

        // Assemble final `ShadowSystemUniforms`.
        let view_r2 = input.camera.view.row(2);
        let sun_view_depth = [-view_r2.x, -view_r2.y, -view_r2.z, -view_r2.w];
        let (crossfade_start, crossfade_end) = if active_cascades >= 2 {
            ((near_dist - SUN_CASCADE_CROSSFADE).max(0.0), near_dist)
        } else {
            (0.0, 0.0)
        };

        let mut local_matrices = [Mat4::IDENTITY.to_cols_array_2d(); MAX_LOCAL_SHADOW_SLOTS];
        let mut local_slots = [-1_i32; MAX_LOCAL_SHADOW_SLOTS];
        for (i, slot) in self.local_slots.iter().enumerate() {
            local_matrices[i] = slot.shadow_matrix.to_cols_array_2d();
            local_slots[i] = slot.light_index;
        }

        let mut point_pos_radius = [[0.0_f32; 4]; MAX_DYNAMIC_POINT_LIGHTS];
        let mut point_color_intensity = [[0.0_f32; 4]; MAX_DYNAMIC_POINT_LIGHTS];
        for (i, pt) in selected_points.iter().enumerate() {
            point_pos_radius[i] = [pt.position.x, pt.position.y, pt.position.z, pt.radius];
            point_color_intensity[i] = [pt.color.x, pt.color.y, pt.color.z, pt.intensity];
        }

        let mode_f32 = if sun_valid {
            input.quality.mode_f32()
        } else {
            0.0
        };

        self.uniforms = ShadowSystemUniforms {
            sun_cascade_matrices: [
                self.cascades[0].shadow_matrix.to_cols_array_2d(),
                self.cascades[1].shadow_matrix.to_cols_array_2d(),
            ],
            sun_cascade_params: [
                [
                    self.cascades[0].texel_world,
                    self.cascades[0].texel_world / self.cascades[0].depth_range.max(1.0),
                    1.0,
                    SUN_CASCADE_0_SIZE as f32,
                ],
                [
                    self.cascades[1].texel_world,
                    self.cascades[1].texel_world / self.cascades[1].depth_range.max(1.0),
                    SUN_CASCADE_1_SIZE as f32 / SUN_CASCADE_0_SIZE as f32,
                    SUN_CASCADE_1_SIZE as f32,
                ],
            ],
            sun_dir_penumbra: [sun_dir.x, sun_dir.y, sun_dir.z, penumbra_world],
            sun_right_mode: [right.x, right.y, right.z, mode_f32],
            sun_up_local_count: [up.x, up.y, up.z, self.active_local_count as f32],
            sun_view_depth,
            sun_crossfade_counts: [
                crossfade_start,
                crossfade_end,
                selected_points.len() as f32,
                smoke_count as f32,
            ],
            local_matrices,
            local_tiles: LOCAL_ATLAS_TILES,
            local_slots,
            local_atlas_params: [
                1.0 / LOCAL_SHADOW_ATLAS_SIZE as f32,
                LOCAL_SHADOW_ATLAS_SIZE as f32,
                0.0,
                0.0,
            ],
            point_pos_radius,
            point_color_intensity,
            smoke_pos_radius,
            smoke_opacities,
            smoke_shadow_u,
            smoke_shadow_v,
            smoke_shadow_sun,
            smoke_shadow_rects,
            smoke_shadow_depths,
        };
        queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));

        ShadowFrameReport {
            sun_enabled: sun_valid,
            active_cascades,
            static_redraw_needed,
            local_shadow_count: self.active_local_count,
            local_light_indices: local_slots,
            point_light_count: selected_points.len(),
            smoke_sphere_count: smoke_count,
        }
    }

    /// Renders active sun cascades using the static-world depth cache plus dynamic props,
    /// skinned actors, and volumetric smoke casters.
    pub fn render_sun_cascades(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        static_batches: &[GpuBatch],
        dynamic_props: &[GpuDynamicProp],
        actors: Option<ShadowActorRenderList<'_>>,
    ) {
        if !self.sun_enabled || self.active_sun_cascades == 0 {
            return;
        }
        let has_dynamic_props = dynamic_props.iter().any(|p| p.visible && !p.batches.is_empty());
        let has_actors = actors.is_some_and(|a| !a.draws.is_empty());
        let has_dynamic = has_dynamic_props || has_actors;

        for c in 0..self.active_sun_cascades {
            let size = self.cascades[c].size;
            let redraw_static = self.cascades[c].needs_static_redraw;
            let combined_is_static = self.cascades[c].combined_is_static;

            if !redraw_static && !has_dynamic && combined_is_static {
                continue;
            }

            // 1. Redraw static-world depth cache only when invalidated.
            if redraw_static {
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(if c == 0 {
                            "shadow-sun-static-cascade0"
                        } else {
                            "shadow-sun-static-cascade1"
                        }),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.static_sun_depth_layer_views[c],
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_viewport(0.0, 0.0, size as f32, size as f32, 0.0, 1.0);
                    pass.set_scissor_rect(0, 0, size, size);
                    draw_map_shadow_batches(
                        &mut pass,
                        &self.map_opaque_pipeline,
                        &self.map_cutout_pipeline,
                        &self.sun_pass_bgs[c],
                        static_batches,
                    );
                }
                self.cascades[c].static_valid = true;
                self.cascades[c].needs_static_redraw = false;
                self.cascades[c].combined_is_static = false;
            }

            // 2. Hardware DMA copy cached static depth into active cascade layer.
            // WebGPU/Vulkan requires full-subresource extents when copying Depth32Float textures.
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.static_sun_depth_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: c as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.sun_depth_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: c as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: SUN_CASCADE_0_SIZE,
                    height: SUN_CASCADE_0_SIZE,
                    depth_or_array_layers: 1,
                },
            );

            // 3. Composite dynamic props, skinned actors, and smoke clouds on top of static depth.
            if has_dynamic {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if c == 0 {
                        "shadow-sun-dynamic-cascade0"
                    } else {
                        "shadow-sun-dynamic-cascade1"
                    }),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.sun_depth_layer_views[c],
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_viewport(0.0, 0.0, size as f32, size as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, size, size);

                for prop in dynamic_props {
                    if prop.visible && !prop.batches.is_empty() {
                        draw_map_shadow_batches(
                            &mut pass,
                            &self.map_opaque_pipeline,
                            &self.map_cutout_pipeline,
                            &self.sun_pass_bgs[c],
                            &prop.batches,
                        );
                    }
                }
                if let Some(actor_list) = actors {
                    draw_actor_shadow_list(
                        &mut pass,
                        &self.actor_cutout_pipeline,
                        &self.sun_pass_bgs[c],
                        actor_list,
                    );
                }
                self.cascades[c].combined_is_static = false;
            } else {
                self.cascades[c].combined_is_static = true;
            }
        }
    }

    /// Renders up to 4 selected local shadow-casting lights into the 2×2 512px depth atlas.
    pub fn render_local_atlas(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        static_batches: &[GpuBatch],
        dynamic_props: &[GpuDynamicProp],
        actors: Option<ShadowActorRenderList<'_>>,
    ) {
        if self.active_local_count == 0 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow-local-2x2-atlas-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.local_depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });

        for (slot, &(vx, vy)) in LOCAL_ATLAS_VIEWPORTS
            .iter()
            .enumerate()
            .take(self.active_local_count)
        {
            let tile = LOCAL_SHADOW_TILE_SIZE;
            pass.set_viewport(vx as f32, vy as f32, tile as f32, tile as f32, 0.0, 1.0);
            pass.set_scissor_rect(vx, vy, tile, tile);

            if !static_batches.is_empty() {
                draw_map_shadow_batches(
                    &mut pass,
                    &self.map_opaque_pipeline,
                    &self.map_cutout_pipeline,
                    &self.local_pass_bgs[slot],
                    static_batches,
                );
            }
            for prop in dynamic_props {
                if prop.visible && !prop.batches.is_empty() {
                    draw_map_shadow_batches(
                        &mut pass,
                        &self.map_opaque_pipeline,
                        &self.map_cutout_pipeline,
                        &self.local_pass_bgs[slot],
                        &prop.batches,
                    );
                }
            }
            if let Some(actor_list) = actors {
                draw_actor_shadow_list(
                    &mut pass,
                    &self.actor_cutout_pipeline,
                    &self.local_pass_bgs[slot],
                    actor_list,
                );
            }
        }
    }

    /// Convenience helper invoking both [`Self::render_sun_cascades`] and
    /// [`Self::render_local_atlas`] for a loaded [`GpuMapScene`] and optional skinned actors.
    pub fn render_map_shadows(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        map: Option<&GpuMapScene>,
        actors: Option<ShadowActorRenderList<'_>>,
    ) {
        let (static_batches, dynamic_props) = map.map_or((&[][..], &[][..]), |m| {
            (m.world_batches.as_slice(), m.dynamic_props.as_slice())
        });
        self.render_sun_cascades(encoder, static_batches, dynamic_props, actors);
        // Local lights in Source 2 already have baked static shadows in the map lightmap, so
        // dynamic props + posed actors cast into the 2x2 local atlas without redrawing static world.
        self.render_local_atlas(encoder, &[], dynamic_props, actors);
    }
}

fn draw_map_shadow_batches<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    opaque_pipeline: &'a wgpu::RenderPipeline,
    cutout_pipeline: &'a wgpu::RenderPipeline,
    pass_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
) {
    let mut current_cutout: Option<bool> = None;
    for batch in batches {
        if batch.overlay || batch.index_count == 0 {
            continue;
        }
        let is_cutout = match batch.material.bucket {
            ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront | DrawBucket::OpaqueDouble) => {
                false
            }
            ExtendedDrawBucket::Standard(DrawBucket::CutoutFront | DrawBucket::CutoutDouble)
            | ExtendedDrawBucket::CutoutA2CFront
            | ExtendedDrawBucket::CutoutA2CDouble => true,
            ExtendedDrawBucket::Standard(
                DrawBucket::Blend | DrawBucket::Additive | DrawBucket::Multiply | DrawBucket::Mod2x,
            )
            | ExtendedDrawBucket::Water
            | ExtendedDrawBucket::Glass => continue,
        };
        if current_cutout != Some(is_cutout) {
            pass.set_pipeline(if is_cutout {
                cutout_pipeline
            } else {
                opaque_pipeline
            });
            pass.set_bind_group(0, pass_bg, &[]);
            current_cutout = Some(is_cutout);
        }
        pass.set_bind_group(1, &batch.material.bind_group, &[]);
        pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
        pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..batch.index_count, 0, 0..1);
    }
}

fn draw_actor_shadow_list<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipeline: &'a wgpu::RenderPipeline,
    pass_bg: &'a wgpu::BindGroup,
    actor_list: ShadowActorRenderList<'a>,
) {
    if actor_list.draws.is_empty() {
        return;
    }
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, pass_bg, &[]);
    pass.set_bind_group(1, actor_list.skin_bg, &[]);
    for queued in actor_list.draws {
        let model = queued.model;
        pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
        pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for draw in &model.draws {
            if draw.additive || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend {
                continue;
            }
            pass.set_bind_group(2, &draw.material_bg, &[]);
            pass.draw_indexed(
                draw.first_index..draw.first_index + draw.index_count,
                0,
                queued.base_slot..queued.base_slot + 1,
            );
        }
    }
}

/// Right-handed orthographic projection mapping `[near, far]` along `-Z` into `wgpu`/Vulkan `[0, 1]` depth.
#[inline]
fn orthographic_rh(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let rml = 1.0 / (right - left);
    let tmb = 1.0 / (top - bottom);
    let fmn = 1.0 / (far - near);
    Mat4::from_cols(
        Vec4::new(2.0 * rml, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 * tmb, 0.0, 0.0),
        Vec4::new(0.0, 0.0, -fmn, 0.0),
        Vec4::new(-(right + left) * rml, -(top + bottom) * tmb, -near * fmn, 1.0),
    )
}

/// Builds an orthonormal right-handed light basis `(right, up)` for unit `sun_dir` (pointing toward sun).
#[inline]
fn build_light_basis(sun_dir: Vec3) -> (Vec3, Vec3) {
    let ref_up = if sun_dir.y.abs() > SUN_UP_POLE_THRESHOLD {
        Vec3::X
    } else {
        Vec3::Y
    };
    let right = ref_up.cross(sun_dir).normalize_or_zero();
    let up = sun_dir.cross(right).normalize_or_zero();
    (right, up)
}

#[inline]
fn to_light_space(p: Vec3, right: Vec3, up: Vec3, sun_dir: Vec3) -> Vec3 {
    Vec3::new(p.dot(right), p.dot(up), p.dot(sun_dir))
}

#[inline]
fn aabb_contains(outer_min: Vec3, outer_max: Vec3, inner_min: Vec3, inner_max: Vec3) -> bool {
    outer_min.x <= inner_min.x
        && outer_min.y <= inner_min.y
        && outer_min.z <= inner_min.z
        && inner_max.x <= outer_max.x
        && inner_max.y <= outer_max.y
        && inner_max.z <= outer_max.z
}

/// Fits the light-space AABB enclosing the camera frustum slice `[near, far]`.
fn fit_receiver_bounds(
    camera: &CameraMatrices,
    near: f32,
    far: f32,
    right: Vec3,
    up: Vec3,
    sun_dir: Vec3,
) -> (Vec3, Vec3) {
    let inv_proj = camera.proj.inverse();
    let inv_view = camera.view.inverse();
    let safe_near = near.max(0.5);
    let safe_far = far.max(safe_near + 1.0);

    let mut min_pt = Vec3::splat(f32::INFINITY);
    let mut max_pt = Vec3::splat(f32::NEG_INFINITY);

    for ny in [-1.0_f32, 1.0] {
        for nx in [-1.0_f32, 1.0] {
            let corner_ray = inv_proj.project_point3(Vec3::new(nx, ny, 0.0));
            let ray_z = if corner_ray.z.abs() > 1e-6 {
                corner_ray.z
            } else {
                -safe_near
            };
            for dist in [safe_near, safe_far] {
                let view_pt = corner_ray * (-dist / ray_z);
                let world_pt = inv_view.transform_point3(view_pt);
                let light_pt = to_light_space(world_pt, right, up, sun_dir);
                min_pt = min_pt.min(light_pt);
                max_pt = max_pt.max(light_pt);
            }
        }
    }
    (min_pt, max_pt)
}

#[derive(Debug, Clone, Copy)]
struct FittedCascade {
    light_view_proj: Mat4,
    shadow_matrix: Mat4,
    texel_world: f32,
    depth_range: f32,
    cached_min: Vec3,
    cached_max: Vec3,
}

/// Computes a texel-snapped orthographic cascade frustum and cached interior receiver bounds
/// matching `968dc392:playerSunShadows.ts:fitShadowCamera`.
fn fit_texel_snapped_cascade(
    cascade_size: u32,
    recv_min: Vec3,
    recv_max: Vec3,
    right: Vec3,
    up: Vec3,
    sun_dir: Vec3,
) -> FittedCascade {
    let span = (recv_max.x - recv_min.x).max(recv_max.y - recv_min.y).max(1.0);
    let extent = ((span * (1.0 + 2.0 * SUN_CACHE_MARGIN) + 2.0 * SUN_CASCADE_PADDING)
        / SUN_CASCADE_EXTENT_STEP)
        .ceil()
        .max(1.0)
        * SUN_CASCADE_EXTENT_STEP;

    let texel = extent / cascade_size as f32;
    let cx = (f32::midpoint(recv_min.x, recv_max.x) / texel).round() * texel;
    let cy = (f32::midpoint(recv_min.y, recv_max.y) / texel).round() * texel;

    let depth_margin =
        SUN_CASCADE_PADDING + (recv_max.z - recv_min.z + SUN_SHADOW_REACH) * SUN_CACHE_MARGIN;
    let cz = recv_max.z + depth_margin + SUN_SHADOW_REACH;
    let near = SUN_CAMERA_NEAR;
    let far = (cz - recv_min.z + depth_margin).max(near + 16.0);
    let depth_range = far - near;

    let cam_world = right * cx + up * cy + sun_dir * cz;
    let view = look_at_rh(cam_world, cam_world - sun_dir, up);
    let half = extent * 0.5;
    let proj = orthographic_rh(-half, half, -half, half, near, far);
    let light_view_proj = proj * view;
    let shadow_matrix = CLIP_TO_TEX_WGPU * light_view_proj;

    // Keep cached receiver box inset from fade borders and preserve upstream shadow reach.
    let interior = extent * (0.5 - SUN_XY_FADE) - texel;
    let depth_inset = depth_range * SUN_DEPTH_FADE + texel;
    let cached_min = Vec3::new(cx - interior, cy - interior, cz - far + depth_inset);
    let cached_max = Vec3::new(
        cx + interior,
        cy + interior,
        cz - near - SUN_SHADOW_REACH.max(depth_inset),
    );

    FittedCascade {
        light_view_proj,
        shadow_matrix,
        texel_world: texel,
        depth_range,
        cached_min,
        cached_max,
    }
}

/// Computes perspective FOV in degrees for a Source 2 local light (matching `playerLocalShadows.ts`).
fn local_light_fov_deg(light: &NativeLocalLight) -> f32 {
    match light.kind {
        NativeLocalLightKind::Omni => LOCAL_OMNI_FOV_DEG,
        NativeLocalLightKind::Rect => LOCAL_RECT_FOV_DEG,
        NativeLocalLightKind::Spot => {
            let outer = light.shape_size.outer_angle;
            let raw = if outer > 0.0 {
                outer * 2.0
            } else {
                LOCAL_SPOT_DEFAULT_FOV_DEG
            };
            raw.clamp(LOCAL_SPOT_MIN_FOV_DEG, LOCAL_SPOT_MAX_FOV_DEG)
        }
        NativeLocalLightKind::Barn => {
            let s = &light.shape_size;
            let scale = 1.0 + light.range * s.inverse_near.max(0.0);
            let half_w = s.width * 0.5 * scale + s.shear[0].abs();
            let half_h = s.height * 0.5 * scale + s.shear[1].abs();
            let half_span = half_w.max(half_h);
            if half_span <= 0.0 || light.range <= 0.0 {
                LOCAL_OMNI_FOV_DEG
            } else {
                (2.0 * (half_span / light.range).atan())
                    .to_degrees()
                    .clamp(LOCAL_BARN_MIN_FOV_DEG, LOCAL_BARN_MAX_FOV_DEG)
            }
        }
    }
}

/// Checks whether a world-space caster sphere overlaps a local light's Source-space illumination box.
fn point_in_illumination_box(
    world_pos: Vec3,
    radius: f32,
    illum: Option<[[f32; 4]; 3]>,
) -> bool {
    let Some(rows) = illum else {
        return true;
    };
    // Invert `source_to_world(x, y, z) = (x, z, -y)` back to Source `(x, -z, y)`.
    let sx = world_pos.x;
    let sy = -world_pos.z;
    let sz = world_pos.y;
    for row in rows {
        let v = row[0] * sx + row[1] * sy + row[2] * sz + row[3];
        let row_scale = (row[0] * row[0] + row[1] * row[1] + row[2] * row[2]).sqrt();
        let pad = radius * row_scale;
        if v.abs() > 1.0 + pad {
            return false;
        }
    }
    true
}

/// Selects up to 4 most influential shadow-casting local lights around active casters / camera.
fn select_local_shadow_lights(
    lights: &[NativeLocalLight],
    camera_eye: Vec3,
    casters: &[ShadowCasterBounds],
) -> Vec<LocalShadowSlotState> {
    struct Candidate<'a> {
        light_index: usize,
        light: &'a NativeLocalLight,
        position: Vec3,
        has_baked_shadow: bool,
        is_directional: bool,
        min_distance_sq: f32,
        priority: i32,
        centroid: Vec3,
    }

    let mut candidates = Vec::new();
    for (idx, light) in lights.iter().enumerate() {
        if !light.range.is_finite() || light.range <= 1.0 {
            continue;
        }
        let position = source_to_world(light.position);
        let is_directional = light.kind != NativeLocalLightKind::Omni;
        let light_dir = if is_directional {
            let d = source_dir_to_world(light.direction);
            if d.length_squared() < SUN_DIR_LEN_SQ_EPS {
                continue;
            }
            d
        } else {
            Vec3::NEG_Y
        };

        let spot_cos = if light.kind == NativeLocalLightKind::Spot
            && light.shape_size.outer_angle < LOCAL_FULL_CONE_DEG
        {
            light
                .shape_size
                .outer_angle
                .min(LOCAL_SPOT_CULL_MAX_DEG)
                .to_radians()
                .cos()
        } else {
            -1.0
        };

        let mut min_distance_sq = f32::INFINITY;
        let mut weight_sum = 0.0_f32;
        let mut centroid = Vec3::ZERO;

        if casters.is_empty() {
            // Camera-proximity fallback when no explicit player casters are provided.
            let d2 = position.distance_squared(camera_eye);
            let max_reach = light.range + 512.0;
            if d2 <= max_reach * max_reach {
                min_distance_sq = d2;
                centroid = camera_eye;
                weight_sum = 1.0;
            }
        } else {
            for caster in casters {
                let to_caster = caster.center - position;
                let dist_sq = to_caster.length_squared();
                let max_reach = light.range + caster.radius;
                if dist_sq > max_reach * max_reach {
                    continue;
                }
                if !point_in_illumination_box(caster.center, caster.radius, light.illumination) {
                    continue;
                }
                let dist = dist_sq.sqrt();
                if is_directional && dist > caster.radius {
                    let forward = to_caster.dot(light_dir);
                    if forward + caster.radius <= 0.0 {
                        continue;
                    }
                    if spot_cos > -1.0 && forward < dist * spot_cos - caster.radius {
                        continue;
                    }
                }
                if dist_sq < min_distance_sq {
                    min_distance_sq = dist_sq;
                }
                let w = 1.0 / (1.0 + dist / light.range);
                centroid += caster.center * w;
                weight_sum += w;
            }
        }

        if weight_sum <= 0.0 {
            continue;
        }
        centroid /= weight_sum;

        candidates.push(Candidate {
            light_index: idx,
            light,
            position,
            has_baked_shadow: light.baked_shadow_index.is_some(),
            is_directional,
            min_distance_sq,
            priority: light.priority.unwrap_or(0),
            centroid,
        });
    }

    candidates.sort_by(|a, b| {
        b.has_baked_shadow
            .cmp(&a.has_baked_shadow)
            .then_with(|| b.is_directional.cmp(&a.is_directional))
            .then_with(|| a.min_distance_sq.total_cmp(&b.min_distance_sq))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.light_index.cmp(&b.light_index))
    });

    candidates
        .into_iter()
        .take(MAX_LOCAL_SHADOW_SLOTS)
        .map(|cand| {
            let dir = if cand.light.kind == NativeLocalLightKind::Omni {
                let d = cand.centroid - cand.position;
                if d.length_squared() < 1e-6 {
                    Vec3::NEG_Y
                } else {
                    d.normalize()
                }
            } else {
                let d = source_dir_to_world(cand.light.direction);
                if d.length_squared() < 1e-6 {
                    Vec3::NEG_Y
                } else {
                    d
                }
            };
            let up = if dir.y.abs() > LOCAL_UP_POLE_THRESHOLD {
                Vec3::X
            } else {
                Vec3::Y
            };
            let fov_rad = local_light_fov_deg(cand.light).to_radians();
            let near = (cand.light.range * LOCAL_NEAR_RANGE_SCALE).clamp(LOCAL_MIN_NEAR, LOCAL_MAX_NEAR);
            let far = cand.light.range.max(near + LOCAL_MIN_FAR_MARGIN);
            let view = look_at_rh(cand.position, cand.position + dir, up);
            let proj = perspective_rh(fov_rad, 1.0, near, far);
            let light_view_proj = proj * view;
            let shadow_matrix = CLIP_TO_TEX_WGPU * light_view_proj;

            LocalShadowSlotState {
                light_index: cand.light_index as i32,
                light_view_proj,
                shadow_matrix,
                light_dir: dir,
            }
        })
        .collect()
}

/// Selects up to 4 nearest active combat point lights around `camera_eye`.
fn select_dynamic_point_lights(
    lights: &[DynamicPointLight],
    camera_eye: Vec3,
) -> Vec<DynamicPointLight> {
    let mut active: Vec<(f32, DynamicPointLight)> = lights
        .iter()
        .copied()
        .filter(|l| {
            l.radius.is_finite()
                && l.radius > 0.1
                && l.intensity.is_finite()
                && l.intensity > 0.001
        })
        .map(|l| (l.position.distance_squared(camera_eye), l))
        .collect();
    active.sort_by(|a, b| a.0.total_cmp(&b.0));
    active
        .into_iter()
        .take(MAX_DYNAMIC_POINT_LIGHTS)
        .map(|(_, l)| l)
        .collect()
}

/// Builds the orthonormal `(u, v)` Source-space basis perpendicular to unit `sun_src`
/// matching `968dc392:smokeSunShadows.ts::SmokeSunShadows::setSun`.
pub fn build_smoke_shadow_basis(sun_src: Vec3) -> (Vec3, Vec3) {
    let sun = sun_src.normalize_or_zero();
    let vertical = sun.z.abs() > SMOKE_PROJ_VERTICAL_SUN_DOT_THRESHOLD;
    let ref_axis = if vertical { Vec3::X } else { Vec3::Z };
    let u = ref_axis.cross(sun).normalize();
    let v = sun.cross(u).normalize();
    (u, v)
}

/// Projects a 32³ volumetric smoke voxel field along `sun_dir_world` into a `48 × 48 × 2ch`
/// (`Rg8Unorm`) shadow tile matching `968dc392:smokeSunShadows.ts::projectVoxels` 1:1.
///
/// Returns `None` if `core_runs` has no occupied voxels or `sun_dir_world` is degenerate.
pub fn project_smoke_voxels_to_tile(
    origin_source: [f32; 3],
    core_runs: &[SmokeVoxelRun],
    expanded_runs: &[SmokeVoxelRun],
    sun_dir_world: Vec3,
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
) -> Option<(SmokeVoxelShadowProjection, Vec<u8>)> {
    let sun_len_sq = sun_dir_world.length_squared();
    if !sun_len_sq.is_finite() || sun_len_sq < SUN_DIR_LEN_SQ_EPS || core_runs.is_empty() {
        return None;
    }
    let sun_w = sun_dir_world / sun_len_sq.sqrt();
    let sun_src = Vec3::new(sun_w.x, -sun_w.z, sun_w.y).normalize();
    let (u, v) = build_smoke_shadow_basis(sun_src);
    let voxels = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    let mut core_grid = vec![0.0_f32; voxels];
    let mut expanded_grid = vec![0.0_f32; voxels];
    let mut pixels = vec![0u8; SMOKE_SHADOW_TILE_BYTES];
    let proj = project_smoke_voxels_into_scratch(
        origin_source,
        core_runs,
        expanded_runs,
        [u, v, sun_src],
        blast_holes,
        bullet_tunnels,
        &mut core_grid,
        &mut expanded_grid,
        &mut pixels,
    )?;
    Some((proj, pixels))
}

#[derive(Debug, Clone, Copy)]
struct SmokeVoxelBounds {
    minimum: [f32; 3],
    maximum: [f32; 3],
    min_x: f32,
    min_y: f32,
    min_z: f32,
    max_x: f32,
    max_y: f32,
    max_z: f32,
    shadow_density: f32,
}

fn fit_smoke_shadow_bounds(
    runs: &[SmokeVoxelRun],
    basis: [Vec3; 3],
) -> Option<SmokeVoxelBounds> {
    let edge = SMOKE_GRID_EDGE;
    let midpoint = (edge as f32 - 1.0) * 0.5;
    let mut minimum = [f32::INFINITY; 3];
    let mut maximum = [f32::NEG_INFINITY; 3];
    let mut min_x = edge;
    let mut min_y = edge;
    let mut min_z = edge;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut max_z = 0usize;
    let mut mass = 0.0_f32;
    let mut any = false;

    for run in runs {
        if run.length == 0 || run.density == 0 {
            continue;
        }
        any = true;
        mass += f32::from(run.length) * (f32::from(run.density) / 255.0);
        let start = usize::from(run.start);
        let end = (start + usize::from(run.length)).min(edge * edge * edge);
        let mut from = start;
        while from < end {
            let row = from / edge;
            let after_row = (row + 1) * edge;
            let to = end.min(after_row);
            let first_x = from % edge;
            let last_x = (to - 1) % edge;
            let y = row % edge;
            let z = row / edge;
            min_x = min_x.min(first_x);
            max_x = max_x.max(last_x + 1);
            min_y = min_y.min(y);
            max_y = max_y.max(y + 1);
            min_z = min_z.min(z);
            max_z = max_z.max(z + 1);
            let fy = y as f32 - midpoint;
            let fz = z as f32 - midpoint;
            let fx0 = first_x as f32 - midpoint;
            let fx1 = last_x as f32 - midpoint;
            for i in 0..3 {
                let axis = basis[i];
                let first = fx0 * axis.x + fy * axis.y + fz * axis.z;
                let last = fx1 * axis.x + fy * axis.y + fz * axis.z;
                minimum[i] = minimum[i].min(first).min(last);
                maximum[i] = maximum[i].max(first).max(last);
            }
            from = to;
        }
    }

    if !any {
        return None;
    }

    for i in 0..3 {
        let axis = basis[i];
        let reach = axis.x.abs() + axis.y.abs() + axis.z.abs();
        minimum[i] -= reach;
        maximum[i] += reach;
    }

    Some(SmokeVoxelBounds {
        minimum,
        maximum,
        min_x: (min_x as f32 - 0.5).max(0.0),
        min_y: (min_y as f32 - 0.5).max(0.0),
        min_z: (min_z as f32 - 0.5).max(0.0),
        max_x: (max_x as f32 + 0.5).min(edge as f32),
        max_y: (max_y as f32 + 0.5).min(edge as f32),
        max_z: (max_z as f32 + 0.5).min(edge as f32),
        shadow_density: mass,
    })
}

fn fill_smoke_voxel_grid(grid: &mut [f32], runs: &[SmokeVoxelRun]) {
    grid.fill(0.0);
    let max_len = grid.len();
    for run in runs {
        if run.length == 0 || run.density == 0 {
            continue;
        }
        let start = usize::from(run.start).min(max_len);
        let end = (start + usize::from(run.length)).min(max_len);
        let val = f32::from(run.density);
        grid[start..end].fill(val);
    }
}

fn smoothstep_f32(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = edge1 - edge0;
    if denom.abs() <= 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn smoke_volume_intersects_cavities(
    origin_source: [f32; 3],
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
) -> bool {
    if blast_holes.is_empty() && bullet_tunnels.is_empty() {
        return false;
    }
    let half_span = (SMOKE_GRID_EDGE as f32 * SMOKE_CELL_SIZE) * 0.5;
    let center_w = source_to_world(origin_source);
    let min_w = center_w - Vec3::splat(half_span);
    let max_w = center_w + Vec3::splat(half_span);

    for hole in blast_holes {
        if hole.carve_strength() <= 0.001 || hole.radius <= 0.5 {
            continue;
        }
        let clamped = hole.position_world.clamp(min_w, max_w);
        if clamped.distance_squared(hole.position_world) <= hole.radius * hole.radius {
            return true;
        }
    }
    for tunnel in bullet_tunnels {
        if tunnel.carve_strength() <= 0.001 || tunnel.radius <= 0.5 {
            continue;
        }
        let t_min = tunnel.start_world.min(tunnel.end_world) - Vec3::splat(tunnel.radius);
        let t_max = tunnel.start_world.max(tunnel.end_world) + Vec3::splat(tunnel.radius);
        if t_max.x >= min_w.x
            && t_min.x <= max_w.x
            && t_max.y >= min_w.y
            && t_min.y <= max_w.y
            && t_max.z >= min_w.z
            && t_min.z <= max_w.z
        {
            return true;
        }
    }
    false
}

fn carve_cavities_in_smoke_grid(
    grid: &mut [f32],
    origin_source: [f32; 3],
    bounds: &SmokeVoxelBounds,
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
) {
    if blast_holes.is_empty() && bullet_tunnels.is_empty() {
        return;
    }
    let edge = SMOKE_GRID_EDGE;
    let half = edge as f32 * 0.5;
    let z0 = (bounds.min_z.floor() as usize).min(edge);
    let z1 = (bounds.max_z.ceil() as usize).min(edge);
    let y0 = (bounds.min_y.floor() as usize).min(edge);
    let y1 = (bounds.max_y.ceil() as usize).min(edge);
    let x0 = (bounds.min_x.floor() as usize).min(edge);
    let x1 = (bounds.max_x.ceil() as usize).min(edge);

    for z in z0..z1 {
        let src_z = origin_source[2] + (z as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
        let z_off = z * edge * edge;
        for y in y0..y1 {
            let src_y = origin_source[1] + (y as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
            let zy_off = z_off + y * edge;
            for x in x0..x1 {
                let val = &mut grid[zy_off + x];
                if *val <= 0.0 {
                    continue;
                }
                let src_x = origin_source[0] + (x as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
                let wp = source_to_world([src_x, src_y, src_z]);

                let mut keep = 1.0_f32;
                for hole in blast_holes {
                    let s = hole.carve_strength();
                    if s <= 0.001 || hole.radius <= 0.5 {
                        continue;
                    }
                    let dist = wp.distance(hole.position_world);
                    if dist < hole.radius {
                        let carve = smoothstep_f32(hole.radius, hole.radius * 0.35, dist) * s;
                        keep *= (1.0 - carve).max(0.0);
                    }
                }
                for tunnel in bullet_tunnels {
                    let s = tunnel.carve_strength();
                    if s <= 0.001 || tunnel.radius <= 0.5 {
                        continue;
                    }
                    let ab = tunnel.end_world - tunnel.start_world;
                    let ab_len2 = ab.length_squared().max(1e-6);
                    let t = ((wp - tunnel.start_world).dot(ab) / ab_len2).clamp(0.0, 1.0);
                    let closest = tunnel.start_world + ab * t;
                    let dist = wp.distance(closest);
                    if dist < tunnel.radius {
                        let carve = smoothstep_f32(tunnel.radius, tunnel.radius * 0.25, dist) * s;
                        keep *= (1.0 - carve).max(0.0);
                    }
                }
                *val *= keep;
            }
        }
    }
}

#[inline]
fn sample_smoke_trilinear(grid: &[f32], x: f32, y: f32, z: f32) -> f32 {
    let edge = SMOKE_GRID_EDGE as i32;
    let sx = x - 0.5;
    let sy = y - 0.5;
    let sz = z - 0.5;
    let ix = sx.floor() as i32;
    let iy = sy.floor() as i32;
    let iz = sz.floor() as i32;
    let x0 = ix.clamp(0, edge - 1) as usize;
    let x1 = (ix + 1).clamp(0, edge - 1) as usize;
    let y0 = iy.clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE;
    let y1 = (iy + 1).clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE;
    let z0 = iz.clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    let z1 = (iz + 1).clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    let fx = sx - ix as f32;
    let fy = sy - iy as f32;
    let fz = sz - iz as f32;
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let front = lerp(
        lerp(grid[z0 + y0 + x0], grid[z0 + y0 + x1], fx),
        lerp(grid[z0 + y1 + x0], grid[z0 + y1 + x1], fx),
        fy,
    );
    let back = lerp(
        lerp(grid[z1 + y0 + x0], grid[z1 + y0 + x1], fx),
        lerp(grid[z1 + y1 + x0], grid[z1 + y1 + x1], fx),
        fy,
    );
    lerp(front, back, fz) / 255.0
}

#[inline]
fn distance_to_smoke_cell_face(at: f32, direction: f32, inverse: f32) -> f32 {
    if direction == 0.0 {
        return f32::INFINITY;
    }
    let next = if direction > 0.0 {
        at.ceil() - 1.0
    } else {
        at.floor() + 1.0
    };
    (at - next) * inverse
}

#[inline]
fn to_smoke_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[allow(clippy::too_many_arguments)]
fn project_smoke_voxels_into_scratch(
    origin_source: [f32; 3],
    core_runs: &[SmokeVoxelRun],
    expanded_runs: &[SmokeVoxelRun],
    basis: [Vec3; 3],
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
    core_grid: &mut [f32],
    expanded_grid: &mut [f32],
    pixels: &mut [u8],
) -> Option<SmokeVoxelShadowProjection> {
    let mut bounds = fit_smoke_shadow_bounds(core_runs, basis)?;
    let same_channels = std::ptr::eq(core_runs.as_ptr(), expanded_runs.as_ptr())
        && core_runs.len() == expanded_runs.len();

    fill_smoke_voxel_grid(core_grid, core_runs);
    carve_cavities_in_smoke_grid(core_grid, origin_source, &bounds, blast_holes, bullet_tunnels);
    if !same_channels {
        fill_smoke_voxel_grid(expanded_grid, expanded_runs);
        carve_cavities_in_smoke_grid(
            expanded_grid,
            origin_source,
            &bounds,
            blast_holes,
            bullet_tunnels,
        );
    }
    let exp_slice: &[f32] = if same_channels {
        core_grid
    } else {
        expanded_grid
    };

    let [u, v, sun] = basis;
    let tile_edge = SMOKE_SHADOW_TILE_EDGE as usize;
    // Keep a transparent 1px border around each 48x48 tile for bilinear filtering.
    let du = (bounds.maximum[0] - bounds.minimum[0]) / (tile_edge - 2) as f32;
    let dv = (bounds.maximum[1] - bounds.minimum[1]) / (tile_edge - 2) as f32;
    let start_depth = bounds.minimum[2];
    let depth_span = (bounds.maximum[2] - start_depth).max(1e-4);
    if du <= 1e-6 || dv <= 1e-6 {
        return None;
    }
    bounds.minimum[0] -= du;
    bounds.minimum[1] -= dv;

    let half = SMOKE_GRID_EDGE as f32 * 0.5;
    let depth_end = start_depth + depth_span;
    let step_x = if sun.x == 0.0 { 0.0 } else { sun.x.signum() };
    let step_y = if sun.y == 0.0 { 0.0 } else { sun.y.signum() };
    let step_z = if sun.z == 0.0 { 0.0 } else { sun.z.signum() };
    let inv_x = if step_x == 0.0 { 0.0 } else { 1.0 / sun.x };
    let inv_y = if step_y == 0.0 { 0.0 } else { 1.0 / sun.y };
    let inv_z = if step_z == 0.0 { 0.0 } else { 1.0 / sun.z };
    let cell_x = inv_x.abs();
    let cell_y = inv_y.abs();
    let cell_z = inv_z.abs();

    pixels.fill(0);
    for y in 1..(tile_edge - 1) {
        let t = bounds.minimum[1] + (y as f32 + 0.5) * dv;
        for x in 1..(tile_edge - 1) {
            let s = bounds.minimum[0] + (x as f32 + 0.5) * du;
            let origin_x = u.x * s + v.x * t + half;
            let origin_y = u.y * s + v.y * t + half;
            let origin_z = u.z * s + v.z * t + half;
            if (step_x == 0.0 && (origin_x < bounds.min_x || origin_x > bounds.max_x))
                || (step_y == 0.0 && (origin_y < bounds.min_y || origin_y > bounds.max_y))
                || (step_z == 0.0 && (origin_z < bounds.min_z || origin_z > bounds.max_z))
            {
                continue;
            }
            let ex0 = if step_x == 0.0 {
                f32::NEG_INFINITY
            } else {
                ((if step_x > 0.0 { bounds.min_x } else { bounds.max_x }) - origin_x) * inv_x
            };
            let ey0 = if step_y == 0.0 {
                f32::NEG_INFINITY
            } else {
                ((if step_y > 0.0 { bounds.min_y } else { bounds.max_y }) - origin_y) * inv_y
            };
            let ez0 = if step_z == 0.0 {
                f32::NEG_INFINITY
            } else {
                ((if step_z > 0.0 { bounds.min_z } else { bounds.max_z }) - origin_z) * inv_z
            };
            let entry = start_depth.max(ex0).max(ey0).max(ez0);

            let ex1 = if step_x == 0.0 {
                f32::INFINITY
            } else {
                ((if step_x > 0.0 { bounds.max_x } else { bounds.min_x }) - origin_x) * inv_x
            };
            let ey1 = if step_y == 0.0 {
                f32::INFINITY
            } else {
                ((if step_y > 0.0 { bounds.max_y } else { bounds.min_y }) - origin_y) * inv_y
            };
            let ez1 = if step_z == 0.0 {
                f32::INFINITY
            } else {
                ((if step_z > 0.0 { bounds.max_z } else { bounds.min_z }) - origin_z) * inv_z
            };
            let exit = depth_end.min(ex1).min(ey1).min(ez1);
            if exit <= entry {
                continue;
            }

            let mut next_x = distance_to_smoke_cell_face(origin_x + sun.x * exit, sun.x, inv_x);
            let mut next_y = distance_to_smoke_cell_face(origin_y + sun.y * exit, sun.y, inv_y);
            let mut next_z = distance_to_smoke_cell_face(origin_z + sun.z * exit, sun.z, inv_z);
            let mut depth = exit;
            // Traverse from the sun toward the first core voxel hit (`coreHitDensity = 0.025`).
            while depth > entry {
                if sample_smoke_trilinear(
                    core_grid,
                    origin_x + sun.x * depth,
                    origin_y + sun.y * depth,
                    origin_z + sun.z * depth,
                ) > SMOKE_PROJ_CORE_HIT_DENSITY
                {
                    break;
                }
                if next_x <= next_y && next_x <= next_z {
                    depth = exit - next_x;
                    next_x += cell_x;
                } else if next_y <= next_z {
                    depth = exit - next_y;
                    next_y += cell_y;
                } else {
                    depth = exit - next_z;
                    next_z += cell_z;
                }
            }
            if depth <= entry {
                continue;
            }

            // 4 expanded-field taps (`blockerTapCount = 4`, `blockerSampleStep = 1.5`).
            let mut density = 0.0_f32;
            for tap in 0..SMOKE_PROJ_BLOCKER_TAP_COUNT {
                let at = depth - tap as f32 * SMOKE_PROJ_BLOCKER_SAMPLE_STEP;
                if at < entry {
                    break;
                }
                density += sample_smoke_trilinear(
                    exp_slice,
                    origin_x + sun.x * at,
                    origin_y + sun.y * at,
                    origin_z + sun.z * at,
                );
            }
            let pixel = SMOKE_SHADOW_CHANNELS * (x + tile_edge * y);
            let weight = (SMOKE_PROJ_DENSITY_GAIN * density).min(1.0);
            pixels[pixel] = to_smoke_byte(weight);
            // Premultiply normalized blocker depth so empty texels do not pull the blocker forward.
            let norm_depth =
                ((depth + SMOKE_PROJ_BLOCKER_DEPTH_BIAS - start_depth) / depth_span).min(1.0);
            pixels[pixel + 1] = to_smoke_byte(weight * norm_depth);
        }
    }

    Some(SmokeVoxelShadowProjection {
        minimum: [
            bounds.minimum[0] * SMOKE_CELL_SIZE,
            bounds.minimum[1] * SMOKE_CELL_SIZE,
            bounds.minimum[2] * SMOKE_CELL_SIZE,
        ],
        inverse_span: [
            1.0 / (du * tile_edge as f32 * SMOKE_CELL_SIZE),
            1.0 / (dv * tile_edge as f32 * SMOKE_CELL_SIZE),
            1.0 / (depth_span * SMOKE_CELL_SIZE),
        ],
        shadow_density: bounds.shadow_density,
    })
}

fn extract_shadow_frustum_planes(vp: Mat4) -> [Vec4; 6] {
    let r0 = vp.row(0);
    let r1 = vp.row(1);
    let r2 = vp.row(2);
    let r3 = vp.row(3);
    let raw = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2];
    raw.map(|p| {
        let len = p.truncate().length().max(1e-6);
        p / len
    })
}

fn smoke_caster_rank_score(
    caster: &ShadowSmokeVoxelCaster<'_>,
    frustum: Option<&[Vec4; 6]>,
    eye: Option<Vec3>,
) -> f32 {
    let mass: f32 = caster
        .core_runs
        .iter()
        .map(|r| f32::from(r.length) * (f32::from(r.density) / 255.0))
        .sum();
    let op = caster.opacity.clamp(0.0, 1.0);
    let density = op * op * mass;
    let (Some(planes), Some(cam_eye)) = (frustum, eye) else {
        return density;
    };
    let center = source_to_world(caster.origin_source);
    let half = (SMOKE_GRID_EDGE as f32 * SMOKE_CELL_SIZE) * 0.5;
    let min_w = center - Vec3::splat(half);
    let max_w = center + Vec3::splat(half);
    let mut visibility = f32::INFINITY;
    for plane in planes {
        let sx = if plane.x < 0.0 { min_w.x } else { max_w.x };
        let sy = if plane.y < 0.0 { min_w.y } else { max_w.y };
        let sz = if plane.z < 0.0 { min_w.z } else { max_w.z };
        visibility = visibility.min(plane.x * sx + plane.y * sy + plane.z * sz + plane.w);
    }
    let in_view = smoothstep_f32(-SMOKE_RANK_VISIBILITY_FADE, SMOKE_RANK_VISIBILITY_FADE, visibility);
    let dist_sq = center.distance_squared(cam_eye);
    density * (SMOKE_RANK_OFFSCREEN_BASE_WEIGHT + SMOKE_RANK_IN_VIEW_BONUS_WEIGHT * in_view)
        / (1.0 + dist_sq / SMOKE_RANK_DISTANCE_SCALE_SQ)
}

#[cfg(test)]
mod tests {
    use vibe_cs_source_assets::NativeLocalLightShape;

    use super::*;
    use crate::{
        actor_cosmetics_gpu::ActorPbrPipelines,
        camera::CameraRig,
        map_lighting_gpu::{GpuMapMaterialExtended, MapFullPipelines, MapMaterialUniforms},
        pipelines::HDR_FORMAT,
    };

    fn make_local_light(
        kind: NativeLocalLightKind,
        position: [f32; 3],
        direction: [f32; 3],
        range: f32,
        baked_shadow_index: Option<u8>,
    ) -> NativeLocalLight {
        NativeLocalLight {
            kind,
            position,
            direction,
            right: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            color: [1.0, 0.9, 0.8],
            lumens: Some(400.0),
            range,
            falloff: [1.0, 0.0, 1.0],
            shape_size: NativeLocalLightShape {
                width: 32.0,
                height: 32.0,
                inverse_near: 0.01,
                shear: [0.0, 0.0],
                soft_x: 0.1,
                soft_y: 0.1,
                skirt: 0.1,
                skirt_near: 0.1,
                roundness: 0.0,
                inner_angle: 30.0,
                outer_angle: 45.0,
                angle_segment_half_length: 0.0,
            },
            baked_shadow_index,
            min_roughness: 0.05,
            distance_fade: None,
            priority: Some(0),
            render_diffuse: true,
            render_specular: true,
            illumination: None,
            cookie: None,
            cookie_texture: None,
        }
    }

    fn readback_depth_slice(
        gpu: &GpuContext,
        tex: &wgpu::Texture,
        width: u32,
        height: u32,
        layer: u32,
    ) -> Vec<f32> {
        let bytes_per_pixel = 4u32;
        let unpadded_bpr = width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;

        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow-test-depth-readback"),
            size: u64::from(padded_bpr) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("shadow-test-readback-enc"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::DepthOnly,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().expect("map channel").expect("map depth buffer");

        let mapped = slice.get_mapped_range().expect("mapped depth range");
        let mut out = Vec::with_capacity((width * height) as usize);
        for row in 0..height as usize {
            let start = row * padded_bpr as usize;
            let row_bytes = &mapped[start..start + unpadded_bpr as usize];
            out.extend_from_slice(bytemuck::cast_slice::<u8, f32>(row_bytes));
        }
        drop(mapped);
        staging.unmap();
        out
    }

    #[test]
    fn uniform_struct_sizes_match_wgsl_std140_layout() {
        assert_eq!(std::mem::size_of::<ShadowSystemUniforms>(), 1600);
        assert_eq!(std::mem::size_of::<ShadowPassUniforms>(), 96);
        assert_eq!(std::mem::size_of::<ShadowSystemUniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<ShadowPassUniforms>() % 16, 0);
    }

    #[test]
    fn texel_snapping_is_invariant_under_sub_texel_camera_jitter() {
        let sun_dir = Vec3::new(0.45, 0.78, 0.42).normalize();
        let (right, up) = build_light_basis(sun_dir);

        let recv_min = Vec3::new(-120.0, -80.0, -50.0);
        let recv_max = Vec3::new(120.0, 80.0, 50.0);
        let a = fit_texel_snapped_cascade(SUN_CASCADE_0_SIZE, recv_min, recv_max, right, up, sun_dir);

        // Shift receiver bounds by 25% of one shadow texel in light-space XY: snapped center must match!
        let jitter = Vec3::new(a.texel_world * 0.25, -a.texel_world * 0.2, 0.0);
        let b = fit_texel_snapped_cascade(
            SUN_CASCADE_0_SIZE,
            recv_min + jitter,
            recv_max + jitter,
            right,
            up,
            sun_dir,
        );

        assert!((a.texel_world - b.texel_world).abs() < 1e-6);
        for col in 0..4 {
            for row in 0..4 {
                assert!(
                    (a.shadow_matrix.col(col)[row] - b.shadow_matrix.col(col)[row]).abs() < 1e-6,
                    "cascade matrix drifted on sub-texel shift at [{col}][{row}]"
                );
            }
        }

        // Verify a static world point shifts by an exact integer number of texels when camera moves by >= 1 texel.
        let big_shift = Vec3::new(a.texel_world * 3.0, a.texel_world * -2.0, 0.0);
        let c = fit_texel_snapped_cascade(
            SUN_CASCADE_0_SIZE,
            recv_min + big_shift,
            recv_max + big_shift,
            right,
            up,
            sun_dir,
        );
        let world_pt = Vec3::new(17.3, 42.1, -9.8);
        let uv_a = a.shadow_matrix.project_point3(world_pt);
        let uv_c = c.shadow_matrix.project_point3(world_pt);
        let du_texels = (uv_a.x - uv_c.x) * SUN_CASCADE_0_SIZE as f32;
        let dv_texels = (uv_a.y - uv_c.y) * SUN_CASCADE_0_SIZE as f32;
        assert!(
            (du_texels - du_texels.round()).abs() < 1e-3,
            "non-integer texel shift du={du_texels}"
        );
        assert!(
            (dv_texels - dv_texels.round()).abs() < 1e-3,
            "non-integer texel shift dv={dv_texels}"
        );
    }

    #[test]
    fn local_atlas_selects_top_4_by_baked_shadow_directionality_and_distance() {
        let casters = [ShadowCasterBounds {
            center: Vec3::new(0.0, 36.0, 0.0),
            radius: 40.0,
        }];
        let lights = vec![
            // 0: Omni far, no baked shadow
            make_local_light(NativeLocalLightKind::Omni, [300.0, 0.0, 80.0], [0.0, 0.0, -1.0], 500.0, None),
            // 1: Spot close, baked shadow -> should be #1
            make_local_light(NativeLocalLightKind::Spot, [0.0, 0.0, 120.0], [0.0, 0.0, -1.0], 400.0, Some(0)),
            // 2: Barn medium, baked shadow -> should be #2
            make_local_light(NativeLocalLightKind::Barn, [40.0, 0.0, 140.0], [0.0, 0.0, -1.0], 450.0, Some(1)),
            // 3: Omni close, baked shadow -> should be #3 (baked shadow beats non-baked spot)
            make_local_light(NativeLocalLightKind::Omni, [20.0, 0.0, 60.0], [0.0, 0.0, -1.0], 400.0, Some(2)),
            // 4: Rect close, no baked shadow -> should be #4 (directional beats non-baked omni)
            make_local_light(NativeLocalLightKind::Rect, [0.0, 0.0, 130.0], [0.0, 0.0, -1.0], 400.0, None),
            // 5: Spot pointing away from caster -> culled
            make_local_light(NativeLocalLightKind::Spot, [0.0, 0.0, 120.0], [0.0, 0.0, 1.0], 400.0, Some(3)),
            // 6: Out of range -> culled
            make_local_light(NativeLocalLightKind::Spot, [2000.0, 0.0, 120.0], [0.0, 0.0, -1.0], 200.0, Some(4)),
        ];

        let selected = select_local_shadow_lights(&lights, Vec3::new(0.0, 64.0, 150.0), &casters);
        assert_eq!(selected.len(), 4);
        let indices: Vec<i32> = selected.iter().map(|s| s.light_index).collect();
        assert_eq!(indices, vec![1, 2, 3, 4]);
    }

    #[test]
    fn vulkan_shadow_pipelines_consumer_shader_cache_and_depth_readback_verify() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let shadow_bgl = create_shadow_sample_bgl(&gpu.device);
        let map_pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
        let actor_pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        let mut shadows = ShadowSystem::new(
            &gpu,
            &map_pipelines.material_bgl,
            &actor_pipelines.material_bgl,
        );

        // 1. Verify a real consumer shader combining `SHADOW_SAMPLE_WGSL` compiles cleanly on Vulkan!
        let consumer_src = format!(
            "{SHADOW_SAMPLE_WGSL}\n\
             @vertex fn vs_test(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {{\n\
                 let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;\n\
                 let y = f32(vid & 2u) * 2.0 - 1.0;\n\
                 return vec4<f32>(x, y, 0.0, 1.0);\n\
             }}\n\
             @fragment fn fs_test(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {{\n\
                 let wp = vec3<f32>(0.0, 10.0, 0.0);\n\
                 let wn = vec3<f32>(0.0, 1.0, 0.0);\n\
                 let sun_vis = sample_sun_shadow_csm(wp, wn, pos.xy);\n\
                 let local_vis = sample_local_shadow_atlas(0, wp, wn);\n\
                 let pts = evaluate_dynamic_point_lights(wp, wn);\n\
                 let smoke = evaluate_smoke_sun_occlusion(wp);\n\
                 return vec4<f32>(pts + vec3<f32>(sun_vis * local_vis * smoke), 1.0);\n\
             }}"
        );
        let consumer_shader = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("shadow-consumer-test-shader"),
                source: wgpu::ShaderSource::Wgsl(consumer_src.into()),
            });
        let empty_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("empty-bgl"),
                entries: &[],
            });
        let consumer_pl = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("shadow-consumer-test-pl"),
                bind_group_layouts: &[
                    Some(&empty_bgl),
                    Some(&empty_bgl),
                    Some(&empty_bgl),
                    Some(shadows.bind_group_layout()),
                ],
                immediate_size: 0,
            });
        let consumer_pipeline =
            gpu.device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("shadow-consumer-test-pipeline"),
                    layout: Some(&consumer_pl),
                    vertex: wgpu::VertexState {
                        module: &consumer_shader,
                        entry_point: Some("vs_test"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &consumer_shader,
                        entry_point: Some("fs_test"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
        let empty_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("empty-bg"),
            layout: &empty_bgl,
            entries: &[],
        });

        // 2. Build a static MapVertex caster quad using `PipelineSet::map_batch_bgl` to verify
        //    structural bind-group compatibility and actual GPU depth rendering + readback!
        let quad_verts = [
            MapVertex {
                pos: [-40.0, 20.0, -40.0],
                normal: [0.0, 1.0, 0.0],
                uv: [0.0, 0.0],
                uv2: [0.0, 0.0],
                lm_uv: [0.0, 0.0],
                tint: [255; 4],
                vlight: [255; 4],
                paint: [0; 4],
                vcolor: [255; 4],
            },
            MapVertex {
                pos: [40.0, 20.0, -40.0],
                normal: [0.0, 1.0, 0.0],
                uv: [1.0, 0.0],
                uv2: [0.0, 0.0],
                lm_uv: [0.0, 0.0],
                tint: [255; 4],
                vlight: [255; 4],
                paint: [0; 4],
                vcolor: [255; 4],
            },
            MapVertex {
                pos: [40.0, 20.0, 40.0],
                normal: [0.0, 1.0, 0.0],
                uv: [1.0, 1.0],
                uv2: [0.0, 0.0],
                lm_uv: [0.0, 0.0],
                tint: [255; 4],
                vlight: [255; 4],
                paint: [0; 4],
                vcolor: [255; 4],
            },
            MapVertex {
                pos: [-40.0, 20.0, 40.0],
                normal: [0.0, 1.0, 0.0],
                uv: [0.0, 1.0],
                uv2: [0.0, 0.0],
                lm_uv: [0.0, 0.0],
                tint: [255; 4],
                vlight: [255; 4],
                paint: [0; 4],
                vcolor: [255; 4],
            },
        ];
        let quad_indices: [u32; 6] = [0, 1, 2, 0, 2, 3];
        let vb = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("shadow-test-vb"),
                contents: bytemuck::cast_slice(&quad_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let ib = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("shadow-test-ib"),
                contents: bytemuck::cast_slice(&quad_indices),
                usage: wgpu::BufferUsages::INDEX,
            });
        let mut mat_uniforms = MapMaterialUniforms::zeroed();
        mat_uniforms.model = Mat4::IDENTITY.to_cols_array_2d();
        mat_uniforms.alpha_params = [0.5, 1.0, 1.0, 0.0];
        mat_uniforms.uv_xform = [1.0, 1.0, 0.0, 0.0];
        let u_buf = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("shadow-test-batch-u"),
                contents: bytemuck::bytes_of(&mat_uniforms),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let fallbacks = crate::map_gpu::upload_fallback_textures(&gpu.device, &gpu.queue);
        let fallback_vol = gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("shadow-test-vol3d"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let batch_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow-test-batch-bg"),
            layout: &map_pipelines.material_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: u_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&fallbacks.flat_normal_view) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 13, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                wgpu::BindGroupEntry { binding: 14, resource: wgpu::BindingResource::TextureView(&fallback_vol) },
            ],
        });
        let static_batch = GpuBatch {
            batch_index: 0,
            order: 0,
            overlay: false,
            vertex_buffer: vb,
            index_buffer: ib,
            index_count: 6,
            material: GpuMapMaterialExtended {
                bucket: ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble),
                uniform_buf: u_buf,
                bind_group: batch_bg,
                uniforms: mat_uniforms,
            },
        };

        let mut rig = CameraRig::default();
        rig.set_orbit_target(Vec3::new(0.0, 10.0, 0.0), 0.0, 0.45, 90.0, false);
        let cam = rig.matrices(16.0 / 9.0);
        let sun_dir = Vec3::new(0.15, 0.96, 0.22).normalize();
        let local_lights = [make_local_light(
            NativeLocalLightKind::Spot,
            [0.0, 0.0, 120.0],
            [0.0, 0.0, -1.0],
            400.0,
            Some(0),
        )];
        let casters = [ShadowCasterBounds {
            center: Vec3::new(0.0, 20.0, 0.0),
            radius: 45.0,
        }];
        let point_lights = [
            DynamicPointLight::muzzle_flash(Vec3::new(10.0, 48.0, 0.0), 0.01, false, false)
                .expect("active muzzle flash"),
            DynamicPointLight::c4_led(Vec3::new(-12.0, 6.0, 4.0), 1.0).expect("active c4 led"),
        ];
        let smokes = [ShadowSmokeSphere {
            center: Vec3::new(25.0, 50.0, 15.0),
            radius: 36.0,
            opacity: 0.85,
        }];

        // Frame 1: cold static cache -> both cascades redraw static geometry + smoke + local atlas.
        let mut input = ShadowFrameInput::from_engine_mode(
            ShadowMode::All,
            &cam,
            sun_dir,
            Some(NativeSunShadow {
                cast_shadows: true,
                angular_diameter: 0.53,
            }),
        );
        input.local_lights = &local_lights;
        input.dynamic_casters = &casters;
        input.point_lights = &point_lights;
        input.smoke_spheres = &smokes;

        let report1 = shadows.prepare_frame(&gpu.queue, &input);
        assert!(report1.sun_enabled);
        assert_eq!(report1.active_cascades, 2);
        assert_eq!(report1.static_redraw_needed, [true, true]);
        assert_eq!(report1.local_shadow_count, 1);
        assert_eq!(report1.local_light_indices[0], 0);
        assert_eq!(report1.point_light_count, 2);
        assert_eq!(report1.smoke_sphere_count, 1);

        let mut enc1 = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("shadow-test-frame1"),
            });
        shadows.render_sun_cascades(&mut enc1, std::slice::from_ref(&static_batch), &[], None);
        shadows.render_local_atlas(&mut enc1, std::slice::from_ref(&static_batch), &[], None);
        gpu.queue.submit(Some(enc1.finish()));

        // Read back Cascade 0 depth and verify our caster quad wrote depth strictly < 1.0!
        let sun_depths = readback_depth_slice(
            &gpu,
            shadows.sun_depth_texture(),
            SUN_CASCADE_0_SIZE,
            SUN_CASCADE_0_SIZE,
            0,
        );
        let min_sun_depth = sun_depths.iter().copied().fold(1.0_f32, f32::min);
        let written_sun_texels = sun_depths.iter().filter(|&&d| d < 0.999).count();
        assert!(
            min_sun_depth < 0.99 && written_sun_texels > 100,
            "expected caster depth < 1.0 in cascade 0, got min={min_sun_depth} count={written_sun_texels}"
        );

        // Read back local 2x2 atlas (full 1024x1024 Depth32Float) and verify quadrant 0 has depth < 1.0!
        let local_depths = readback_depth_slice(
            &gpu,
            shadows.local_depth_texture(),
            LOCAL_SHADOW_ATLAS_SIZE,
            LOCAL_SHADOW_ATLAS_SIZE,
            0,
        );
        let mut min_local_depth = 1.0_f32;
        let mut written_local_texels = 0usize;
        for y in 0..LOCAL_SHADOW_TILE_SIZE as usize {
            for x in 0..LOCAL_SHADOW_TILE_SIZE as usize {
                let d = local_depths[y * LOCAL_SHADOW_ATLAS_SIZE as usize + x];
                if d < min_local_depth {
                    min_local_depth = d;
                }
                if d < 0.999 {
                    written_local_texels += 1;
                }
            }
        }
        assert!(
            min_local_depth < 0.99 && written_local_texels > 50,
            "expected caster depth < 1.0 in local atlas slot 0, got min={min_local_depth} count={written_local_texels}"
        );

        // Execute the consumer shader pass sampling `@group(3)` on Vulkan to validate runtime sampling!
        let probe_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-consumer-probe-rt"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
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
        let probe_view = probe_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc_sample = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("shadow-test-sample-pass"),
            });
        {
            let mut pass = enc_sample.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow-consumer-probe-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &probe_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&consumer_pipeline);
            pass.set_bind_group(0, &empty_bg, &[]);
            pass.set_bind_group(1, &empty_bg, &[]);
            pass.set_bind_group(2, &empty_bg, &[]);
            pass.set_bind_group(3, shadows.bind_group(), &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit(Some(enc_sample.finish()));
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());

        // Frame 2: small camera move inside cache margin -> static cache HIT!
        rig.set_orbit_target(Vec3::new(1.5, 10.0, -1.0), 0.0, 0.45, 90.0, false);
        let cam2 = rig.matrices(16.0 / 9.0);
        input.camera = &cam2;
        let report2 = shadows.prepare_frame(&gpu.queue, &input);
        assert_eq!(
            report2.static_redraw_needed,
            [false, false],
            "expected static cache hit on tiny camera nudge"
        );

        // Frame 3: rotating sun or moving camera far away -> invalidates static cache!
        input.sun_dir = Vec3::new(-0.35, 0.85, 0.4).normalize();
        let report3 = shadows.prepare_frame(&gpu.queue, &input);
        assert_eq!(
            report3.static_redraw_needed,
            [true, true],
            "expected static cache invalidation when sun moves"
        );

        // Frame 4: Fast mode uses 1 cascade; Off mode disables sun & local shadows.
        input.quality = ShadowQuality::Fast;
        let report_fast = shadows.prepare_frame(&gpu.queue, &input);
        assert_eq!(report_fast.active_cascades, 1);
        assert!((shadows.uniforms().sun_right_mode[3] - 1.0).abs() < 1e-6);

        input.quality = ShadowQuality::Off;
        let report_off = shadows.prepare_frame(&gpu.queue, &input);
        assert!(!report_off.sun_enabled);
        assert_eq!(report_off.active_cascades, 0);
        assert_eq!(report_off.local_shadow_count, 0);
        assert!((shadows.uniforms().sun_right_mode[3] - 0.0).abs() < 1e-6);
    }

    fn build_dense_smoke_sphere_runs(radius_cells: f32) -> Vec<SmokeVoxelRun> {
        let mut runs = Vec::new();
        let edge = SMOKE_GRID_EDGE;
        let center = (edge as f32 - 1.0) * 0.5;
        let r2 = radius_cells * radius_cells;
        for z in 0..edge {
            for y in 0..edge {
                let mut x = 0;
                while x < edge {
                    let dx = x as f32 - center;
                    let dy = y as f32 - center;
                    let dz = z as f32 - center;
                    if dx * dx + dy * dy + dz * dz <= r2 {
                        let start = (x + edge * (y + edge * z)) as u16;
                        let mut len = 1u16;
                        x += 1;
                        while x < edge {
                            let dx2 = x as f32 - center;
                            if dx2 * dx2 + dy * dy + dz * dz <= r2 {
                                len += 1;
                                x += 1;
                            } else {
                                break;
                            }
                        }
                        runs.push(SmokeVoxelRun {
                            start,
                            length: len,
                            density: 220,
                        });
                    } else {
                        x += 1;
                    }
                }
            }
        }
        runs
    }

    #[test]
    fn voxel_smoke_sun_shadow_16_casters_cavity_carve_and_single_occlusion_verify() {
        let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
        let shadow_bgl = create_shadow_sample_bgl(&gpu.device);
        let map_pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
        let actor_pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        let mut shadows = ShadowSystem::new(
            &gpu,
            &map_pipelines.material_bgl,
            &actor_pipelines.material_bgl,
        );

        let sun_dir = Vec3::new(0.0, 1.0, 0.0); // Straight overhead sun in Y-up => Source +Z
        let sphere_runs = build_dense_smoke_sphere_runs(7.0);
        let origin_src = [0.0, 0.0, 160.0];

        // 1. Verify CPU 48x48x2ch voxel projection produces dense center weight & valid depth,
        //    and that an HE SmokeBlastHole punches a transparent cavity through the center!
        let (proj_solid, tile_solid) = project_smoke_voxels_to_tile(
            origin_src,
            &sphere_runs,
            &sphere_runs,
            sun_dir,
            &[],
            &[],
        )
        .expect("solid voxel tile");
        assert_eq!(tile_solid.len(), SMOKE_SHADOW_TILE_BYTES);
        let center_px = 2 * (24 + 48 * 24);
        assert!(
            tile_solid[center_px] > 200,
            "expected dense smoke shadow core weight, got {}",
            tile_solid[center_px]
        );
        assert!(
            tile_solid[center_px + 1] > 10,
            "expected non-zero premultiplied blocker depth, got {}",
            tile_solid[center_px + 1]
        );
        assert!(proj_solid.inverse_span[0] > 0.0 && proj_solid.inverse_span[2] > 0.0);

        // A bullet tunnel piercing along the sun ray & an HE blast cavity spanning the cloud core
        // must both carve light cleanly through the center of the projected 48x48x2ch shadow tile!
        let center_w = source_to_world(origin_src);
        let tunnel = SmokeBulletTunnel {
            start_world: center_w - Vec3::Y * 220.0,
            end_world: center_w + Vec3::Y * 220.0,
            radius: 75.0,
            age_sec: 0.05,
            duration_sec: 0.42,
        };
        let (_proj_tunnel, tile_tunnel) = project_smoke_voxels_to_tile(
            origin_src,
            &sphere_runs,
            &sphere_runs,
            sun_dir,
            &[],
            &[tunnel],
        )
        .expect("tunnel-carved voxel tile");
        assert!(
            tile_tunnel[center_px] < tile_solid[center_px] / 4,
            "bullet tunnel must carve center of projected smoke shadow tile (solid={}, tunnel={})",
            tile_solid[center_px],
            tile_tunnel[center_px]
        );

        let blast = SmokeBlastHole {
            position_world: center_w,
            radius: 360.0,
            age_sec: 0.12,
            duration_sec: 0.85,
            roof_clearance: f32::INFINITY,
            roof_cover: 0.0,
        };
        let (_proj_carved, tile_carved) = project_smoke_voxels_to_tile(
            origin_src,
            &sphere_runs,
            &sphere_runs,
            sun_dir,
            &[blast],
            &[],
        )
        .expect("carved voxel tile");
        assert!(
            tile_carved[center_px] < tile_solid[center_px] / 4,
            "HE blast cavity must carve center of projected smoke shadow tile (solid={}, carved={})",
            tile_solid[center_px],
            tile_carved[center_px]
        );

        // 2. Upload 18 voxel smoke casters and verify ranking caps at MAX_SMOKE_SHADOW_CASTERS (16).
        let mut casters = Vec::new();
        for i in 0..18u64 {
            casters.push(ShadowSmokeVoxelCaster {
                id: i + 1,
                origin_source: [i as f32 * 400.0, 0.0, 160.0],
                opacity: 1.0,
                core_runs: &sphere_runs,
                expanded_runs: &sphere_runs,
                revision: 1,
            });
        }
        let mut rig = CameraRig::default();
        rig.set_orbit_target(Vec3::new(0.0, 20.0, 0.0), 0.0, 0.4, 120.0, false);
        let cam = rig.matrices(16.0 / 9.0);

        let uploaded = shadows.update_smoke_voxel_casters(
            &gpu.queue,
            sun_dir,
            Some(&cam),
            &casters,
            &[],
            &[],
        );
        assert_eq!(uploaded, MAX_SMOKE_SHADOW_CASTERS);
        assert_eq!(shadows.active_smoke_voxel_count(), 16);
        assert_eq!(shadows.uniforms().smoke_shadow_u[3], 16.0);
        assert!(
            (shadows.uniforms().local_atlas_params[0] - 1.0 / LOCAL_SHADOW_ATLAS_SIZE as f32).abs()
                < 1e-7
        );

        // 3. Verify single-occlusion (P1-1): sun cascades with smoke_spheres and NO static geometry
        //    must stay completely clear (depth == 1.0 everywhere) because smoke is NOT rasterized
        //    into the sun cascade depth map!
        let mut frame_in = ShadowFrameInput::from_engine_mode(
            ShadowMode::Sun,
            &cam,
            sun_dir,
            Some(NativeSunShadow {
                cast_shadows: true,
                angular_diameter: 0.53,
            }),
        );
        let spheres = [ShadowSmokeSphere {
            center: source_to_world(origin_src),
            radius: 140.0,
            opacity: 1.0,
        }];
        frame_in.smoke_spheres = &spheres;
        let _rep = shadows.prepare_frame(&gpu.queue, &frame_in);
        assert_eq!(
            shadows.uniforms().smoke_shadow_u[3],
            16.0,
            "prepare_frame must preserve active voxel smoke shadow state"
        );

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        shadows.render_sun_cascades(&mut enc, &[], &[], None);
        gpu.queue.submit(Some(enc.finish()));

        let sun_depths = readback_depth_slice(
            &gpu,
            shadows.sun_depth_texture(),
            SUN_CASCADE_0_SIZE,
            SUN_CASCADE_0_SIZE,
            0,
        );
        let min_depth = sun_depths.iter().copied().fold(1.0_f32, f32::min);
        assert!(
            min_depth >= 0.9999,
            "sun cascade depth must not contain rasterized smoke spheres (got min_depth={min_depth})"
        );

        // 4. Sample `evaluate_smoke_sun_occlusion` directly on Vulkan:
        //    pixel 0 = directly under smoke cloud #0 -> heavily shadowed (< 0.25)
        //    pixel 1 = far outside all clouds -> unshadowed (~1.0)
        let eval_src = format!(
            "{SHADOW_SAMPLE_WGSL}\n\
             @vertex fn vs_eval(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {{\n\
                 let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;\n\
                 let y = f32(vid & 2u) * 2.0 - 1.0;\n\
                 return vec4<f32>(x, y, 0.0, 1.0);\n\
             }}\n\
             @fragment fn fs_eval(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {{\n\
                 let under = evaluate_smoke_sun_occlusion(vec3<f32>(0.0, 0.0, 0.0));\n\
                 let clear = evaluate_smoke_sun_occlusion(vec3<f32>(0.0, 0.0, 2000.0));\n\
                 return vec4<f32>(under, clear, 0.0, 1.0);\n\
             }}"
        );
        let eval_mod = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("smoke-voxel-eval-shader"),
                source: wgpu::ShaderSource::Wgsl(eval_src.into()),
            });
        let empty_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("smoke-eval-empty-bgl"),
                entries: &[],
            });
        let eval_pl = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("smoke-voxel-eval-pl"),
                bind_group_layouts: &[
                    Some(&empty_bgl),
                    Some(&empty_bgl),
                    Some(&empty_bgl),
                    Some(shadows.bind_group_layout()),
                ],
                immediate_size: 0,
            });
        let eval_pipe = gpu
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("smoke-voxel-eval-pipe"),
                layout: Some(&eval_pl),
                vertex: wgpu::VertexState {
                    module: &eval_mod,
                    entry_point: Some("vs_eval"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &eval_mod,
                    entry_point: Some("fs_eval"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        let empty_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smoke-eval-empty-bg"),
            layout: &empty_bgl,
            entries: &[],
        });
        let rt = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-voxel-eval-rt"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let rt_view = rt.create_view(&wgpu::TextureViewDescriptor::default());
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smoke-voxel-eval-staging"),
            size: 256 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc_ev = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc_ev.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke-voxel-eval-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &rt_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&eval_pipe);
            pass.set_bind_group(0, &empty_bg, &[]);
            pass.set_bind_group(1, &empty_bg, &[]);
            pass.set_bind_group(2, &empty_bg, &[]);
            pass.set_bind_group(3, shadows.bind_group(), &[]);
            pass.draw(0..3, 0..1);
        }
        enc_ev.copy_texture_to_buffer(
            rt.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(4),
                },
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(enc_ev.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().expect("map recv").expect("map ok");
        let mapped = slice.get_mapped_range().expect("mapped range");
        let under_vis = f32::from(mapped[0]) / 255.0;
        let clear_vis = f32::from(mapped[1]) / 255.0;
        drop(mapped);
        staging.unmap();
        assert!(
            under_vis < 0.25,
            "ground under dense voxel smoke must be strongly shadowed (got {under_vis})"
        );
        assert!(
            clear_vis > 0.98,
            "ground outside voxel smoke must be fully lit (got {clear_vis})"
        );
    }
}
