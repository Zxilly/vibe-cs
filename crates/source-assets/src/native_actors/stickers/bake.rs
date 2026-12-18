//! UV2-to-UV0 sticker projection rasterization and material map compositing.

use rayon::{iter::Either, prelude::*};

use super::{
    Sticker, overlaps_sticker, read_image,
    sample::{blend, byte, decode_normal, encode_normal, lerp, normalize},
};
use crate::{
    Result, VtexMip,
    native_actors::{
        Source, skinned,
        skins::{
            PaintBake, sample_linear, surface_mips,
            texture::{Image, linear_to_srgb},
        },
    },
};

pub(in crate::native_actors) struct Baked {
    pub(in crate::native_actors) colour: PaintBake,
    pub(in crate::native_actors) normal: PaintBake,
    pub(in crate::native_actors) surface: PaintBake,
    /// Typed live holo/glitter sticker finish projections and authored maps.
    pub(in crate::native_actors) finishes: Vec<BakedFinish>,
}

pub(in crate::native_actors) struct BakedFinish {
    pub(in crate::native_actors) projection_mips: Vec<VtexMip>,
    pub(in crate::native_actors) sfx_boost: f32,
    pub(in crate::native_actors) kind: BakedFinishKind,
}

pub(in crate::native_actors) enum BakedFinishKind {
    Holo {
        spectrum_mip: VtexMip,
        levels: [f32; 3],
        boost_factor: f32,
        clamp_spectrum: bool,
    },
    Glitter {
        flake_normal_mip: VtexMip,
        color_mip: VtexMip,
        albedo_levels: [f32; 3],
        glitter_scale: f32,
        automatic_pbr: bool,
    },
}

enum LiveFinishKind<'a> {
    Holo {
        spectrum: &'a Image,
        levels: [f32; 3],
        boost_factor: f32,
        clamp_spectrum: bool,
    },
    Glitter {
        flake_normal: &'a Image,
        colour: &'a Image,
        albedo_levels: [f32; 3],
        glitter_scale: f32,
        automatic_pbr: bool,
    },
}

struct LiveFinish<'a> {
    sticker: usize,
    channel: usize,
    sfx_boost: f32,
    kind: LiveFinishKind<'a>,
}

#[allow(clippy::cast_precision_loss, reason = "bounded texture coordinates")]
#[expect(
    clippy::too_many_arguments,
    reason = "the bake combines paint, decal, and projection inputs for one material"
)]
pub(in crate::native_actors) fn bake(
    source: &Source,
    material: &str,
    base_colour: Option<&str>,
    base_normal: Option<&str>,
    opaque_refract: Option<(&str, f32)>,
    paint: Option<PaintBake>,
    surface: Option<PaintBake>,
    metalness_range: [f32; 2],
    stickers: &[Sticker],
    edge: u32,
) -> Result<Baked> {
    let colour = if let Some(paint) = paint {
        let pixels = paint.mips.into_iter().next().expect("paint base level");
        Some(Image::rgba8(paint.edge, paint.edge, pixels))
    } else {
        read_image(source, base_colour, edge)?
    };
    let refract_mask = opaque_refract
        .map(|(path, opacity)| {
            Ok::<_, crate::SourceAssetError>((read_image(source, Some(path), edge)?, opacity))
        })
        .transpose()?
        .and_then(|(img, opacity)| img.map(|img| (img, opacity)));
    let base_normal = read_image(source, base_normal, edge)?;
    let base_surface = surface.map(|surface| {
        let pixels = surface.mips.into_iter().next().expect("surface base level");
        Image::rgba8(surface.edge, surface.edge, pixels)
    });
    let size = (edge * edge * 4) as usize;
    let mut albedo = vec![0; size];
    let mut normal = vec![0; size];
    let mut surface = vec![0; size];
    let live: Vec<_> = stickers
        .iter()
        .enumerate()
        .flat_map(|(index, sticker)| {
            [
                sticker.spectrum.as_ref().map(|spectrum| LiveFinish {
                    sticker: index,
                    channel: 0,
                    sfx_boost: sticker.sfx_boost,
                    kind: LiveFinishKind::Holo {
                        spectrum,
                        levels: sticker.holo_levels,
                        boost_factor: sticker.boost_factor,
                        clamp_spectrum: sticker.clamp_spectrum,
                    },
                }),
                sticker
                    .glitter_normal
                    .as_ref()
                    .map(|flake_normal| LiveFinish {
                        sticker: index,
                        channel: 1,
                        sfx_boost: sticker.sfx_boost,
                        kind: LiveFinishKind::Glitter {
                            flake_normal,
                            colour: &sticker.colour,
                            albedo_levels: sticker.albedo_levels,
                            glitter_scale: sticker.glitter_scale,
                            automatic_pbr: sticker.automatic_pbr,
                        },
                    }),
            ]
            .into_iter()
            .flatten()
        })
        .collect();
    let stride = 4 * live.len();
    let mut projected_effects = vec![0; size * live.len()];
    let finish_pixels = if stride == 0 {
        Either::Right((0..size / 4).into_par_iter().map(|_| None))
    } else {
        Either::Left(projected_effects.par_chunks_exact_mut(stride).map(Some))
    };
    let projection = sticker_projection(stickers, material, edge);
    albedo
        .par_chunks_exact_mut(4)
        .zip(normal.par_chunks_exact_mut(4))
        .zip(surface.par_chunks_exact_mut(4))
        .zip(finish_pixels)
        .enumerate()
        .for_each(|(index, (((albedo, normal), surface), finish_pixel))| {
            let u = ((index % edge as usize) as f32 + 0.5) / edge as f32;
            let v = ((index / edge as usize) as f32 + 0.5) / edge as f32;
            let [red, green, blue, alpha] = colour
                .as_ref()
                .map_or([1.0; 4], |image| image.sample_srgb(u, v, [false; 2]));
            let mut rgb = [red, green, blue];
            if let Some((ref mask_img, refract_opacity)) = refract_mask {
                // `F_OPAQUE_REFRACT` (e.g. `kc_sticker_display_case` clear acrylic slab):
                // replace milky opaque diffuse base with dark refractive acrylic where
                // `g_tOpaqueRefractMask` is active so specular IBL & crisp bevels dominate.
                let mask = sample_linear(mask_img, u, v, [false; 2])[0];
                let atten = (1.0 - mask * refract_opacity).clamp(0.0, 1.0);
                rgb = rgb.map(|c| c * atten);
            }
            let mut encoded = base_normal.as_ref().map_or([128.0 / 255.0; 2], |image| {
                let [r, g, ..] = sample_linear(image, u, v, [false; 2]);
                [r, g]
            });
            let [mut roughness, raw_metal, mut ao, _cloth] =
                base_surface.as_ref().map_or([0.5, 0.0, 1.0, 0.0], |image| {
                    sample_linear(image, u, v, [false; 2])
                });
            let mut metalness = lerp(metalness_range[0], metalness_range[1], raw_metal);
            let mut sticker_cov: f32 = 0.0;
            let mut finish = [[0.0; 4]; 10];
            if let Some(position) = projection[index] {
                for (slot, sticker) in stickers.iter().enumerate() {
                    let Some(uv) = sticker.uv_at(position) else {
                        continue;
                    };
                    let decal = sticker.sample(uv);
                    if decal.alpha == 0.0 {
                        continue;
                    }
                    sticker_cov = 1.0 - (1.0 - sticker_cov) * (1.0 - decal.alpha);
                    rgb = blend(rgb, decal.colour.map(|c| c.clamp(0.0, 1.0)), decal.alpha);
                    roughness = lerp(roughness, decal.roughness, decal.alpha);
                    metalness = lerp(metalness, decal.metalness, decal.alpha);
                    if finish_pixel.is_some() {
                        for (effect, pixel) in live.iter().zip(&mut finish) {
                            if effect.sticker == slot {
                                let [mask, horizontal, vertical, effect_alpha] =
                                    decal.finish[effect.channel];
                                let weight = mask * decal.alpha;
                                *pixel = [
                                    weight,
                                    horizontal * weight,
                                    vertical * weight,
                                    effect_alpha * weight,
                                ];
                            } else {
                                for channel in pixel.iter_mut() {
                                    *channel *= 1.0 - decal.alpha;
                                }
                            }
                        }
                    }
                    ao = lerp(ao, ao.powf(0.75), decal.alpha);
                    let base = decode_normal(encoded);
                    let relief =
                        std::array::from_fn(|i| base[i] + decal.normal[i] * decal.alpha * 2.0);
                    let [r, g, ..] = encode_normal(blend(base, normalize(relief), decal.alpha));
                    encoded = [f32::from(r) / 255.0, f32::from(g) / 255.0];
                }
            }
            let [red, green, blue] = rgb.map(|channel| byte(linear_to_srgb(channel)));
            albedo.copy_from_slice(&[red, green, blue, byte(alpha)]);
            normal.copy_from_slice(&[byte(encoded[0]), byte(encoded[1]), 0, 255]);
            surface.copy_from_slice(&[roughness, metalness, ao, sticker_cov].map(byte));
            if let Some(pixel) = finish_pixel {
                for (dst, effect) in pixel.as_chunks_mut::<4>().0.iter_mut().zip(finish) {
                    dst.copy_from_slice(&effect.map(byte));
                }
            }
        });
    let mut finishes = Vec::new();
    for (slot, live) in live.into_iter().enumerate() {
        let offset = slot * 4;
        let pixels: Vec<_> = projected_effects
            .chunks_exact(stride)
            .flat_map(|pixel| pixel[offset..offset + 4].iter().copied())
            .collect();
        if !pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[0] != 0) {
            continue;
        }
        let projection_mips = skinned::baked_levels(surface_mips(edge, pixels))
            .into_iter()
            .filter(|mip| mip.width <= 1024)
            .collect();
        let kind = match live.kind {
            LiveFinishKind::Holo {
                spectrum,
                levels,
                boost_factor,
                clamp_spectrum,
            } => BakedFinishKind::Holo {
                spectrum_mip: spectrum.rgba8_level(),
                levels,
                boost_factor,
                clamp_spectrum,
            },
            LiveFinishKind::Glitter {
                flake_normal,
                colour,
                albedo_levels,
                glitter_scale,
                automatic_pbr,
            } => BakedFinishKind::Glitter {
                flake_normal_mip: flake_normal.rgba8_level(),
                color_mip: colour.rgba8_level(),
                albedo_levels,
                glitter_scale,
                automatic_pbr,
            },
        };
        finishes.push(BakedFinish {
            projection_mips,
            sfx_boost: live.sfx_boost,
            kind,
        });
    }
    Ok(Baked {
        colour: PaintBake::with_mips(edge, albedo),
        normal: surface_mips(edge, normal),
        surface: surface_mips(edge, surface),
        finishes,
    })
}

/// Rasterize the weapon's second UV set into the first so the composited
/// colour, normals and surface still share one UV stream in VSKM.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "texture coordinates are clamped to the allocated raster"
)]
pub(super) fn sticker_projection(
    stickers: &[Sticker],
    material: &str,
    edge: u32,
) -> Vec<Option<[f32; 2]>> {
    let mut raster = vec![None; edge as usize * edge as usize];
    let draws = stickers
        .first()
        .into_iter()
        .flat_map(|sticker| sticker.projection.iter());
    for triangle in draws
        .filter(|draw| draw.material == material)
        .flat_map(|draw| &draw.triangles)
    {
        if !overlaps_sticker(triangle.sticker, stickers) {
            continue;
        }
        let [a, b, c] = triangle.paint;
        let ab = [b[0] - a[0], b[1] - a[1]];
        let ac = [c[0] - a[0], c[1] - a[1]];
        let cross = |a: [f32; 2], b: [f32; 2]| a[0] * b[1] - a[1] * b[0];
        let determinant = cross(ab, ac);
        if determinant.abs() <= f32::EPSILON {
            continue;
        }
        let min = [0, 1].map(|axis| a[axis].min(b[axis]).min(c[axis]));
        let max = [0, 1].map(|axis| a[axis].max(b[axis]).max(c[axis]));
        // A chart can cross a repeat boundary, but a triangle which repeats
        // itself across a full tile cannot carry a unique baked decal.
        if (0..2).any(|axis| max[axis] - min[axis] > 1.0) {
            continue;
        }
        let bounds = |axis: usize, tile: f32| {
            let pixel = |uv: f32| ((uv - tile) * edge as f32).clamp(0.0, edge as f32);
            pixel(min[axis]).floor() as usize..pixel(max[axis]).ceil() as usize
        };
        for ty in min[1].floor() as i32..=max[1].floor() as i32 {
            for tx in min[0].floor() as i32..=max[0].floor() as i32 {
                for y in bounds(1, ty as f32) {
                    for x in bounds(0, tx as f32) {
                        let p = [
                            tx as f32 + (x as f32 + 0.5) / edge as f32 - a[0],
                            ty as f32 + (y as f32 + 0.5) / edge as f32 - a[1],
                        ];
                        let wb = cross(p, ac) / determinant;
                        let wc = cross(ab, p) / determinant;
                        let wa = 1.0 - wb - wc;
                        if wa >= 0.0 && wb >= 0.0 && wc >= 0.0 {
                            let position = std::array::from_fn(|axis| {
                                wa * triangle.sticker[0][axis]
                                    + wb * triangle.sticker[1][axis]
                                    + wc * triangle.sticker[2][axis]
                            });
                            if stickers
                                .iter()
                                .any(|sticker| sticker.uv_at(position).is_some())
                            {
                                raster[y * edge as usize + x] = Some(position);
                            }
                        }
                    }
                }
            }
        }
    }
    raster
}
