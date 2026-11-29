//! A map's render geometry, materials and textures as the one `VMSC` artifact
//! the 3D preview loads. [`format`] describes the container.
//!
//! A surface whose material or colour texture is missing or cannot be read is
//! left out and counted, as are tool, sky, water, depth feathered and animated
//! surfaces. Too large a share of the first kind fails the map: it would not be
//! the map anymore.
//!
//! Texture coordinates are only meaningful up to whole repeats: pieces far from
//! the origin are moved back to keep their precision.
use std::collections::BTreeSet;

use crate::{
    MapRender, MapRenderReport, Result, SkipReason, SkippedMaterial, SourceAssetError, VpkArchive,
    VtexMip, VtexMipChain, decode_vtex_mask_chain, decode_vtex_mip_chain, map_render,
    read_compiled_resource,
};

mod encode;
mod format;
#[cfg(test)]
mod real_install;
#[cfg(test)]
mod tests;

use encode::{Textures, encode};
pub use format::validate_map_scene;

/// Part of the cache key of an artifact. Raise it whenever the same packages
/// would now give different bytes.
pub const MAP_SCENE_REVISION: u32 = 1;
/// No artifact is larger; the cache and every consumer use this bound.
pub const MAP_SCENE_MAX_BYTES: usize = 256 * 1024 * 1024;
/// Larger texture levels are not shipped.
const MAX_TEXTURE_EDGE: u32 = 512;
// Competitive maps lose at most a few hundred triangles to unusable materials.
// Without their addon package Eldorado lost 26% and Debris 57%, its ground
// among them. Beyond one triangle in this many the picture is not the map.
const MISSING_SHARE: u64 = 20;

#[derive(Debug)]
pub struct MapScene {
    /// The `VMSC` artifact.
    pub bytes: Vec<u8>,
    pub report: MapSceneReport,
}

#[derive(Debug, Default)]
pub struct MapSceneReport {
    /// What of the world was assembled and what was left out.
    pub world: MapRenderReport,
    pub batches: usize,
    pub materials: usize,
    pub textures: usize,
    pub texture_bytes: usize,
    pub vertices: u64,
    pub triangles: u64,
    /// Tint masks that could not be read; their surfaces are tinted all over.
    pub unread_tint_masks: Vec<String>,
    /// Furthest a quantised position lies from its source on any axis, in
    /// Source units.
    pub max_position_error: f32,
    /// The same for texture coordinates, in texels of the colour texture's
    /// largest shipped level.
    pub max_uv_error_texels: f32,
}

/// Build the scene of `map_name` from `packages`, in the order of
/// [`Cs2AssetStore::map_scene_package_paths`](crate::Cs2AssetStore::map_scene_package_paths):
/// each resource comes from the first package that holds it. Nothing is written
/// or cached.
///
/// # Errors
/// Fails when the world cannot be read, when more than one triangle in twenty
/// has a material or colour texture that cannot be used, when a package cannot
/// be read from disk or an archive of it is damaged, and with
/// [`SourceAssetError::LimitExceeded`] when the artifact would exceed
/// [`MAP_SCENE_MAX_BYTES`].
pub fn build_map_scene(packages: &[&VpkArchive], map_name: &str) -> Result<MapScene> {
    let render = map_render::assemble_packages(packages, map_name)?;
    finish(
        render,
        &mut PackageTextures(packages),
        map_name,
        MAP_SCENE_MAX_BYTES,
    )
}

/// The installed textures a scene asks for, by source name.
trait TextureSource {
    fn color(&mut self, name: &str) -> Result<VtexMipChain>;
    fn mask(&mut self, name: &str) -> Result<Vec<VtexMip>>;
}

struct PackageTextures<'a>(&'a [&'a VpkArchive]);

impl TextureSource for PackageTextures<'_> {
    fn color(&mut self, name: &str) -> Result<VtexMipChain> {
        decode_vtex_mip_chain(&read_compiled_resource(self.0, name)?, MAX_TEXTURE_EDGE)
    }

    fn mask(&mut self, name: &str) -> Result<Vec<VtexMip>> {
        decode_vtex_mask_chain(&read_compiled_resource(self.0, name)?, MAX_TEXTURE_EDGE)
    }
}

/// Gather the textures of an assembled world, drop what cannot be drawn, and
/// encode the rest.
fn finish(
    mut render: MapRender,
    source: &mut impl TextureSource,
    map_name: &str,
    limit: usize,
) -> Result<MapScene> {
    let mut report = MapSceneReport::default();
    let textures = gather(&mut render, source, &mut report)?;
    require_drawable(map_name, &render)?;
    let (bytes, stats) = encode(render.batches, textures, limit)?;
    Ok(MapScene {
        bytes,
        report: MapSceneReport {
            world: render.report,
            batches: stats.batches,
            materials: stats.materials,
            textures: stats.textures,
            texture_bytes: stats.texture_bytes,
            vertices: stats.vertices,
            triangles: stats.triangles,
            max_position_error: stats.max_position_error,
            max_uv_error_texels: stats.max_uv_error_texels,
            ..report
        },
    })
}

/// Decode every texture once. Batches whose colour texture fails move to the
/// skipped materials: nothing right could be drawn in its place.
fn gather(
    render: &mut MapRender,
    source: &mut impl TextureSource,
    report: &mut MapSceneReport,
) -> Result<Textures> {
    let mut textures = Textures::default();
    let mut failed = BTreeSet::new();
    let colors = render
        .batches
        .iter()
        .filter_map(|batch| batch.surface.color_texture.clone())
        .collect::<BTreeSet<_>>();
    for name in colors {
        match source.color(&name) {
            Ok(chain) => {
                textures.colors.insert(name, chain);
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => {
                failed.insert(name);
            }
        }
    }
    let skipped = &mut render.report.skipped_materials;
    render.batches.retain(|batch| {
        let drawable = batch
            .surface
            .color_texture
            .as_ref()
            .is_none_or(|name| !failed.contains(name));
        if !drawable {
            let skip = skipped
                .entry(batch.material.clone())
                .or_insert(SkippedMaterial {
                    reason: SkipReason::Texture,
                    triangles: 0,
                });
            skip.triangles = skip.triangles.saturating_add(batch.triangles.len() as u64);
        }
        drawable
    });

    let masks = render
        .batches
        .iter()
        .filter_map(|batch| batch.surface.tint_mask.clone())
        .collect::<BTreeSet<_>>();
    for name in masks {
        match source.mask(&name) {
            Ok(mips) => {
                textures.masks.insert(name, mips);
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => report.unread_tint_masks.push(name),
        }
    }
    Ok(textures)
}

/// Surfaces that belong in the picture but are missing from it may be at most
/// one triangle in twenty.
fn require_drawable(map_name: &str, render: &MapRender) -> Result<()> {
    let missing = || {
        render
            .report
            .skipped_materials
            .iter()
            .filter(|(_, skip)| skip.reason.is_missing())
    };
    let triangles = missing().fold(0_u64, |sum, (_, skip)| sum.saturating_add(skip.triangles));
    let drawn = render
        .batches
        .iter()
        .map(|batch| batch.triangles.len() as u64)
        .sum::<u64>();
    let total = triangles.saturating_add(drawn);
    let message = if triangles > total / MISSING_SHARE {
        let largest = missing()
            .max_by_key(|(_, skip)| skip.triangles)
            .map(|(name, skip)| format!("{name} ({:?})", skip.reason))
            .unwrap_or_default();
        format!(
            "{map_name}: {triangles} of {total} triangles have materials that cannot be drawn, \
             most of them {largest}"
        )
    } else if drawn == 0 {
        format!("{map_name} has no render geometry")
    } else {
        return Ok(());
    };
    Err(SourceAssetError::InvalidResource { offset: 0, message })
}
