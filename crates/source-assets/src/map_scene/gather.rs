//! Reading the textures the assembled materials name, and settling what a
//! surface becomes when one of them cannot be used.
use std::{
    collections::{BTreeMap, BTreeSet},
    convert,
    sync::atomic::{AtomicUsize, Ordering},
};

use rayon::prelude::*;

use super::{MapSceneReport, TextureSource, native::Textures, shading::Slot};
use crate::{
    MapRender, Result, SkipReason, SourceAssetError, VtexMip, VtexMipChain,
    map_render::SkippedMaterial,
};

mod surface;

use surface::{
    COLOR_EDGE, DATA_EDGE, adjust_colors, base_texture, drop_unread, edges, further_textures,
};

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
    dynamic: &mut super::DynamicProps,
    source: &impl TextureSource,
    report: &mut MapSceneReport,
) -> Result<Textures> {
    let MapRender {
        batches,
        report: world,
        sky,
        ..
    } = render;
    let mut worlds = vec![
        (vec![batches], world),
        (
            dynamic
                .props
                .iter_mut()
                .map(|prop| &mut prop.geometry)
                .collect(),
            &mut dynamic.report,
        ),
    ];
    let mut effects = BTreeMap::new();
    if let Some(sky) = sky {
        for layer in &sky.effects.layers {
            for (name, color) in layer.params.texture_paths() {
                effects
                    .entry(name.to_owned())
                    .and_modify(|value| *value |= color)
                    .or_insert(color);
            }
        }
        worlds.push((vec![&mut sky.render.batches], &mut sky.render.report));
    }
    let mut edges = edges(
        worlds
            .iter()
            .flat_map(|(lists, _)| lists.iter().flat_map(|batches| batches.iter())),
    );
    for (name, &color) in &effects {
        let edge = edges.entry(name.clone()).or_default();
        *edge = (*edge).max(if color { COLOR_EDGE } else { DATA_EDGE });
    }
    let mut textures = Textures::default();

    // An atlas may carry a sprite sheet; any other use of one is refused.
    let mut base = BTreeMap::<String, bool>::new();
    for batch in worlds
        .iter()
        .flat_map(|(lists, _)| lists.iter().flat_map(|batches| batches.iter()))
    {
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
    for (lists, world) in &mut worlds {
        let skipped = &mut world.skipped_materials;
        for batches in lists {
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
    }

    let mut further = effects
        .into_iter()
        .map(|(name, color)| {
            (
                name,
                if color {
                    Slot::Colour
                } else {
                    Slot::ColourOrMask
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    for batch in worlds
        .iter()
        .flat_map(|(lists, _)| lists.iter().flat_map(|batches| batches.iter()))
    {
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
        .flat_map(|(lists, _)| lists.iter_mut().flat_map(|batches| batches.iter_mut()))
    {
        drop_unread(batch, &unread);
        if batch.surface.wetness.as_ref().is_some_and(|wetness| {
            unread.contains(&wetness.waves)
                || wetness
                    .height
                    .as_ref()
                    .is_some_and(|height| unread.contains(&height.texture))
        }) {
            batch.surface.wetness = None;
        }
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
    for batch in worlds
        .iter()
        .flat_map(|(lists, _)| lists.iter().flat_map(|batches| batches.iter()))
    {
        let normals = batch
            .response
            .detail
            .iter()
            .filter_map(|detail| detail.normal.as_ref())
            .map(|name| (name, true));
        let maps = batch.surface.surface_layers.iter().flat_map(|layer| {
            layer
                .normal_roughness
                .iter()
                .map(|n| (n, true))
                .chain(layer.occlusion.iter().map(|n| (n, false)))
        });
        // Valve packs the foam mask and debris normal with its HemiOctAnisoRoughness compiler step.
        let water_channels = batch
            .response
            .effects
            .water_foam_caustics
            .iter()
            .flat_map(|effect| {
                effect
                    .foam_texture
                    .iter()
                    .chain(&effect.debris_normal_texture)
            })
            .map(|name| (name, true));
        for (name, normal) in maps.chain(normals).chain(water_channels) {
            if !textures.colors.contains_key(name) && !textures.masks.contains_key(name) {
                *surface_maps.entry(name.clone()).or_default() |= normal;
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

    let foliage_volumes = worlds
        .iter()
        .flat_map(|(lists, _)| lists.iter().flat_map(|batches| batches.iter()))
        .filter_map(|batch| {
            batch
                .response
                .effects
                .foliage
                .as_ref()?
                .noise_map
                .as_deref()
        })
        .collect::<BTreeSet<_>>();
    for name in foliage_volumes {
        match source.foliage_volume(name) {
            Ok(volume) => {
                textures.volumes.insert(name.to_owned(), volume);
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => report.unread_layer_textures.push(name.to_owned()),
        }
    }

    let tint_masks = worlds
        .iter()
        .flat_map(|(lists, _)| lists.iter().flat_map(|batches| batches.iter()))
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
        .flat_map(|(lists, _)| lists.iter_mut().flat_map(|batches| batches.iter_mut()))
    {
        batch.response.detail.retain_mut(|detail| {
            detail.color = detail
                .color
                .take()
                .filter(|name| textures.colors.contains_key(name));
            detail.normal = detail
                .normal
                .take()
                .filter(|name| textures.colors.contains_key(name));
            (detail.color.is_some() || detail.normal.is_some())
                && detail.mask.as_ref().is_none_or(|name| {
                    textures.colors.contains_key(name) || textures.masks.contains_key(name)
                })
        });
        adjust_colors(&mut batch.surface, &textures);
    }
    Ok(textures)
}
