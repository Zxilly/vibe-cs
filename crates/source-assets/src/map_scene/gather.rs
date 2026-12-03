//! Reading the textures the assembled materials name, and settling what a
//! surface becomes when one of them cannot be used.
use std::{
    collections::{BTreeMap, BTreeSet},
    convert,
    sync::atomic::{AtomicUsize, Ordering},
};

use rayon::prelude::*;

use super::{
    Blend, Channel, MapSceneReport, TextureSource,
    encode::Textures,
    shading::{Affine, Slot, SurfaceLayer},
};
use crate::{
    MapRender, MapRenderBatch, Result, SkipReason, SkippedMaterial, SourceAssetError,
    SurfaceMaterial, VtexMip, VtexMipChain,
};

/// Largest shipped level of textures that are seen as colour.
const COLOR_EDGE: u32 = 512;
/// The same for textures that only steer the shading: heights, blend masks,
/// colour variation and the two water sheets.
const DATA_EDGE: u32 = 256;

/// A further texture of a blend or water material and its shipped edge.
type Further<'a> = (&'a str, u32, Slot);

fn colour(name: &str, edge: u32) -> Further<'_> {
    (name, edge, Slot::Colour)
}

/// The further textures of a surface.
fn layer_textures(surface: &SurfaceMaterial) -> Vec<Further<'_>> {
    let mut textures = Vec::new();
    match surface.blend.as_deref() {
        Some(Blend::Height {
            layers, overlay, ..
        }) => {
            for layer in layers {
                textures.push(colour(&layer.texture, COLOR_EDGE));
                textures.push(colour(&layer.height, DATA_EDGE));
            }
            textures.extend(overlay.iter().map(|o| colour(&o.texture, DATA_EDGE)));
        }
        Some(Blend::Mask { layer2, mask, .. }) => {
            textures.push(colour(layer2, COLOR_EDGE));
            textures.extend(mask.iter().map(|mask| {
                // Only a mask read from red can be a single channel.
                let slot = if mask.params.channel == Channel::R {
                    Slot::ColourOrMask
                } else {
                    Slot::Colour
                };
                (mask.texture.as_str(), DATA_EDGE, slot)
            }));
        }
        Some(Blend::Decal { texture, .. }) => textures.push(colour(texture, COLOR_EDGE)),
        None => {}
    }
    if let Some(water) = &surface.water {
        textures.extend(water.debris.iter().map(|d| colour(d, DATA_EDGE)));
    }
    textures
}

fn further_textures(batch: &MapRenderBatch) -> impl Iterator<Item = Further<'_>> {
    layer_textures(&batch.surface).into_iter().chain(
        batch
            .response
            .textures()
            .map(|(name, slot)| (name.as_str(), DATA_EDGE, slot)),
    )
}

/// The texture without which a surface shows nothing right.
fn base_texture(surface: &SurfaceMaterial) -> Option<(&str, u32)> {
    match &surface.water {
        Some(water) => Some((&water.waves, DATA_EDGE)),
        None => surface
            .color_texture
            .as_deref()
            .map(|name| (name, COLOR_EDGE)),
    }
}

/// Largest edge each texture is wanted at. A texture that several slots name is
/// stored once, at the largest.
fn edges<'a>(batches: impl Iterator<Item = &'a MapRenderBatch>) -> BTreeMap<String, u32> {
    let mut edges = BTreeMap::<String, u32>::new();
    for batch in batches {
        let surface = &batch.surface;
        let further = further_textures(batch).map(|(name, edge, _)| (name, edge));
        let mask = surface.tint_mask.as_deref().map(|name| (name, COLOR_EDGE));
        for (name, edge) in base_texture(surface).into_iter().chain(further).chain(mask) {
            let wanted = edges.entry(name.to_owned()).or_default();
            *wanted = (*wanted).max(edge);
        }
    }
    edges
}

/// What `read` gives for each of `names`, in their order. They are read at
/// once, so that each one's wait on the disk overlaps the others'. The first
/// package fault in their order fails them all; once one is met, no read
/// starts that comes after it.
fn read_all<T: Sync, R: Send>(
    names: &[T],
    read: impl Fn(&T) -> Result<R> + Sync,
) -> Result<Vec<(&T, Result<R>)>> {
    // The lowest index of a fault met so far.
    let fault = AtomicUsize::new(usize::MAX);
    let reads = names
        .par_iter()
        .enumerate()
        .map(|(index, name)| {
            if index > fault.load(Ordering::Relaxed) {
                return None;
            }
            let read = read(name);
            if read.as_ref().is_err_and(SourceAssetError::is_package_fault) {
                fault.fetch_min(index, Ordering::Relaxed);
            }
            Some((name, read))
        })
        .collect::<Vec<_>>();
    // Every name before the first fault was read.
    reads
        .into_iter()
        .map_while(convert::identity)
        .map(|(name, read)| match read {
            Err(error) if error.is_package_fault() => Err(error),
            read => Ok((name, read)),
        })
        .collect()
}

/// A further texture as it was read.
pub(super) enum LayerRead {
    Colour(VtexMipChain),
    Mask(Vec<VtexMip>),
}

/// Decode every texture of the map and its 3D skybox once. Batches whose base
/// texture fails move to the skipped materials of their world: nothing right
/// could be drawn in its place. A blend that lacks a further texture shows its
/// first layer, water without debris goes without.
pub(super) fn gather(
    render: &mut MapRender,
    source: &impl TextureSource,
    report: &mut MapSceneReport,
) -> Result<Textures> {
    let MapRender {
        batches,
        report: world,
        sky,
        ..
    } = render;
    let mut worlds = vec![(batches, world)];
    if let Some(sky) = sky {
        worlds.push((&mut sky.render.batches, &mut sky.render.report));
    }
    let edges = edges(worlds.iter().flat_map(|(batches, _)| batches.iter()));
    let mut textures = Textures::default();

    // An atlas may carry a sprite sheet; any other use of one is refused.
    let mut base = BTreeMap::<String, bool>::new();
    for batch in worlds.iter().flat_map(|(batches, _)| batches.iter()) {
        if let Some((name, _)) = base_texture(&batch.surface) {
            *base.entry(name.to_owned()).or_insert(true) &= batch.surface.animation.is_some();
        }
    }
    let base = base.into_iter().collect::<Vec<_>>();
    let mut failed = BTreeSet::new();
    for ((name, _), read) in read_all(&base, |(name, atlas)| {
        source.color(name, edges[name], *atlas)
    })? {
        match read {
            Ok(chain) => {
                textures.colors.insert(name.clone(), chain);
            }
            Err(_) => {
                failed.insert(name.clone());
            }
        }
    }
    for (batches, world) in &mut worlds {
        let skipped = &mut world.skipped_materials;
        batches.retain(|batch| {
            let drawable =
                base_texture(&batch.surface).is_none_or(|(name, _)| !failed.contains(name));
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
    }

    let mut further = BTreeMap::<String, Slot>::new();
    for batch in worlds.iter().flat_map(|(batches, _)| batches.iter()) {
        for (name, _, slot) in further_textures(batch) {
            let held = further.entry(name.to_owned()).or_insert(slot);
            // A colour slot cannot take a single channel.
            if slot == Slot::Colour {
                *held = Slot::Colour;
            }
        }
    }
    let further = further
        .into_iter()
        .filter(|(name, _)| !textures.colors.contains_key(name))
        .collect::<Vec<_>>();
    let mut unread = BTreeSet::new();
    for ((name, _), read) in read_all(&further, |(name, slot)| {
        let edge = edges[name];
        if *slot == Slot::ColourOrMask {
            source.colour_or_mask(name, edge)
        } else {
            source.color(name, edge, false).map(LayerRead::Colour)
        }
    })? {
        match read {
            Ok(LayerRead::Colour(chain)) => {
                textures.colors.insert(name.clone(), chain);
            }
            Ok(LayerRead::Mask(mips)) => {
                textures.masks.insert(name.clone(), mips);
            }
            Err(_) => {
                unread.insert(name.clone());
            }
        }
    }
    for batch in worlds
        .iter_mut()
        .flat_map(|(batches, _)| batches.iter_mut())
    {
        drop_unread(batch, &unread);
        if let Some(glass) = &mut batch.response.glass {
            glass.tint = glass.tint.take().filter(|name| !unread.contains(name));
        }
        if batch.response.parallax.is_some()
            && batch
                .response
                .textures()
                .any(|(name, _)| unread.contains(name))
        {
            batch.response.parallax = None;
        }
    }
    report.unread_layer_textures = unread.into_iter().collect();

    // The base colour alpha or a height channel often supplies AO. Those
    // mips are already present. Read only the remaining linear maps once.
    let mut surface_maps = BTreeMap::<String, bool>::new();
    for batch in worlds.iter().flat_map(|(batches, _)| batches.iter()) {
        for layer in &batch.surface.surface_layers {
            for (name, normal) in layer
                .normal_roughness
                .iter()
                .map(|n| (n, true))
                .chain(layer.occlusion.iter().map(|n| (n, false)))
            {
                if !textures.colors.contains_key(name) && !textures.masks.contains_key(name) {
                    *surface_maps.entry(name.clone()).or_default() |= normal;
                }
            }
        }
    }
    let surface_maps = surface_maps.into_iter().collect::<Vec<_>>();
    for ((name, _), read) in read_all(&surface_maps, |(name, normal)| {
        let edge = edges.get(name).copied().unwrap_or(DATA_EDGE);
        if *normal {
            source.normal_roughness(name, edge).map(LayerRead::Colour)
        } else {
            source.colour_or_mask(name, edge)
        }
    })? {
        match read {
            Ok(LayerRead::Colour(chain)) => {
                textures.colors.insert(name.clone(), chain);
            }
            Ok(LayerRead::Mask(mips)) => {
                textures.masks.insert(name.clone(), mips);
            }
            Err(_) => report.unread_layer_textures.push(name.clone()),
        }
    }

    let tint_masks = worlds
        .iter()
        .flat_map(|(batches, _)| batches.iter())
        .filter_map(|batch| batch.surface.tint_mask.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|name| !textures.masks.contains_key(name))
        .collect::<Vec<_>>();
    for (name, read) in read_all(&tint_masks, |name| source.mask(name, edges[name]))? {
        match read {
            Ok(mips) => {
                textures.masks.insert(name.clone(), mips);
            }
            Err(_) => report.unread_tint_masks.push(name.clone()),
        }
    }

    for batch in worlds
        .iter_mut()
        .flat_map(|(batches, _)| batches.iter_mut())
    {
        adjust_colors(&mut batch.surface, &textures);
    }
    Ok(textures)
}

/// Make the colour matrices of a height blend from its layers' average colours.
fn adjust_colors(surface: &mut SurfaceMaterial, textures: &Textures) {
    let Some(Blend::Height { layers, .. }) = surface.blend.as_deref_mut() else {
        return;
    };
    for (layer, adjust) in layers.iter_mut().zip(&surface.color_adjust) {
        // Every layer of a blend that is still there was read.
        let average = textures.colors[&layer.texture].reflectivity;
        (layer.params.correct, layer.params.tinted) = adjust.matrices(average);
    }
}

fn drop_unread(batch: &mut MapRenderBatch, unread: &BTreeSet<String>) {
    let lost = layer_textures(&batch.surface)
        .iter()
        .any(|(name, _, _)| unread.contains(*name));
    if !lost {
        return;
    }
    if let Some(water) = &mut batch.surface.water {
        water.debris = None;
        return;
    }
    flatten(batch);
}

/// Turn a blend into its first layer alone, drawn as an ordinary surface.
fn flatten(batch: &mut MapRenderBatch) {
    let surface = &mut batch.surface;
    // An ordinary surface has a scale and an offset only.
    let own = |surface: &mut SurfaceMaterial, [u, _, tu, _, v, tv]: Affine| {
        surface.uv_scale = [u, v];
        surface.uv_offset = [tu, tv];
    };
    surface.surface_layers.truncate(1);
    match surface.blend.take().map(|blend| *blend) {
        Some(Blend::Mask {
            layer1_uv, tint1, ..
        }) => {
            own(surface, layer1_uv);
            for (channel, layer) in surface.tint.iter_mut().zip(tint1) {
                *channel *= layer;
            }
        }
        Some(Blend::Height { layers, .. }) => {
            if let Some(first) = layers.first() {
                own(surface, first.params.uv);
                if first.params.uv_set == 2 && !batch.uvs2.is_empty() {
                    batch.uvs = std::mem::take(&mut batch.uvs2);
                    if let Some(layer) = surface.surface_layers.first_mut() {
                        layer.normal_uv_set = 1;
                        layer.occlusion_uv_set = 1;
                    }
                }
            }
        }
        // The base layer of a decal material is already ordinary.
        Some(Blend::Decal { .. }) | None => {}
    }
    surface.color_adjust.clear();
    if !surface
        .surface_layers
        .iter()
        .flat_map(SurfaceLayer::coordinates)
        .any(|(set, _)| set == 2)
    {
        batch.uvs2.clear();
    }
    batch.paint.clear();
    batch.colors.clear();
}
