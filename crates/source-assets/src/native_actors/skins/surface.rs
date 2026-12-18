//! Packed linear roughness/metalness/occlusion/cloth surface builders for weapons and characters.

use rayon::prelude::*;

use super::{Package, PaintBake, Source, SurfaceParams, composite, texture::Image};
use crate::{Kv3Value, Result, VpkArchive};

/// Pack the authored weapon channels as linear R roughness, G metalness
/// and B occlusion. Paint supplies generated R/G and may supply B.
pub(in crate::native_actors) fn weapon_surface(
    package: &VpkArchive,
    metalness: Option<&str>,
    occlusion: Option<&str>,
    paint: Option<Vec<u8>>,
    edge: u32,
) -> Result<Option<PaintBake>> {
    if metalness.is_none() && occlusion.is_none() && paint.is_none() {
        return Ok(None);
    }
    let source = Package(package);
    if let Some(paint) = paint {
        return Ok(Some(surface_mips(edge, paint)));
    }
    let metalness = metalness
        .map(|name| source.texture(name, edge))
        .transpose()?;
    let occlusion = occlusion
        .map(|name| source.texture(name, edge))
        .transpose()?;
    let edge = surface_edge([&metalness, &occlusion], edge);
    let mut surface = vec![0; edge as usize * edge as usize * 4];
    visit_texels(&mut surface, edge, |texel, u, v| {
        let [roughness, metal, ..] = metalness
            .as_ref()
            .map_or([0.5, 0.0, 0.0, 1.0], |image| image.sample(u, v));
        let ao = occlusion
            .as_ref()
            .map_or(1.0, |image| image.sample(u, v)[0]);
        *texel = [roughness, metal, ao, 0.0].map(composite::byte);
    });
    Ok(Some(surface_mips(edge, surface)))
}

pub(super) fn surface_edge<'a>(
    images: impl IntoIterator<Item = &'a Option<Image>>,
    max: u32,
) -> u32 {
    images
        .into_iter()
        .filter_map(|image| image.as_ref().map(Image::edge))
        .max()
        .unwrap_or(1)
        .next_power_of_two()
        .min(max)
}

pub(in crate::native_actors) fn surface_mips(edge: u32, surface: Vec<u8>) -> PaintBake {
    PaintBake {
        edge,
        mips: composite::mip_chain(surface, edge, false),
        surface: None,
        normal: None,
        pearlescent_scale: 0.0,
    }
}

/// Packed `csgo_character` surface channels plus an optional `g_tMetalness.a` rim mask
/// when the material masks out third-person probe rim on any texel.
pub(in crate::native_actors) struct CharacterSurface {
    pub(in crate::native_actors) packed: PaintBake,
    pub(in crate::native_actors) rim_mask: Option<PaintBake>,
}

/// CS2 character material channels: normal B carries isotropic roughness,
/// metalness G is metal coverage, metalness B is the cloth lobe mask, and
/// metalness A is the third-person probe rim mask (`_17118`).
/// The VSKM packed surface uses R/G/B/A for roughness/metalness/AO/cloth.
pub(in crate::native_actors) fn character_surface(
    package: &VpkArchive,
    material: &Kv3Value,
    normal: Option<&str>,
    occlusion: Option<&str>,
    ao_channel: usize,
    baked_colour: Option<&[u8]>,
    max_edge: u32,
) -> Result<CharacterSurface> {
    let source = Package(package);
    let params = SurfaceParams::read(material)?;
    let read = |name: Option<&str>| -> Result<Option<Image>> {
        name.map(|name| source.texture(name, max_edge)).transpose()
    };
    let aniso = params.enabled("F_ANISOTROPIC_GLOSS");
    let roughness = read(if aniso {
        params.texture("g_tAnisoGloss")
    } else {
        normal
    })?;
    let metallic = read(params.texture("g_tMetalness"))?;
    let occlusion = read(occlusion)?;
    let cloth = params.enabled("F_CLOTH_SHADING");
    let edge = if baked_colour.is_some() {
        max_edge
    } else {
        surface_edge([&roughness, &metallic, &occlusion], max_edge)
    };
    let has_rim_alpha = metallic.as_ref().is_some_and(Image::has_alpha);
    let mut pixels = vec![0; edge as usize * edge as usize * 4];
    let mut rim_pixels = if has_rim_alpha {
        vec![255u8; edge as usize * edge as usize * 4]
    } else {
        Vec::new()
    };
    let sample = |image: &Option<Image>, uv: [f32; 2], default| {
        image
            .as_ref()
            .map_or(default, |image| image.sample(uv[0], uv[1]))
    };
    let roughness_has_blue = roughness.as_ref().is_some_and(Image::has_blue);
    let ao_ch = if ao_channel == 3 && !occlusion.as_ref().is_some_and(Image::has_alpha) {
        0
    } else {
        ao_channel.min(3)
    };
    let row_bytes = edge as usize * 4;
    if has_rim_alpha {
        pixels
            .par_chunks_mut(row_bytes)
            .zip(rim_pixels.par_chunks_mut(row_bytes))
            .enumerate()
            .for_each(|(y, (row, rim_row))| {
                for (x, (texel, rim_texel)) in row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(rim_row.as_chunks_mut::<4>().0)
                    .enumerate()
                {
                    #[allow(clippy::cast_precision_loss, reason = "bounded texture dimensions")]
                    let uv = [
                        (x as f32 + 0.5) / edge as f32,
                        (y as f32 + 0.5) / edge as f32,
                    ];
                    let [rx, ry, isotropic, _] = sample(&roughness, uv, [0.75; 4]);
                    let roughness = if aniso {
                        f32::midpoint(rx, ry)
                    } else if roughness_has_blue {
                        isotropic
                    } else {
                        // 2-channel BC5 normal maps have B == 0; fall back to CS2 default roughness.
                        0.75
                    };
                    let [_, base_metal, cloth_mask, rim_mask] =
                        sample(&metallic, uv, [0.0, 0.0, 0.0, 1.0]);
                    let metal = baked_colour.map_or(base_metal, |bake| {
                        f32::from(bake[4 * (y * edge as usize + x) + 3]) / 255.0
                    });
                    let ao = sample(&occlusion, uv, [1.0; 4])[ao_ch];
                    let cloth = if cloth {
                        cloth_mask * (1.0 - metal)
                    } else {
                        0.0
                    };
                    *texel = [roughness, metal, ao, cloth].map(composite::byte);
                    let r = composite::byte(rim_mask);
                    *rim_texel = [r, r, r, r];
                }
            });
    } else {
        pixels
            .par_chunks_mut(row_bytes)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, texel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    #[allow(clippy::cast_precision_loss, reason = "bounded texture dimensions")]
                    let uv = [
                        (x as f32 + 0.5) / edge as f32,
                        (y as f32 + 0.5) / edge as f32,
                    ];
                    let [rx, ry, isotropic, _] = sample(&roughness, uv, [0.75; 4]);
                    let roughness = if aniso {
                        f32::midpoint(rx, ry)
                    } else if roughness_has_blue {
                        isotropic
                    } else {
                        // 2-channel BC5 normal maps have B == 0; fall back to CS2 default roughness.
                        0.75
                    };
                    let [_, base_metal, cloth_mask, _] =
                        sample(&metallic, uv, [0.0, 0.0, 0.0, 1.0]);
                    let metal = baked_colour.map_or(base_metal, |bake| {
                        f32::from(bake[4 * (y * edge as usize + x) + 3]) / 255.0
                    });
                    let ao = sample(&occlusion, uv, [1.0; 4])[ao_ch];
                    let cloth = if cloth {
                        cloth_mask * (1.0 - metal)
                    } else {
                        0.0
                    };
                    *texel = [roughness, metal, ao, cloth].map(composite::byte);
                }
            });
    }
    let rim_mask = (has_rim_alpha && rim_pixels.iter().any(|&v| v < 255))
        .then(|| surface_mips(edge, rim_pixels));
    Ok(CharacterSurface {
        packed: surface_mips(edge, pixels),
        rim_mask,
    })
}

#[allow(clippy::cast_precision_loss, reason = "bounded texture dimensions")]
fn visit_texels(pixels: &mut [u8], edge: u32, visit: impl Fn(&mut [u8; 4], f32, f32) + Sync) {
    let size = edge as f32;
    pixels
        .par_chunks_mut(edge as usize * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let v = (y as f32 + 0.5) / size;
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                visit(pixel, (x as f32 + 0.5) / size, v);
            }
        });
}
