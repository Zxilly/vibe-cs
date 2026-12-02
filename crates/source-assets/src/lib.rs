//! Bounded, read-only access to locally installed Source 2 assets.
//!
//! The crate parses the documented VPK version 2 directory format without
//! invoking game tools. Every archive offset, path, allocation, and checksum
//! is validated before bytes are returned to callers. A bounded two-dimensional
//! compiled-texture subset converts verified radar assets into browser images;
//! unsupported texture formats are reported instead of guessed.
//! [`build_map_scene`] turns a map's render geometry, entity props, materials,
//! baked lighting and skies into the artifact the 3D preview loads;
//! [`build_player_kit`], [`build_agent`] and [`build_weapon`] build its players.

#![allow(
    clippy::missing_errors_doc,
    reason = "fallible public methods return the crate's documented SourceAssetError variants"
)]

mod bc6h;
mod closed_mesh;
mod container;
mod cosmetics;
mod cs2;
mod error;
mod geometry_binary;
mod hud_icons;
mod kv3;
mod map_geometry;
mod map_light_probes;
mod map_render;
mod map_scene;
mod material;
mod meshopt;
mod overview;
mod player_assets;
mod resource;
mod utility_sprites;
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
pub use map_light_probes::{
    MAP_LIGHT_PROBES_MAX_BYTES, MAP_LIGHT_PROBES_REVISION, build_map_light_probes,
    validate_map_light_probes,
};
use map_render::{BatchLight, MapRender, MapRenderBatch};
pub use map_render::{
    LightingFallback, LightingReport, MapRenderReport, ModelSkip, SkippedMaterial, SkippedModel,
};
pub use map_scene::{
    MAP_SCENE_MAX_BYTES, MAP_SCENE_REVISION, MapScene, MapSceneReport, build_map_scene,
    validate_map_scene,
};
#[cfg(test)]
use material::ColorAdjust;
pub use material::SkipReason;
use material::{AlphaMode, SurfaceMaterial, read_compiled_resource};
pub use overview::*;
pub use player_assets::{
    AGENT_REVISION, PLAYER_ASSET_MAX_BYTES, PLAYER_KIT_REVISION, WEAPON_REVISION,
    build_agent_appearance, build_player_kit, build_weapon_appearance, player_asset_packages,
    validate_agent, validate_player_kit, validate_weapon,
};
use resource::Resource;
pub use utility_sprites::{
    UTILITY_SPRITES_MAX_BYTES, UTILITY_SPRITES_REVISION, build_utility_sprites,
    validate_utility_sprites,
};
pub use vpk::*;
pub use vtex::*;
use vtex::{decode_vtex_atlas_chain, read_vtex_cube};

#[cfg(test)]
mod test_support;
