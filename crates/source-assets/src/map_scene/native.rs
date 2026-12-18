//! Direct in-memory Source 2 map scene representation for the native Rust `wgpu` renderer.
//!
//! Eliminates browser-oriented quantization (`f32 -> u16`), JSON manifest serialization,
//! flat binary container copying, and CRC32 framing: geometry, compressed BC textures,
//! baked lighting, probes, local IBL, PVS visibility, ambient effects, and full material
//! shader data flow directly from VPK parsing in `crates/source-assets` into `crates/renderer`.

mod assemble;
mod builder;
mod builder_material;
mod convert;
mod lighting_convert;
mod lighting_types;
mod material_effects_types;
mod material_types;
mod scene_types;
#[cfg(test)]
mod tests;

pub(super) use assemble::assemble_native_scene;
pub use lighting_types::{
    NativeAtmosphere, NativeBloom, NativeBrdfLut, NativeColorLut, NativeExposure,
    NativeExposureMetering, NativeFogLayer, NativeIblLookupGrid, NativeIblMip, NativeLightCookie,
    NativeLighting, NativeLightmap, NativeLocalIbl, NativeLocalLight, NativeLocalLightKind,
    NativeLocalLightShape, NativePostEffects, NativePostVolume, NativeReflectionProbe,
    NativeSunShadow, NativeTonemap, NativeWetWeather, blend_post_volumes,
};
pub use material_effects_types::{
    NativeBatch, NativeBatchSection, NativeDetail, NativeDetailMode, NativeDynamicProp,
    NativeFoliage, NativeFoliageNoise, NativeFoliageSurface, NativeFoliageVolume,
    NativeFoliageWind, NativeGlass, NativeMaterial, NativeParallax, NativeParallaxLayer,
    NativeSelfIllum, NativeTransmissive, NativeVisibility, NativeVisibilityRun, NativeWetHeight,
    NativeWetness,
};
pub use material_types::{
    Encoding, NativeAlphaMode, NativeAnimation, NativeBlend, NativeBlendMask, NativeBorder,
    NativeBorderColor, NativeColorOverlay, NativeFacing, NativeFancyWater, NativeFlowWater,
    NativeHeightLayer, NativeLayerBevel, NativeLayerBorder, NativeLayerOcclusion,
    NativeLayerSurface, NativeMip, NativeOcclusionChannel, NativeSoftness, NativeSurfaceLayer,
    NativeTexture, NativeTwoTexture, NativeWater, NativeWaterFoamCaustics, NativeWaterShader,
    NativeWaterSkyboxFade, NativeWaterSsr,
};
pub(crate) use scene_types::{
    DynamicProp, DynamicPropIdentity, LightmapImage, SceneBackdrop, bounds,
};
pub use scene_types::{
    DynamicPropKind, NativeAmbient, NativeBackdrop, NativeCableMaterial, NativeMapScene,
    NativeParticleEmitter, NativeParticleKind, NativeRopeSegment, NativeSky,
    NativeSkyEffectAddress, NativeSkyEffectBlend, NativeSkyEffectFade, NativeSkyEffectFeather,
    NativeSkyEffectLayer, NativeSkyEffectMask, NativeSkyEffectParams, NativeSkyEffects, NativeWind,
    SkyCamera,
};
pub(super) use scene_types::{NativeInput, NativeSkyInput, Textures};
