use glam::Vec3;
use vibe_cs_source_assets::{NativeLocalLight, NativeSunShadow};

use crate::{
    actor_cosmetics_gpu::GpuCosmeticModel, camera::CameraMatrices, engine::ShadowMode,
    smoke_gpu::SmokeVoxelRun,
};

use super::{
    MAX_LOCAL_SHADOW_SLOTS,
    frustum::{SUN_DEFAULT_FAR_RECEIVER_DISTANCE, SUN_DEFAULT_NEAR_RECEIVER_DISTANCE},
};

/// Dynamic shadow quality level governing cascade count and PCF kernel complexity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShadowQuality {
    /// Dynamic shadows disabled; sampling functions return `1.0`.
    Off,
    /// Single near/mid cascade with 4-tap rotated PCF.
    Fast,
    /// Two sun cascades (CS2 Medium).
    Medium,
    /// Three sun cascades (CS2 High).
    High,
    /// Full dual-cascade CSM with 12-tap IGN-rotated Vogel-disk PCF, normal-offset + slope bias,
    /// and smooth cascade crossfade.
    #[default]
    Full,
}

impl ShadowQuality {
    #[inline]
    /// Active sun cascade count for this tier (Off=0, Fast=1, Medium=2, High=3, Full=4).
    pub const fn sun_cascade_count(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Fast => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::Full => super::MAX_SUN_CASCADES,
        }
    }

    pub(super) const fn mode_f32(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Fast => 1.0,
            Self::Medium | Self::High | Self::Full => 2.0,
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

/// Active 32鲁 volumetric smoke voxel cloud submitted to [`ShadowSystem::update_smoke_voxel_casters`]
/// for exact `48 脳 48 脳 2ch` light-space projection (`968dc392:smokeSunShadows.ts`).
#[derive(Debug, Clone)]
pub struct ShadowSmokeVoxelCaster<'a> {
    /// Stable smoke cloud ID used for atlas layer caching and deterministic tie-breaking.
    pub id: u64,
    /// Smoke volume center in Source Z-up coordinates.
    pub origin_source: [f32; 3],
    /// Cloud optical opacity in `[0.0, 1.0]`.
    pub opacity: f32,
    /// Core 32鲁 voxel runs (unexpanded interior cells).
    pub core_runs: &'a [SmokeVoxelRun],
    /// Expanded 32鲁 voxel runs (pass the same slice as `core_runs` when identical).
    pub expanded_runs: &'a [SmokeVoxelRun],
    /// Monotonic shape revision for cache reuse when static voxel runs have not changed.
    pub revision: u64,
}

/// Projected light-space bounds of one GPU-projected smoke shadow atlas tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeVoxelShadowProjection {
    /// Minimum light-space `(u, v, depth)` coordinates in Source world units relative to cloud origin.
    pub minimum: [f32; 3],
    /// Inverse `(u, v, depth)` spans in `1 / Source world units`.
    pub inverse_span: [f32; 3],
    /// Approximate voxel optical mass used for >16 caster priority ranking.
    pub shadow_density: f32,
}

/// `particles/unified_weapon_fx/uweapon_muzflsh_fakelight.vpcf_c`: C_INIT_InitFloat field 1
/// (lifetime) = 0.05 s.
pub(crate) const MUZZLE_FAKELIGHT_LIFETIME_SEC: f32 = 0.05;
/// Same graph: C_INIT_InitFloat radius = 160 x C_OP_RenderStandardLight m_flRadiusMultiplier 0.5
/// (CP1.x 1..2 radius scale not modelled: CP1 = 0 -> x1).
pub(crate) const MUZZLE_FAKELIGHT_RADIUS: f32 = 160.0 * 0.5;
/// Same graph: C_OP_RenderStandardLight m_vecColorScale [226,125,37] (sRGB bytes -> linear,
/// inferred conversion; per-particle RandomColor [198,131,80]..[216,216,216] not modelled).
pub(crate) const MUZZLE_FAKELIGHT_COLOR_LINEAR: Vec3 = Vec3::new(0.760_525, 0.205_079, 0.018_500);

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
        if !(0.0..MUZZLE_FAKELIGHT_LIFETIME_SEC).contains(&age_sec) {
            return None;
        }
        let fade = (1.0 - age_sec / MUZZLE_FAKELIGHT_LIFETIME_SEC).powf(1.35);
        let (radius, base_intensity) = if suppressed {
            (43.0, 0.55)
        } else if bolt_action {
            (148.0, 8.0)
        } else {
            (MUZZLE_FAKELIGHT_RADIUS, 5.2)
        };
        Some(Self {
            position,
            radius,
            color: MUZZLE_FAKELIGHT_COLOR_LINEAR,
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
    /// Whether the 2脳2 local dynamic light shadow atlas is enabled for this frame.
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
    pub static_redraw_needed: [bool; super::MAX_SUN_CASCADES],
    pub local_shadow_count: usize,
    pub local_light_indices: [i32; MAX_LOCAL_SHADOW_SLOTS],
    pub omni_shadow_count: usize,
    pub omni_light_indices: [i32; super::MAX_OMNI_SHADOW_CASTERS],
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
