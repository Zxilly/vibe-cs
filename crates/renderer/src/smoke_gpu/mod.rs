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

mod clouds;
mod lighting;
mod pipeline;
mod procedural;
mod render;
mod types;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};

use glam::Vec3;
use vibe_cs_source_assets::NativeActorProbes;

use crate::decals_gpu::WorldCollisionBvh;

use types::{
    CpuCloudSlot, DEFAULT_BULLET_RECLOSE_SEC, DEFAULT_HE_RECLOSE_SEC, HalfResTargets, SmokeCloudGpu,
};

pub use lighting::{bake_smoke_light, f16_to_f32, f32_to_f16};
pub use procedural::{
    eval_he_roof_clearance, generate_procedural_smoke_voxels, smoke_lifecycle_opacity,
};
pub use types::{
    MAX_SMOKE_BLAST_HOLES, MAX_SMOKE_BULLET_TUNNELS, MAX_SMOKE_CLOUDS,
    SMOKE_BLAST_COVERED_RADIUS, SMOKE_BLAST_OPEN_AIR_RADIUS, SMOKE_BLAST_ROOF_CLEARANCE_MIN,
    SMOKE_BLAST_ROOF_REACH, SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SMOKE_SLOT_EDGE, SMOKE_SPAN,
    SmokeBlastHole, SmokeBloomSlot, SmokeBulletTunnel, SmokeCloudInput, SmokeRenderParams,
    SmokeShadowSphere, SmokeTeam, SmokeVoxelRun, SmokeVoxelSnapshot, decode_smoke_field_cells,
};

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
    /// Half-resolution premultiplied HDR+alpha smoke buffer for temporal upscaler reactive masks,
    /// `None` when no smoke clouds are active this frame.
    #[must_use]
    pub fn active_color_view(&self) -> Option<&wgpu::TextureView> {
        if self.gpu_cloud_count == 0 {
            return None;
        }
        self.targets.as_ref().map(|t| &t.color_view)
    }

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
}
