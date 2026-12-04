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
    shading::{Affine, DetailMode, Slot, SurfaceLayer},
};
use crate::{
    MapRender, MapRenderBatch, Result, SkipReason, SkippedMaterial, SourceAssetError,
    SurfaceMaterial, VtexMip, VtexMipChain,
};

/// Largest shipped level of textures that are seen as colour.
const COLOR_EDGE: u32 = 1024;
const SURFACE_EDGE: u32 = 1024;
const DETAILED_SURFACE_EDGE: u32 = 2048;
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
    if let Some(layer) = &surface.two_texture {
        textures.push(colour(&layer.texture, COLOR_EDGE));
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
        if let crate::material::WaterShader::Flow(flow) = &water.shader {
            textures.push(colour(&flow.flow_map, DATA_EDGE));
            textures.push(colour(&flow.noise_map, DATA_EDGE));
        }
    }
    textures
}

fn further_textures(batch: &MapRenderBatch) -> impl Iterator<Item = Further<'_>> {
    let detail = batch.response.detail.iter().flat_map(|detail| {
        detail
            .color
            .iter()
            .map(|name| colour(name, COLOR_EDGE))
            .chain(
                detail
                    .mask
                    .iter()
                    .map(|name| (name.as_str(), DATA_EDGE, Slot::ColourOrMask)),
            )
    });
    let effects = &batch.response.effects;
    let self_illum = effects
        .self_illum
        .iter()
        .filter_map(|effect| effect.mask_texture.as_deref())
        .map(|name| (name, DATA_EDGE, Slot::ColourOrMask));
    let transmission = effects
        .foliage
        .iter()
        .filter_map(|effect| effect.transmissive_texture.as_deref())
        .map(|name| colour(name, DATA_EDGE));
    layer_textures(&batch.surface)
        .into_iter()
        .chain(batch.surface.wetness.iter().flat_map(|wetness| {
            std::iter::once(colour(&wetness.waves, DATA_EDGE)).chain(
                wetness
                    .height
                    .iter()
                    .map(|height| colour(&height.texture, DATA_EDGE)),
            )
        }))
        .chain(self_illum)
        .chain(transmission)
        .chain(detail)
        .chain(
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
        // Tiled Mod2x grain rides on top of the base texture. Give opaque
        // surfaces using it a higher cap and let the map budget rank the mips.
        let detailed = surface.shader == "csgo_complex"
            && surface.alpha == crate::AlphaMode::Opaque
            && !batch.overlay
            && batch
                .response
                .detail
                .iter()
                .any(|layer| layer.color.is_some() && layer.mode == DetailMode::Mod2x);
        let normal_edge = if detailed {
            DETAILED_SURFACE_EDGE
        } else {
            SURFACE_EDGE
        };
        let further = further_textures(batch).map(|(name, edge, _)| (name, edge));
        let mask = surface.tint_mask.as_deref().map(|name| (name, COLOR_EDGE));
        let detail = batch
            .response
            .detail
            .iter()
            .filter_map(|detail| detail.normal.as_deref())
            .map(|name| (name, SURFACE_EDGE));
        let maps = surface.surface_layers.iter().flat_map(|layer| {
            layer
                .normal_roughness
                .iter()
                .map(|name| (name.as_str(), normal_edge))
                .chain(
                    layer
                        .occlusion
                        .iter()
                        .map(|name| (name.as_str(), SURFACE_EDGE)),
                )
        });
        for (name, edge) in base_texture(surface)
            .into_iter()
            .map(|(name, edge)| {
                (
                    name,
                    if detailed {
                        DETAILED_SURFACE_EDGE
                    } else {
                        edge
                    },
                )
            })
            .chain(further)
            .chain(mask)
            .chain(maps)
            .chain(detail)
        {
            let wanted = edges.entry(name.to_owned()).or_default();
            *wanted = (*wanted).max(edge);
        }
    }
    edges
}

/// Accumulate projected-area opportunity over real draws. Distant scenery
/// and small repeated props yield large mips before walkable architecture.
pub(super) fn texture_priority<'a>(
    batches: impl Iterator<Item = (&'a MapRenderBatch, f64)>,
) -> BTreeMap<&'a str, f64> {
    let mut priority = BTreeMap::new();
    for (batch, visibility) in batches {
        let area: f64 = batch
            .triangles
            .iter()
            .map(|indices| {
                let [first, second, third] =
                    indices.map(|index| batch.positions[index as usize].map(f64::from));
                let base = std::array::from_fn::<_, 3, _>(|axis| second[axis] - first[axis]);
                let side = std::array::from_fn::<_, 3, _>(|axis| third[axis] - first[axis]);
                let cross = std::array::from_fn::<_, 3, _>(|axis| {
                    let next = (axis + 1) % 3;
                    let last = (axis + 2) % 3;
                    base[next] * side[last] - base[last] * side[next]
                });
                cross.iter().map(|x| x * x).sum::<f64>().sqrt() * 0.5
            })
            .sum();
        let color = base_texture(&batch.surface)
            .into_iter()
            .map(|(name, _)| (name, 1.0));
        let further = further_textures(batch).map(|(name, _, _)| (name, 1.0));
        let maps = batch.surface.surface_layers.iter().flat_map(|layer| {
            layer
                .normal_roughness
                .iter()
                .map(|name| (name.as_str(), 0.85))
                .chain(layer.occlusion.iter().map(|name| (name.as_str(), 0.65)))
        });
        let tint = batch
            .surface
            .tint_mask
            .iter()
            .map(|name| (name.as_str(), 0.35));
        let detail = batch
            .response
            .detail
            .iter()
            .filter_map(|detail| detail.normal.as_deref())
            .map(|name| (name, 0.85));
        for (name, weight) in color.chain(further).chain(maps).chain(tint).chain(detail) {
            *priority.entry(name).or_default() += area * visibility * weight;
        }
    }
    priority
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
    batch.response.detail.retain(|detail| detail.layer == 0);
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
                    batch.uvs.clone_from(&batch.uvs2);
                    for detail in &mut batch.response.detail {
                        if detail.uv_set == 2 {
                            detail.uv_set = 1;
                        }
                    }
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
    surface.wetness = None;
    if !surface
        .surface_layers
        .iter()
        .flat_map(SurfaceLayer::coordinates)
        .any(|(set, _)| set == 2)
        && !batch
            .response
            .detail
            .iter()
            .any(|detail| detail.uv_set == 2 || detail.mask_uv_set == 2)
    {
        batch.uvs2.clear();
    }
    batch.paint.clear();
    batch.colors.clear();
}
