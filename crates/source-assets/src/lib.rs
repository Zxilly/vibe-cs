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
mod geometry_binary;
mod hud_icons;
mod kv3;
mod map_geometry;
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

pub use closed_mesh::closed_triangle_components;
pub use cosmetics::*;
pub use cs2::*;
pub use error::{Result, SourceAssetError};
pub use geometry_binary::{decode_map_geometry, encode_map_geometry};
use kv3::decode_kv3;
pub use kv3::{Kv3Value, decode_physics_kv3};
pub use map_geometry::*;
use map_render::{BatchLight, MapRender, MapRenderBatch};
pub use map_render::{
    LightingFallback, LightingReport, MapRenderReport, ModelSkip, SkippedMaterial, SkippedModel,
};
pub use map_scene::{
    DynamicPropKind, Encoding, MapSceneReport, NativeAlphaMode, NativeBackdrop, NativeBatch,
    NativeBlend, NativeDynamicProp, NativeHeightLayer, NativeLighting, NativeLightmap,
    NativeMapScene, NativeMaterial, NativeMip, NativeSky, NativeTexture, NativeTonemap, SkyCamera,
    load_native_map_scene,
};
pub use material::SkipReason;
use material::{AlphaMode, SurfaceMaterial, read_compiled_resource};
pub use native_actors::{
    NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeActorPack, NativeBoneTransform,
    NativePoseClip, NativeSkinnedModel,
};
pub use native_sprites::{
    DistanceAlpha, NativeFireTemplate, NativeNoiseTexture2d, NativeNoiseVolume3d,
    NativeSpriteFrame, NativeSpriteSequence, NativeSpriteSheet, NativeUtilitySprites,
    ParticleCurve, ParticleProfile, ParticleProfiles, ParticleRange, ParticleVector,
    generate_procedural_blue_noise_2d, generate_procedural_smoke_noise_3d,
};
pub use overview::*;
use resource::Resource;
pub use vpk::*;
use vtex::read_vtex_cube;
pub use vtex::*;

#[cfg(test)]
mod test_support;
