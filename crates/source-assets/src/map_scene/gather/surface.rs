use std::collections::{BTreeMap, BTreeSet};

use super::super::{
    Blend, Channel,
    native::Textures,
    shading::{Affine, DetailMode, Slot, SurfaceLayer},
};
use crate::{MapRenderBatch, SurfaceMaterial};

/// Largest shipped level of textures that are seen as colour.
pub(super) const COLOR_EDGE: u32 = 1024;
const SURFACE_EDGE: u32 = 1024;
const DETAILED_SURFACE_EDGE: u32 = 2048;
/// The same for textures that only steer the shading: heights, blend masks,
/// colour variation and the two water sheets.
pub(super) const DATA_EDGE: u32 = 256;

/// A further texture of a blend or water material and its shipped edge.
pub(super) type Further<'a> = (&'a str, u32, Slot);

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
        match &water.shader {
            crate::material::WaterShader::Flow(flow) => {
                textures.push(colour(&flow.flow_map, DATA_EDGE));
                textures.push(colour(&flow.noise_map, DATA_EDGE));
            }
            crate::material::WaterShader::Fancy(fancy) if fancy.ssr.is_some() => {
                textures.push(colour(crate::material::WATER_BLUE_NOISE, DATA_EDGE));
            }
            crate::material::WaterShader::Fancy(_) => {}
        }
    }
    textures
}

pub(super) fn further_textures(batch: &MapRenderBatch) -> impl Iterator<Item = Further<'_>> {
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
        .transmissive
        .iter()
        .filter_map(|effect| effect.texture.as_deref())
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
pub(super) fn base_texture(surface: &SurfaceMaterial) -> Option<(&str, u32)> {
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
pub(super) fn edges<'a>(
    batches: impl Iterator<Item = &'a MapRenderBatch>,
) -> BTreeMap<String, u32> {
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

/// Make the colour matrices of a height blend from its layers' average colours.
pub(super) fn adjust_colors(surface: &mut SurfaceMaterial, textures: &Textures) {
    let Some(Blend::Height { layers, .. }) = surface.blend.as_deref_mut() else {
        return;
    };
    for (layer, adjust) in layers.iter_mut().zip(&surface.color_adjust) {
        // Every layer of a blend that is still there was read.
        let average = textures.colors[&layer.texture].reflectivity;
        (layer.params.correct, layer.params.tinted) = adjust.matrices(average);
    }
}

pub(super) fn drop_unread(batch: &mut MapRenderBatch, unread: &BTreeSet<String>) {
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
