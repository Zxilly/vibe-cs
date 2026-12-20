//! Full native Source 2 map lighting, extended materials, 3D skybox effects, ambient ropes,
//! and VXVS PVS + frustum visibility culling for wgpu (Vulkan / DX12).
//!
//! Designed for zero-conflict Wave 3 integration into [crate::engine::NativeSceneEngine]:
//! - [MapFullPipelines]: precompiled map_full.wgsl + sky.wgsl (effects & ropes) pipelines.
//! - [GpuMapLighting]: uploads NativeLocalIbl (octahedral Rgb9e5Ufloat mip atlas, 3D
//!   Rg32Uint lookup grid, OBB + SH probe storage buffer), Rg16Float environment_brdf LUT,
//!   aked_local_lights (Barn/Omni/Rect/Spot + 2D array cookies + illumination clip boxes),
//!   gradient + cubemap fog (NativeAtmosphere), and NativeWetWeather.
//! - [GpuMapMaterialExtended]: uploads all Source 2 material features (3-layer height/mask
//!   blend, ColorMatrix, water, glass, parallax, detail, self-illum, wetness, foliage wind &
//!   transmission, two-texture, scroll/animation, mip lpha_cutoffs).
//! - [GpuSkyEffects] & [GpuAmbientRopes]: 3D skybox cloud/beam layers & particle cables.
//! - [MapVisibilityCuller]: exact VXVS octree PVS bitset + frustum + clip-plane + distance-fade
//!   culling producing merged index draw ranges per batch.

mod ambient_particle_builder;
mod ambient_particle_styles;
mod ambient_particle_vpcf;
mod ambient_particles;
mod ambient_ropes;
mod ambient_spritecard;
mod ibl;
mod light_clusters;
mod lighting;
mod lighting_layout;
mod local_lights;
mod material_borders;
mod material_features;
mod material_upload;
mod pipeline_variants;
mod pipelines;
mod sky_effects;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_actor_lighting;
#[cfg(test)]
mod tests_ambient_water;
#[cfg(test)]
mod tests_glass;
#[cfg(test)]
mod tests_height_blend;
#[cfg(test)]
mod tests_light_clusters;
#[cfg(test)]
mod tests_lightmap_tail;
#[cfg(test)]
mod tests_pipelines;
#[cfg(test)]
mod tests_pixel_probes;
#[cfg(test)]
mod tests_surface_detail;
#[cfg(test)]
mod tests_water_ssr;
#[cfg(test)]
mod tests_wetness;
#[cfg(test)]
mod tests_world_blend;
mod uniforms;
mod visibility;

/// Active baked local lights uploaded per frame (binned into the froxel cluster grid).
pub const MAX_ACTIVE_LOCAL_LIGHTS: usize = 128;

/// Ambient cables and opaque combat props bind the same map and shadow groups.
pub(crate) fn prop_shader(source: &str) -> String {
    format!(
        "{source}\n{}\n{}",
        include_str!("../shaders/prop_lighting.wgsl"),
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL,
    )
}

pub use ambient_particle_builder::{AmbientParticleCpuData, build_ambient_particle_data};
pub use ambient_particle_styles::AmbientParticleStyle;
pub use ambient_particles::GpuAmbientParticles;
pub use ambient_ropes::{GpuAmbientRopes, sample_map_wind};
pub use light_clusters::{
    CLUSTER_COUNT, CLUSTER_MAX_LIGHTS, CLUSTER_X, CLUSTER_Y, CLUSTER_Z,
    COMPUTE_DEPTHBIN_CULLBITS_WGSL, COMPUTE_TILE_CULLBITS_WGSL, CullCategoryGpu, CullItemGpu,
    DepthBinCullParamsGpu, GpuLightCullBits, LightClusterGrid, TileCullParamsGpu,
    pack_sphere_cull_item,
};
pub use lighting::GpuMapLighting;
pub use lighting_layout::{
    create_map_lighting_bgl, fallback_native_lighting, upload_fallback_actor_lighting,
};
pub use material_upload::{ExtendedDrawBucket, GpuMapMaterialExtended};
pub use pipelines::{MapFullPipelines, MapFullSampledPipelines};
pub use sky_effects::{GpuSkyEffectLayer, GpuSkyEffects};
pub use uniforms::{
    AmbientParticleInstance, AmbientParticleUniforms, FullFrameUniforms, GpuLocalLight,
    GpuReflectionProbe, LightingUniforms, MapMaterialUniforms, RopeUniforms, RopeVertex,
    SkyEffectUniforms, SkyEffectVertex,
};
pub use visibility::{BatchVisibilityResult, MapVisibilityCuller, extract_frustum_planes};

pub(super) fn smooth_unit(v: f32) -> f32 {
    let t = v.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn color_matrix_rows(cm: &[f32; 12]) -> [[f32; 4]; 3] {
    [
        [cm[0], cm[1], cm[2], cm[3]],
        [cm[4], cm[5], cm[6], cm[7]],
        [cm[8], cm[9], cm[10], cm[11]],
    ]
}

/// Writes one height-blend layer's `correct` ColorMatrix rows (identity when absent),
/// matching `mapSceneMaterials.ts` `correctRows: l.correct ?? identityColorMatrix`.
pub(super) fn set_correct_rows(
    u: &mut MapMaterialUniforms,
    layer: usize,
    correct: Option<&[f32; 12]>,
) {
    const IDENTITY: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let rows = color_matrix_rows(correct.unwrap_or(&IDENTITY));
    u.correct_rows[layer * 3..layer * 3 + 3].copy_from_slice(&rows);
}
