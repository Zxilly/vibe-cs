//! Direct GPU uploader and runtime holder for in-memory [NativeMapScene] objects over the
//! full Source 2 map_full.wgsl pipeline (GpuMapLighting, GpuMapMaterialExtended,
//! GpuSkyEffects, GpuAmbientRopes, MapVisibilityCuller, ActorProbesGpu, and
//! WorldCollisionBvh).

mod dynamic_props;
mod mega_buffers;
pub(crate) mod prop_motion;
pub(crate) mod sky_camera;
#[cfg(test)]
mod tests_tangent;
mod textures;
mod upload;
mod vertices;

use std::sync::Arc;

use glam::Vec3;
use vibe_cs_source_assets::{
    DynamicPropKind, NativeActorProbes, NativeBloom, NativeColorLut, NativeExposure,
    NativeLocalLight, NativeSunShadow, NativeTonemap, NativeWind, SkyCamera,
};

use crate::{
    actor_probes_gpu::ActorProbesGpu,
    decals_gpu::WorldCollisionBvh,
    map_lighting_gpu::{
        GpuAmbientParticles, GpuAmbientRopes, GpuMapLighting, GpuMapMaterialExtended,
        GpuSkyEffects, MapVisibilityCuller,
    },
};

#[allow(unused_imports)]
pub(crate) use dynamic_props::prop_model_matrix;
#[allow(unused_imports)]
pub(crate) use textures::{FallbackViews, upload_fallback_textures, upload_native_texture_2d};
pub use vertices::is_opaque_or_cutout_bucket;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawBucket {
    OpaqueFront,
    OpaqueDouble,
    CutoutFront,
    CutoutDouble,
    Blend,
    Additive,
    Multiply,
    Mod2x,
}

#[derive(Debug)]
pub struct GpuBatch {
    /// Original index inside `NativeMapScene::batches` (used to look up `MapVisibilityCuller` results).
    pub batch_index: usize,
    pub order: i32,
    pub overlay: bool,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    /// First index of this batch inside `index_buffer` (shared mega buffer for static map geometry).
    pub first_index: u32,
    /// Vertex offset added to every index (shared mega buffer for static map geometry).
    pub base_vertex: i32,
    pub material: GpuMapMaterialExtended,
}

#[derive(Debug)]
pub struct GpuDynamicProp {
    pub entity_index: usize,
    pub kind: DynamicPropKind,
    pub name: Option<String>,
    pub pivot_source: [f32; 3],
    pub pivot_world: Vec3,
    pub initially_visible: bool,
    pub initial_angles: [f32; 3],
    pub visible: bool,
    pub current_angles: [f32; 3],
    /// Degrees per second about Source pitch, yaw and roll (`func_rotating`).
    pub angular_velocity: Option<[f32; 3]>,
    /// Centre and half extents of the geometry in the prop's Y-up model space.
    pub burst_center_local: Vec3,
    pub burst_half_extents: Vec3,
    pub replay_entity: Option<usize>,
    pub batches: Vec<GpuBatch>,
}

/// Bit-exact cache key `(eye_bits, view_proj_bits, clip_plane_bits)` for map lighting and culling.
pub type MapCullKey = ([u32; 3], [[u32; 4]; 4], [u32; 4]);

pub struct GpuMapScene {
    pub generation: u64,
    pub world_min: Vec3,
    pub world_max: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sky_sun_dir: Vec3,
    pub sky_sun_color: Vec3,
    pub sun_shadow: Option<NativeSunShadow>,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    pub has_lightmap: bool,
    pub has_dir_lightmap: bool,
    pub has_lm_shadows: bool,
    pub shadow_mask: [f32; 4],
    pub has_sky_cube: bool,
    pub sky_max_lod: f32,
    pub exposure: f32,
    pub exposure_params: NativeExposure,
    pub tonemap: NativeTonemap,
    pub bloom: Option<NativeBloom>,
    pub color_correction: Option<NativeColorLut>,
    pub post_volumes: Vec<vibe_cs_source_assets::NativePostVolume>,
    pub baked_local_lights: Vec<NativeLocalLight>,
    /// Precomputed `(world_center, cull_radius)` for each entry of `baked_local_lights`.
    pub light_bounds_cache: Vec<(Vec3, f32)>,
    pub wind: Option<NativeWind>,
    pub wind_dir_world: Vec3,
    pub backdrop_intensity: [f32; 3],
    pub backdrop_yaw_rad: f32,
    pub backdrop_shader_rot_rad: f32,
    pub backdrop_horizon: f32,
    pub backdrop_gain: f32,
    pub sky_ref_world: Option<(Vec3, SkyCamera)>,

    pub sky_cube_view: wgpu::TextureView,
    lm_irr_view: wgpu::TextureView,
    lm_dir_view: wgpu::TextureView,
    lm_sh_view: wgpu::TextureView,
    samp_repeat: wgpu::Sampler,
    samp_clamp: wgpu::Sampler,

    pub frame_uniform_buf: wgpu::Buffer,
    pub water_frame_uniform_buf: wgpu::Buffer,
    pub sky_frame_uniform_buf: wgpu::Buffer,
    pub sky_uniform_buf: wgpu::Buffer,
    pub frame_bg: wgpu::BindGroup,
    pub sky_frame_bg: wgpu::BindGroup,
    pub sky_bg: wgpu::BindGroup,

    pub lighting: GpuMapLighting,
    pub actor_probes: ActorProbesGpu,
    pub raw_actor_probes: Option<Arc<NativeActorProbes>>,
    pub sky_effects: GpuSkyEffects,
    /// Horizon distance `max(grad.end, cube.end)` for CS2 backdrop atmospheric fog transfer.
    pub sky_horizon_fog_dist: f32,
    /// `NativeSky.ambient` ropes, in skybox space.
    pub sky_ambient_ropes: Option<GpuAmbientRopes>,
    pub ambient_ropes: Option<GpuAmbientRopes>,
    pub ambient_particles: Option<GpuAmbientParticles>,
    pub visibility: MapVisibilityCuller,
    pub collision_bvh: WorldCollisionBvh,

    pub world_batches: Vec<GpuBatch>,
    /// Per `batch_index` flag indicating whether that static world batch has authored distance fade.
    pub batch_has_distance_fade: Vec<bool>,
    /// End index of opaque/cutout batches in `world_batches` (`0..opaque_end`).
    pub opaque_end: usize,
    /// End index of water batches in `world_batches` (`opaque_end..water_end`); transparent non-water is `water_end..`.
    pub water_end: usize,
    pub sky_batches: Vec<GpuBatch>,
    pub dynamic_props: Vec<GpuDynamicProp>,
    pub has_water: bool,
    /// Any world or dynamic-prop batch draws in `ExtendedDrawBucket::Glass` (screen-space refraction).
    /// World-space AABBs of water-surface batches (eye-submersion test for POV screen FX).
    pub water_bounds: Vec<(Vec3, Vec3)>,
    /// True when any water AABB intersects the current camera frustum (refreshed every cull).
    pub water_in_view: bool,
    /// Cached `(eye_bits, view_proj_bits, clip_plane_bits)` of the last local-light + visibility cull.
    pub last_cull_key: Option<MapCullKey>,
    /// Monotonic counter incremented every time shared map local-light / visibility state updates.
    pub cull_epoch: u64,
    pub upload_ms: f64,
}

impl std::fmt::Debug for GpuMapScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMapScene")
            .field("generation", &self.generation)
            .field("world_batches", &self.world_batches.len())
            .field("sky_batches", &self.sky_batches.len())
            .field("dynamic_props", &self.dynamic_props.len())
            .field("has_water", &self.has_water)
            .field("upload_ms", &self.upload_ms)
            .finish_non_exhaustive()
    }
}

impl GpuMapScene {
    /// Creates a `@group(0)` frame bind group referencing a viewport's resolved opaque scene color
    /// and depth. Water draws before smoke and uses its own camera buffer.
    /// Forward transparency draws after smoke and reads this frame's depth slab.
    pub fn create_surface_frame_bg(
        &self,
        device: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        opaque_color_view: &wgpu::TextureView,
        opaque_depth_view: &wgpu::TextureView,
        smoke_moments: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        let uniform = if smoke_moments.is_some() {
            &self.frame_uniform_buf
        } else {
            &self.water_frame_uniform_buf
        };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("map-surface-frame-bg"),
            layout: frame_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.lm_irr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.lm_dir_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.lm_sh_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.sky_cube_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(opaque_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(opaque_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&self.samp_repeat),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.samp_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(
                        smoke_moments.unwrap_or(opaque_depth_view),
                    ),
                },
            ],
        })
    }
}

impl GpuMapScene {
    #[inline]
    #[must_use]
    pub fn batch_has_distance_fade(&self, batch_index: usize) -> bool {
        self.batch_has_distance_fade
            .get(batch_index)
            .copied()
            .unwrap_or(false)
    }

    /// Conservative frustum test of the water AABBs (padded for wave displacement / TAA jitter).
    pub fn water_intersects_frustum(&self, view_proj: glam::Mat4) -> bool {
        const PAD: f32 = 32.0;
        let planes = crate::map_lighting_gpu::extract_frustum_planes(view_proj);
        self.water_bounds.iter().any(|(bmin, bmax)| {
            let (lo, hi) = (*bmin - Vec3::splat(PAD), *bmax + Vec3::splat(PAD));
            planes.iter().all(|p| {
                let x = if p.x >= 0.0 { hi.x } else { lo.x };
                let y = if p.y >= 0.0 { hi.y } else { lo.y };
                let z = if p.z >= 0.0 { hi.z } else { lo.z };
                p.x * x + p.y * y + p.z * z + p.w >= 0.0
            })
        })
    }
}
