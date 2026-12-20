//! Native Vulkan/DX12 wgpu dynamic shadow & combat point-light system.
//!
//! Implements the complete Source 2 / CS2 dynamic shadowing and transient combat light pipeline:
//! - **Up-to-4-Cascade Sun Shadow Map (CSM)**: a 2048×2048 near cascade and three 1024×1024
//!   cascades with texel-snapped frustums, separate cached static-world and dynamic depth,
//!   and hardware comparison sampling.
//! - **4×4 512px Local Dynamic Shadow Atlas**: 2048×2048 Depth32Float atlas split into sixteen
//!   512×512 tiles: 4 directional tiles (row 0) for Spot/Barn/Rect lights plus 2×6 planar cube-face
//!   tiles (rows 1–3) for up to 2 full-sphere Omni shadow casters.
//! - **Volumetric smoke** contributes stochastic depth to the dynamic sun cascades
//!   using the same interpolated density fields and clock as the view rays.
//! - **4-Slot Dynamic Combat Point Lights**: GPU uniforms for planted C4
//!   LED pulses, molotov/incendiary fire glow, and HE detonation flashes with smooth quadratic
//!   falloff.
//!
//! Exposes a single @group(3) bind group ([ShadowSystem::bind_group_layout] /
//! [ShadowSystem::bind_group]) and [SHADOW_SAMPLE_WGSL] for direct inclusion in map and actor
//! fragment shaders.

mod frustum;
mod local_shadows;
mod omni_shadows;
pub use omni_shadows::OmniShadowUniforms;
mod pipelines;
mod sampling;
mod sun_csm;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_local_bias;
#[cfg(test)]
mod tests_muzzle;
#[cfg(test)]
mod tests_omni;
#[cfg(test)]
mod tests_smoke;
#[cfg(test)]
mod tests_vulkan;
mod types;
mod uniforms;

use glam::{Mat4, Vec4};

use crate::map_gpu::GpuMapScene;

pub use types::{
    DynamicPointLight, ShadowActorRenderList, ShadowCasterBounds, ShadowCosmeticDraw,
    ShadowFrameInput, ShadowFrameReport, ShadowQuality,
};
pub use uniforms::{ShadowPassUniforms, ShadowSystemUniforms, create_shadow_sample_bgl};

use uniforms::{CascadeState, LocalShadowSlotState};

/// Shared WGSL shadow uniform definitions and sampling functions (`@group(3)`) for direct
/// composition into `map.wgsl` and `actor.wgsl` / `actor_pbr.wgsl`.
pub const SHADOW_SAMPLE_WGSL: &str = concat!(
    include_str!("../shaders/ao_lights.wgsl"),
    "\n",
    include_str!("../shaders/shadow_sample.wgsl")
);

/// Depth-only caster pipelines WGSL source (`shadow.wgsl`).
pub const SHADOW_CASTER_WGSL: &str = include_str!("../shaders/shadow.wgsl");

/// Cascade 0 (near, tight around camera/players) resolution in texels.
pub const SUN_CASCADE_0_SIZE: u32 = 2048;
/// Cascade 1 (far, world overview) resolution in texels (rendered inside layer 1 of the 2048 array).
pub const SUN_CASCADE_1_SIZE: u32 = 1024;
/// Maximum sun cascades (CS2 Low/Fast=1, Medium=2, High=3, Very High/Ultra=4).
pub const MAX_SUN_CASCADES: usize = 4;
const NEAR_STATIC_LAYER: usize = MAX_SUN_CASCADES;
const BAKED_SHADOW_CASCADES: usize = 2;
const STATIC_SUN_LAYERS: usize = NEAR_STATIC_LAYER + BAKED_SHADOW_CASCADES;
/// Per-cascade resolution: one 2048 near map, then 1024 sub-viewports in the shared depth array.
pub const SUN_CASCADE_SIZES: [u32; MAX_SUN_CASCADES] = [
    SUN_CASCADE_0_SIZE,
    SUN_CASCADE_1_SIZE,
    SUN_CASCADE_1_SIZE,
    SUN_CASCADE_1_SIZE,
];
// Only the upper-left quadrant of this dynamic layer holds world depth.
// Leave a cleared border on every side of the eye-space tile for filtered taps.
const VIEWMODEL_SUN_LAYER: usize = 1;
const VIEWMODEL_SUN_BORDER: u32 = 32;
const VIEWMODEL_SUN_ORIGIN: u32 = SUN_CASCADE_SIZES[VIEWMODEL_SUN_LAYER] + VIEWMODEL_SUN_BORDER;
const VIEWMODEL_SUN_SIZE: u32 = SUN_CASCADE_0_SIZE - VIEWMODEL_SUN_ORIGIN - VIEWMODEL_SUN_BORDER;
/// Resolution of each tile inside the 4×4 local dynamic shadow atlas.
pub const LOCAL_SHADOW_TILE_SIZE: u32 = 512;
/// Total resolution of the 4×4 local dynamic shadow atlas (`4 * 512 = 2048`).
pub const LOCAL_SHADOW_ATLAS_SIZE: u32 = LOCAL_SHADOW_TILE_SIZE * LOCAL_ATLAS_GRID as u32;
/// Tiles per row / column of the square local atlas (4×4 grid: 4 directional + 2 omni × 6 faces).
pub(super) const LOCAL_ATLAS_GRID: usize = 4;
/// Total 512px tiles inside the local atlas (each owns one depth-pass uniform + bind group).
pub(super) const LOCAL_ATLAS_TILE_COUNT: usize = LOCAL_ATLAS_GRID * LOCAL_ATLAS_GRID;
/// Maximum number of simultaneous directional local dynamic shadow casters (row 0 of the 4×4 atlas).
pub const MAX_LOCAL_SHADOW_SLOTS: usize = 4;
/// Maximum number of simultaneous full-sphere 6-face omni dynamic shadow casters.
pub const MAX_OMNI_SHADOW_CASTERS: usize = 2;
/// Maximum number of transient dynamic combat point lights.
pub const MAX_DYNAMIC_POINT_LIGHTS: usize = 4;

pub(super) const SUN_DIR_LEN_SQ_EPS: f32 = 1e-8;

pub(super) const LOCAL_ATLAS_TILES: [[f32; 4]; MAX_LOCAL_SHADOW_SLOTS] = [
    [0.0, 0.0, 0.25, 0.25],
    [0.25, 0.0, 0.25, 0.25],
    [0.5, 0.0, 0.25, 0.25],
    [0.75, 0.0, 0.25, 0.25],
];

/// Converts right-handed wgpu/Vulkan clip coordinates (x, y in [-1, 1], z in [0, 1])
/// into top-left-origin texture coordinates (u, v, z in [0, 1]).
pub(super) const CLIP_TO_TEX_WGPU: Mat4 = Mat4::from_cols(
    Vec4::new(0.5, 0.0, 0.0, 0.0),
    Vec4::new(0.0, -0.5, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 1.0, 0.0),
    Vec4::new(0.5, 0.5, 0.0, 1.0),
);

/// Complete native Vulkan/DX12 `wgpu` dynamic shadow & combat point-light subsystem.
pub struct ShadowSystem {
    // Publicly consumed `@group(3)` sampling bind group layout & bind group.
    sample_bgl: wgpu::BindGroupLayout,
    sample_bg: wgpu::BindGroup,
    sample_textures: sampling::ShadowSampleTextures,
    sample_uniform_buf: wgpu::Buffer,
    uniforms: ShadowSystemUniforms,
    actor_skin_bgl: wgpu::BindGroupLayout,

    // Dynamic and cached static sun depth, including near-world depth for lightmapped maps.
    sun_depth_tex: wgpu::Texture,
    sun_depth_layer_views: [wgpu::TextureView; MAX_SUN_CASCADES],
    static_sun_depth_tex: wgpu::Texture,
    static_sun_depth_layer_views: [wgpu::TextureView; STATIC_SUN_LAYERS],

    // 4×4 512px local light dynamic shadow atlas (2048×2048 Depth32Float).
    local_depth_tex: wgpu::Texture,
    local_depth_view: wgpu::TextureView,

    // Pre-allocated per-pass uniform buffers & bind groups for sun cascades and 4×4 local tiles.
    sun_pass_uniform_bufs: [wgpu::Buffer; MAX_SUN_CASCADES],
    sun_pass_bgs: [wgpu::BindGroup; MAX_SUN_CASCADES],
    viewmodel_sun_buf: wgpu::Buffer,
    viewmodel_sun_bg: wgpu::BindGroup,
    local_pass_uniform_bufs: [wgpu::Buffer; LOCAL_ATLAS_TILE_COUNT],
    local_pass_bgs: [wgpu::BindGroup; LOCAL_ATLAS_TILE_COUNT],

    // Depth-only caster pipelines.
    map_opaque_pipeline: wgpu::RenderPipeline,
    map_cutout_pipeline: wgpu::RenderPipeline,
    actor_opaque_pipeline: wgpu::RenderPipeline,
    actor_cutout_pipeline: wgpu::RenderPipeline,

    smoke_pipeline: wgpu::RenderPipeline,

    // Frame & cache state.
    cascades: [CascadeState; MAX_SUN_CASCADES],
    active_sun_cascades: usize,
    sun_enabled: bool,
    local_slots: [LocalShadowSlotState; MAX_LOCAL_SHADOW_SLOTS],
    active_local_count: usize,
    // Up to 2 full-sphere omni casters (6 planar cube-face tiles each).
    omni_slots: [omni_shadows::OmniShadowSlotState; MAX_OMNI_SHADOW_CASTERS],
    active_omni_count: usize,
}

impl std::fmt::Debug for ShadowSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShadowSystem")
            .field("sun_enabled", &self.sun_enabled)
            .field("active_sun_cascades", &self.active_sun_cascades)
            .field("active_local_count", &self.active_local_count)
            .field("active_omni_count", &self.active_omni_count)
            .finish_non_exhaustive()
    }
}

impl ShadowSystem {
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

    /// Forces active cascades to redraw cached static world geometry on the next frame.
    pub fn invalidate_static_cache(&mut self) {
        for cascade in &mut self.cascades {
            cascade.invalidate();
        }
    }

    /// Returns the most recently prepared GPU uniform block.
    pub fn uniforms(&self) -> &ShadowSystemUniforms {
        &self.uniforms
    }

    /// Returns the 4-layer sun CSM `Depth32Float` texture holding only dynamic casters.
    pub fn sun_depth_texture(&self) -> &wgpu::Texture {
        &self.sun_depth_tex
    }

    /// Returns the static sun cascades and the two near layers for lightmapped maps.
    pub fn static_sun_depth_texture(&self) -> &wgpu::Texture {
        &self.static_sun_depth_tex
    }

    /// Returns the 4×4 512px (`2048×2048`) local light `Depth32Float` atlas texture.
    pub fn local_depth_texture(&self) -> &wgpu::Texture {
        &self.local_depth_tex
    }

    /// The up-to-4 transient combat point lights selected by the last `prepare_frame`
    /// (`[pos, radius]`, `[color, intensity]`, count), shared with volumetric smoke so muzzle
    /// flashes, flashbangs, HE blasts and molotovs light the cloud interior.
    #[must_use]
    pub fn dynamic_point_light_uniforms(
        &self,
    ) -> (
        [[f32; 4]; MAX_DYNAMIC_POINT_LIGHTS],
        [[f32; 4]; MAX_DYNAMIC_POINT_LIGHTS],
        u32,
    ) {
        (
            self.uniforms.point_pos_radius,
            self.uniforms.point_color_intensity,
            self.uniforms.sun_crossfade_counts[2].max(0.0) as u32,
        )
    }

    /// Returns the vertex-only skinned actor depth pipeline (exposed for callers with purely
    /// opaque actor meshes and pipeline compilation verification).
    pub fn actor_opaque_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.actor_opaque_pipeline
    }

    /// Convenience helper invoking both [`Self::render_sun_cascades`] and
    /// [`Self::render_local_atlas`] for a loaded [`GpuMapScene`] and optional skinned actors.
    pub fn render_map_shadows(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        map: Option<&GpuMapScene>,
        actors: Option<ShadowActorRenderList<'_>>,
        viewmodel: Option<ShadowActorRenderList<'_>>,
        smoke: &crate::smoke_gpu::VolumetricSmokeSystem,
    ) {
        let dynamic_props = map.map_or(&[][..], |m| m.dynamic_props.as_slice());
        // Lightmapped maps need near world depth for viewmodels and fine geometric shadows.
        let (static_world, near_world) = match map {
            Some(m) if m.has_lm_shadows => (&[][..], m.world_batches.as_slice()),
            Some(m) => (m.world_batches.as_slice(), &[][..]),
            None => (&[][..], &[][..]),
        };
        self.render_sun_cascades(
            encoder,
            static_world,
            near_world,
            dynamic_props,
            actors,
            viewmodel,
            Some(smoke),
        );
        // Local lights in Source 2 already have baked static shadows in the map lightmap, so
        // dynamic props + posed actors cast into the 4×4 local atlas without redrawing static world.
        self.render_local_atlas(encoder, &[], dynamic_props, actors);
    }
}
