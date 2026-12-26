//! Bounded, read-only access to locally installed Source 2 assets.
//!
//! The crate parses the documented VPK version 2 directory format without
//! invoking game tools. Every archive offset, path, allocation, and checksum
//! is validated before bytes are returned to callers.
//! [`load_native_map_scene`] assembles a map's geometry, textures, lighting,
//! dynamic props, and skies directly in memory for the native `wgpu` renderer
//! with zero intermediate binary serialization.

#![allow(
    clippy::missing_errors_doc,
    reason = "fallible public methods return the crate's documented SourceAssetError variants"
)]

mod bc6h;
mod closed_mesh;
mod cosmetics;
mod cs2;
mod error;
pub(crate) mod fast_serde;
mod geometry_binary;
mod hud_icons;
mod kv3;
mod map_geometry;
mod map_light_probes;
mod map_render;
mod map_scene;
mod material;
mod meshopt;
mod native_actors;
mod native_sprites;
mod overview;
mod resource;
mod vpk;
mod vtex;
mod watch3d_sources;

pub use closed_mesh::closed_triangle_components;
pub use cosmetics::*;
pub use cs2::*;
pub use error::{Result, SourceAssetError};
pub use geometry_binary::{decode_map_geometry, encode_map_geometry};
use kv3::decode_kv3;
pub use kv3::{Kv3Value, decode_physics_kv3};
pub use map_geometry::*;
pub use map_light_probes::{
    MAX_PROBE_IRRADIANCE_BYTES, MAX_PROBE_VOLUMES, NativeActorLightingGrid, NativeActorProbes,
    NativeProbeVolume, load_native_actor_probes,
};
pub use map_render::ambient::NativeTrail;
use map_render::{BatchLight, MapRender, MapRenderBatch};
pub use map_render::{LightingFallback, LightingReport, MapRenderReport};
pub use map_scene::{
    DynamicPropKind, Encoding, MapSceneReport, NativeAlphaMode, NativeAmbient, NativeAnimation,
    NativeAtmosphere, NativeBackdrop, NativeBatch, NativeBatchSection, NativeBlend,
    NativeBlendMask, NativeBloom, NativeBorder, NativeBorderColor, NativeBrdfLut,
    NativeCableMaterial, NativeColorLut, NativeColorOverlay, NativeDetail, NativeDetailMode,
    NativeDynamicProp, NativeExposure, NativeExposureMetering, NativeFacing, NativeFancyWater,
    NativeFlowWater, NativeFogLayer, NativeFoliage, NativeFoliageNoise, NativeFoliageSurface,
    NativeFoliageVolume, NativeFoliageWind, NativeGlass, NativeHeightLayer, NativeIblLookupGrid,
    NativeIblMip, NativeLayerBevel, NativeLayerBorder, NativeLayerOcclusion, NativeLayerSurface,
    NativeLightCookie, NativeLighting, NativeLightmap, NativeLocalIbl, NativeLocalLight,
    NativeLocalLightKind, NativeLocalLightShape, NativeMapScene, NativeMaterial, NativeMip,
    NativeOcclusionChannel, NativeParallax, NativeParallaxLayer, NativeParticleEmitter,
    NativeParticleKind, NativePostEffects, NativePostVolume, NativeReflectionProbe,
    NativeRopeSegment, NativeSelfIllum, NativeSky, NativeSkyEffectAddress, NativeSkyEffectBlend,
    NativeSkyEffectFade, NativeSkyEffectFeather, NativeSkyEffectLayer, NativeSkyEffectMask,
    NativeSkyEffectParams, NativeSkyEffects, NativeSoftness, NativeSunShadow, NativeSurfaceLayer,
    NativeTexture, NativeTonemap, NativeTransmissive, NativeTwoTexture, NativeVisibility,
    NativeVisibilityRun, NativeWater, NativeWaterFoamCaustics, NativeWaterShader,
    NativeWaterSkyboxFade, NativeWaterSsr, NativeWetHeight, NativeWetWeather, NativeWetness,
    NativeWind, SkyCamera, blend_post_volumes, load_native_map_scene,
    load_native_map_scene_with_store,
};
pub use material::SkipReason;
use material::{AlphaMode, SurfaceMaterial, read_compiled_resource};
pub use native_actors::{
    CharmCacheKey, CharmSpec, GloveCacheKey, GloveSpec, NAMETAG_MAX_CHARS, NAMETAG_TEXTURE_SIZE,
    NametagText, NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeActorPack,
    NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeClipEvent, NativeDirection,
    NativeEyeballParams, NativeIronsightOpacity, NativeKitSkeleton, NativeModelAttachment,
    NativeModelRole, NativeMotion, NativePoseClass, NativePoseClip, NativePoseTrack,
    NativeSkinScattering, NativeSkinnedModel, NativeSphericalAnisotropy, NativeStickerFinish,
    NativeStickerFinishKind, NativeWeaponDelta, NativeWeaponEntry, NativeWeaponLabel,
    NativeWeaponReload, PaintCacheKey, PaintSpec, StickerSlotKey, StickerSlotSpec,
    rasterize_nametag,
};
pub use native_actors::{
    NativeActorDetailTexture, NativeActorSelfIllum, NativeAoCapsule, NativeAoLut,
    NativeTwistConstraint,
};
pub use native_actors::{
    NativeRagdollBody, NativeRagdollCapsule, NativeRagdollDynamics, NativeRagdollJoint,
    NativeRagdollJointKind, NativeRagdollPhysics, NativeRagdollSphere,
};
pub use native_sprites::{
    DistanceAlpha, MotionScale, MuzzleLayer, NativeCasingEvent, NativeCasingMaterial,
    NativeCasingModel, NativeCasings, NativeFireTemplate, NativeNoiseTexture2d,
    NativeNoiseVolume3d, NativeSpriteFrame, NativeSpriteMotion, NativeSpriteSequence,
    NativeSpriteSheet, NativeUtilitySprites, ParticleBias, ParticleCurve, ParticleProfile,
    ParticleProfiles, ParticleRange, ParticleRope, ParticleSpark, ParticleTracer, ParticleTrail,
    ParticleVector, ScreenHitWarp, SparkLayer, TracerLayer, TrailBloomLayer, TrailRing,
    generate_procedural_blue_noise_2d, generate_procedural_smoke_noise_3d,
};
pub use overview::*;
use resource::Resource;
pub use vpk::*;
use vtex::read_vtex_cube;
pub use vtex::*;
pub use watch3d_sources::{
    WORLD_POSE_PATH, Watch3dSourcePlan, Watch3dSourceStats, Watch3dSourceTarget,
    Watch3dTextureUsage, Watch3dWorldPose, WorldBakedGeometry,
};

#[cfg(test)]
mod test_support;
