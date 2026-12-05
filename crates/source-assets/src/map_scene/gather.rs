//! Reading the textures the assembled materials name, and settling what a
//! surface becomes when one of them cannot be used.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Blend, Channel, ColourOrMask, MapSceneReport, SelfIllum, TextureSource,
    texture::{Slot, Textures},
};
use crate::{MapRender, MapRenderBatch, Result, SkipReason, SurfaceMaterial};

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
    if let Some(illum) = &surface.self_illum {
        textures.push(colour(&illum.mask, COLOR_EDGE));
    }
    if let Some(texture) = surface
        .transmissive
        .as_ref()
        .and_then(|transmissive| transmissive.texture.as_deref())
    {
        textures.push(colour(texture, COLOR_EDGE));
    }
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
        let further = layer_textures(surface)
            .into_iter()
            .map(|(name, edge, _)| (name, edge));
        let mask = surface.tint_mask.as_deref().map(|name| (name, COLOR_EDGE));
        for (name, edge) in base_texture(surface).into_iter().chain(further).chain(mask) {
            let wanted = edges.entry(name.to_owned()).or_default();
            *wanted = (*wanted).max(edge);
        }
    }
    edges
}

/// Decode every texture of the map and its 3D skybox once. Batches whose base
/// texture fails move to the skipped materials of their world: nothing right
/// could be drawn in its place. A blend that lacks a further texture shows its
/// first layer, water without debris goes without, a surface without its self
/// illumination mask emits nothing, and one without its transmissive texture
/// lets no light through.
pub(super) fn gather(
    render: &mut MapRender,
    source: &mut impl TextureSource,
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
    let mut failed = BTreeSet::new();
    for (name, atlas) in base {
        match source.color(&name, edges[&name], atlas) {
            Ok(chain) => {
                textures.colors.insert(name, chain);
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => {
                failed.insert(name);
            }
        }
    }
    for (batches, world) in &mut worlds {
        batches.retain(|batch| {
            let drawable =
                base_texture(&batch.surface).is_none_or(|(name, _)| !failed.contains(name));
            if !drawable {
                world.skip_material(
                    &batch.material,
                    SkipReason::Texture,
                    batch.triangles.len() as u64,
                );
            }
            drawable
        });
    }

    let mut further = BTreeMap::<String, Slot>::new();
    for batch in worlds.iter().flat_map(|(batches, _)| batches.iter()) {
        for (name, _, slot) in layer_textures(&batch.surface) {
            let held = further.entry(name.to_owned()).or_insert(slot);
            // A colour slot cannot take a single channel.
            if slot == Slot::Colour {
                *held = Slot::Colour;
            }
        }
    }
    let mut unread = BTreeSet::new();
    for (name, slot) in further {
        if textures.colors.contains_key(&name) {
            continue;
        }
        let edge = edges[&name];
        let read = match slot {
            Slot::ColourOrMask => source.colour_or_mask(&name, edge),
            Slot::Colour => source.color(&name, edge, false).map(ColourOrMask::Colour),
        };
        match read {
            Ok(ColourOrMask::Colour(chain)) => {
                textures.colors.insert(name, chain);
            }
            Ok(ColourOrMask::Mask(chain)) => {
                textures.masks.insert(name, chain);
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => {
                unread.insert(name);
            }
        }
    }
    for batch in worlds
        .iter_mut()
        .flat_map(|(batches, _)| batches.iter_mut())
    {
        drop_unread(batch, &unread);
    }
    report.unread_layer_textures = unread.into_iter().collect();

    let tint_masks = worlds
        .iter()
        .flat_map(|(batches, _)| batches.iter())
        .filter_map(|batch| batch.surface.tint_mask.clone())
        .collect::<BTreeSet<_>>();
    for name in tint_masks {
        if textures.masks.contains_key(&name) {
            continue;
        }
        match source.mask(&name, edges[&name]) {
            Ok(chain) => {
                textures.masks.insert(name, chain);
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => report.unread_tint_masks.push(name),
        }
    }

    for batch in worlds
        .iter_mut()
        .flat_map(|(batches, _)| batches.iter_mut())
    {
        let surface = &mut batch.surface;
        // Every lit static overlay names the default mask, which is black: the
        // compiler's average colour of a mask that emits nothing is zero.
        let dark = |illum: &SelfIllum<String>| {
            let average = textures.colors[&illum.mask].reflectivity;
            average.iter().all(|&channel| channel <= 0.0)
        };
        if surface.self_illum.as_ref().is_some_and(dark) {
            surface.self_illum = None;
        }
        adjust_colors(surface, &textures);
    }
    Ok(textures)
}

/// Make the colour matrices of a height blend from its layers' average colours,
/// and note how far below the full texture each shipped height starts; make a
/// static overlay's or foliage's from its colour texture's, and from its
/// transmissive texture's where that is corrected too.
fn adjust_colors(surface: &mut SurfaceMaterial, textures: &Textures) {
    if surface.blend.is_none() {
        let Some(adjust) = surface.color_adjust.first() else {
            return;
        };
        let around = |name: &str| adjust.matrices(textures.colors[name].reflectivity).1;
        if let Some(name) = surface.color_texture.as_deref() {
            surface.texture_adjust = Some(around(name));
        }
        if let Some(transmissive) = surface
            .transmissive
            .as_mut()
            .filter(|transmissive| transmissive.corrected)
            && let Some(name) = transmissive.texture.as_deref()
        {
            transmissive.adjust = Some(around(name));
        }
        return;
    }
    let Some(Blend::Height { layers, .. }) = surface.blend.as_deref_mut() else {
        return;
    };
    for (layer, adjust) in layers.iter_mut().zip(&surface.color_adjust) {
        // Every layer of a blend that is still there was read.
        let average = textures.colors[&layer.texture].reflectivity;
        (layer.params.correct, layer.params.tinted) = adjust.matrices(average);
        layer.params.height_lod_bias = textures.colors[&layer.height].first_level;
    }
}

fn drop_unread(batch: &mut MapRenderBatch, unread: &BTreeSet<String>) {
    let surface = &mut batch.surface;
    if surface
        .self_illum
        .as_ref()
        .is_some_and(|illum| unread.contains(&illum.mask))
    {
        surface.self_illum = None;
    }
    if surface
        .transmissive
        .as_ref()
        .and_then(|transmissive| transmissive.texture.as_ref())
        .is_some_and(|texture| unread.contains(texture))
    {
        surface.transmissive = None;
        // A two-sided surface's back faces still take the light off its back.
        if !surface.lit_from_behind() {
            batch.back_light.clear();
        }
    }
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
    match surface.blend.take().map(|blend| *blend) {
        Some(Blend::Mask {
            layer1_uv, tint1, ..
        }) => {
            surface.uv = layer1_uv;
            for (channel, layer) in surface.tint.iter_mut().zip(tint1) {
                *channel *= layer;
            }
        }
        Some(Blend::Height { layers, .. }) => {
            let first = &layers[0].params;
            surface.uv = first.uv;
            surface.uv_set = first.uv_set;
            if first.uv_set == 2 && !batch.uvs2.is_empty() {
                batch.uvs = std::mem::take(&mut batch.uvs2);
            }
        }
        // The base layer of a decal material is already ordinary.
        Some(Blend::Decal { .. }) | None => {}
    }
    surface.color_adjust.clear();
    surface.layer_tint_mask = false;
    batch.uvs2.clear();
    batch.paint.clear();
    batch.colors.clear();
}
