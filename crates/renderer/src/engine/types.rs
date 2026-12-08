//! Engine quality settings, timing diagnostics, aperture geometry, and shared internal helpers.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{
    actor_cosmetics_gpu::{AgentCacheKey, WeaponCacheKey},
    camera::{CameraMatrices, CameraMode, CameraRig, source_to_world},
    decals_gpu::WorldCollisionBvh,
    ragdoll::{RagdollContact, RagdollSurfaceQuery},
    scene::{RenderCombatEvent, RenderStickerState, SceneFrameSnapshot},
    smoke_gpu::SmokeVoxelRun,
};

pub const DEFAULT_VIEWPORT_ID: &str = "default";
pub(super) const DEFAULT_CT_AGENT_DEF: u16 = 5037;
pub(super) const DEFAULT_T_AGENT_DEF: u16 = 5036;
pub(super) const COSMETICS_CACHE_CAPACITY: usize = 64;

/// Default foliage wind strength when a map has no authored `env_wind` (web parity).
pub(super) const DEFAULT_FOLIAGE_WIND_STRENGTH: f32 = 0.5;
/// `env_wind` speed -> foliage shader strength divisor (web `foliageWindSpeedDivisor`).
pub(super) const FOLIAGE_WIND_SPEED_DIVISOR: f32 = 100.0;
/// Default Source-space foliage wind direction (web `defaultFoliageWindDirection`).
pub(super) const DEFAULT_FOLIAGE_WIND_DIRECTION: [f32; 3] = [0.0, -1.0, 0.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QualityLevel {
    Off,
    Medium,
    High,
}

impl QualityLevel {
    #[must_use]
    pub const fn ao_strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 0.35,
            Self::High => 0.55,
        }
    }

    #[must_use]
    pub const fn pom_strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 0.65,
            Self::High => 1.0,
        }
    }

    #[must_use]
    pub const fn pom_shader_level(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 1.0,
            Self::High => 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShadowMode {
    Sun,
    All,
}

const fn default_resolution_scale() -> f32 {
    1.0
}
const fn default_exposure_bias() -> f32 {
    1.0
}
const fn default_msaa_samples() -> u32 {
    1
}
const fn default_ao_level() -> QualityLevel {
    QualityLevel::Medium
}
const fn default_shadow_mode() -> ShadowMode {
    ShadowMode::All
}
const fn default_pom_level() -> QualityLevel {
    QualityLevel::High
}
const fn default_bloom_enabled() -> bool {
    true
}
const fn default_cmaa2_enabled() -> bool {
    true
}
const fn default_fsr_sharpness() -> f32 {
    0.2
}

/// Render quality settings synchronized with the frontend 7-control quality popover.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderQuality {
    #[serde(default = "default_resolution_scale")]
    pub resolution_scale: f32,
    #[serde(default = "default_exposure_bias")]
    pub exposure_bias: f32,
    #[serde(default = "default_msaa_samples")]
    pub msaa_samples: u32,
    #[serde(default = "default_ao_level")]
    pub ao_level: QualityLevel,
    #[serde(default = "default_shadow_mode")]
    pub shadow_mode: ShadowMode,
    #[serde(default = "default_pom_level")]
    pub pom_level: QualityLevel,
    #[serde(default = "default_bloom_enabled")]
    pub bloom_enabled: bool,
    #[serde(default = "default_fsr_sharpness")]
    pub fsr_sharpness: f32,
    /// FSR upscale preset (`off` keeps `resolution_scale`).
    #[serde(default, alias = "fsr")]
    pub fsr_mode: super::upscale::FsrMode,
    /// FSR 3 temporal vs FSR 1 spatial upscaler.
    #[serde(default)]
    pub upscaler_method: super::upscale::UpscalerMethod,
    /// CMAA2 post-tonemap anti-aliasing on the 1x MSAA path without DLSS / FSR 3 temporal AA.
    #[serde(default = "default_cmaa2_enabled")]
    pub cmaa2_enabled: bool,
}

impl Default for RenderQuality {
    fn default() -> Self {
        Self {
            resolution_scale: default_resolution_scale(),
            exposure_bias: default_exposure_bias(),
            msaa_samples: default_msaa_samples(),
            ao_level: default_ao_level(),
            shadow_mode: default_shadow_mode(),
            pom_level: default_pom_level(),
            bloom_enabled: default_bloom_enabled(),
            fsr_sharpness: default_fsr_sharpness(),
            fsr_mode: super::upscale::FsrMode::Off,
            upscaler_method: super::upscale::UpscalerMethod::Temporal,
            cmaa2_enabled: default_cmaa2_enabled(),
        }
    }
}

/// Wall-clock breakdown of one `render_frame_packet_for` call (diagnostics / benchmarks).
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameTiming {
    /// CPU scene prep before command encoding (camera, culling, animation, uniform uploads).
    pub cpu_prep_ms: f64,
    /// CPU command encoding of every pass plus `queue.submit`.
    pub cpu_encode_ms: f64,
    /// Blocking wait for the GPU to finish the frame and map the readback buffer.
    pub gpu_wait_ms: f64,
    /// Row-stride copy of the mapped readback buffer into the output packet.
    pub readback_copy_ms: f64,
    /// CPU prep split by stage: [camera, map vis/props/lights, actors/anim, smoke/fire/fx/decals, shadows prep, viewmodel prep, uniform uploads].
    pub prep_stage_ms: [f64; 7],
}

#[derive(Debug, Clone)]
pub(super) enum ModelRef {
    DefaultCt,
    DefaultT,
    DefaultWeapon(String),
    CachedAgent(AgentCacheKey),
    CachedWeapon(WeaponCacheKey),
}

pub(super) struct QueuedCosmetic {
    pub(super) model: ModelRef,
    pub(super) base_slot: u32,
    pub(super) bone_count: u32,
    pub(super) entity_key: u64,
}

pub(super) struct OwnedSmokeVoxelCaster {
    pub(super) id: u64,
    pub(super) origin_source: [f32; 3],
    pub(super) opacity: f32,
    pub(super) core_runs: Vec<SmokeVoxelRun>,
    pub(super) expanded_runs: Vec<SmokeVoxelRun>,
    pub(super) revision: u64,
}

pub(super) struct BvhRagdollSurface<'a> {
    pub(super) bvh: &'a WorldCollisionBvh,
}

impl RagdollSurfaceQuery for BvhRagdollSurface<'_> {
    fn sample_ground(&self, x: f32, y: f32, z: f32, _tick: Option<f64>) -> Option<f32> {
        let world = source_to_world([x, y, z]);
        self.bvh.ground_below(world, 20.0, 256.0).map(|h| h.point.y)
    }

    fn resolve_collision(
        &self,
        point: [f32; 3],
        radius: f32,
        _tick: Option<f64>,
    ) -> Option<RagdollContact> {
        let origin = source_to_world(point);
        let dirs = [
            Vec3::NEG_Y,
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Z,
            Vec3::NEG_Z,
            Vec3::Y,
        ];
        let mut deepest: Option<(f32, Vec3)> = None;
        for dir in dirs {
            if let Some(hit) = self.bvh.raycast(origin, dir, radius) {
                let depth = radius - hit.t;
                if depth > 0.0 && deepest.is_none_or(|(best_d, _)| depth > best_d) {
                    deepest = Some((depth, hit.normal));
                }
            }
        }
        deepest.map(|(depth, n)| RagdollContact {
            // Convert renderer Y-up normal back to Source Z-up (x, -z, y).
            normal: [n.x, -n.z, n.y],
            depth,
        })
    }
}

pub(super) fn encode_dense_voxels_to_runs(grid: &[u8]) -> Vec<SmokeVoxelRun> {
    let mut runs = Vec::new();
    let len = grid.len().min(u16::MAX as usize);
    let mut i = 0usize;
    while i < len {
        let d = grid[i];
        if d == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < len && grid[i] == d && (i - start) < u16::MAX as usize {
            i += 1;
        }
        runs.push(SmokeVoxelRun {
            start: start as u16,
            length: (i - start) as u16,
            density: d,
        });
    }
    runs
}

pub(super) fn pack_stickers(stickers: &[RenderStickerState]) -> [Option<[u32; 7]>; 5] {
    let mut out = [None; 5];
    for s in stickers {
        let idx = usize::from(s.slot);
        if idx < 5 && s.sticker_id > 0 {
            out[idx] = Some([
                s.sticker_id,
                s.wear.to_bits(),
                s.scale.to_bits(),
                s.rotation.to_bits(),
                s.offset_x.to_bits(),
                s.offset_y.to_bits(),
                0,
            ]);
        }
    }
    out
}

pub(super) fn hash_u64<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

pub(super) fn hash_u32<T: Hash>(value: &T) -> u32 {
    let h = hash_u64(value);
    (h ^ (h >> 32)) as u32
}

/// Caches a snapshot's round decal list at ingestion time (`scene3d_set_frame`) rather than at
/// render time. A frontend may then elide an unchanged list (empty events + same revision), and
/// back-to-back `set_frame` calls that coalesce before a single render can never drop the only
/// full copy of the list (the race that forced reverting 88f94d38).
pub(super) fn ingest_round_decal_events(
    cached_events: &mut Vec<RenderCombatEvent>,
    cached_revision: &mut Option<u64>,
    snap: &SceneFrameSnapshot,
) {
    if !snap.round_decal_events.is_empty()
        && (snap.round_decal_revision != *cached_revision || cached_events.is_empty())
    {
        cached_events.clone_from(&snap.round_decal_events);
        *cached_revision = snap.round_decal_revision;
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ApertureRect {
    pub vp_x: u32,
    pub vp_y: u32,
    pub vp_w: u32,
    pub vp_h: u32,
    pub uv: [f32; 4],
    pub scene_aspect: f32,
    pub letterboxed: bool,
}

/// Computes the exact letterboxed sub-viewport rectangle inside `(render_w, render_h)` so the
/// 3D scene projects at `camera_aspect_ratio` without cropping or stretching.
pub(crate) fn compute_aperture_rect(
    mode: CameraMode,
    render_w: u32,
    render_h: u32,
    camera_aspect: Option<f32>,
) -> ApertureRect {
    let full_aspect = render_w as f32 / render_h as f32;
    if !matches!(mode, CameraMode::Camera | CameraMode::Pov) {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: full_aspect,
            letterboxed: false,
        };
    }
    let Some(target) = camera_aspect.filter(|a| a.is_finite() && *a > 0.1) else {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: full_aspect,
            letterboxed: false,
        };
    };
    if (full_aspect - target).abs() < 0.005 {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: target,
            letterboxed: false,
        };
    }
    let (vp_x, vp_y, vp_w, vp_h) = if full_aspect > target {
        let vp_h = render_h;
        let vp_w = ((render_h as f32 * target).round() as u32).clamp(2, render_w);
        let vp_x = (render_w - vp_w) / 2;
        (vp_x, 0, vp_w, vp_h)
    } else {
        let vp_w = render_w;
        let vp_h = ((render_w as f32 / target).round() as u32).clamp(2, render_h);
        let vp_y = (render_h - vp_h) / 2;
        (0, vp_y, vp_w, vp_h)
    };
    let w_f = render_w as f32;
    let h_f = render_h as f32;
    ApertureRect {
        vp_x,
        vp_y,
        vp_w,
        vp_h,
        uv: [
            vp_x as f32 / w_f,
            vp_y as f32 / h_f,
            (vp_x + vp_w) as f32 / w_f,
            (vp_y + vp_h) as f32 / h_f,
        ],
        scene_aspect: vp_w as f32 / vp_h as f32,
        letterboxed: true,
    }
}

pub fn camera_matrices(rig: &CameraRig, aspect: f32) -> CameraMatrices {
    rig.matrices(aspect)
}
