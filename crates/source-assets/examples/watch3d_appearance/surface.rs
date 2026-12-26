//! Convert the native actor shaders' texture channels to Three.js PBR inputs.
use crate::{Result, actor_texture::decode_texture_rgba};
use serde_json::{Value, json};
use vibe_cs_source_assets::{
    NativeActorMaterial, NativeAlphaMode, NativeSkinnedModel, NativeStickerFinishKind,
};

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "UNORM8 quantization"
)]
fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn normal([red, green, _, _]: [u8; 4]) -> [u8; 4] {
    // actor_pbr.wgsl::decode_hemi_oct_normal, in the authored tangent basis.
    let x = (f32::from(red) + f32::from(green) - 256.) / 255.;
    let y = (f32::from(green) - f32::from(red)) / 255.;
    let z = 1. - x.abs() - y.abs();
    let half = 0.5 / (x * x + y * y + z * z).sqrt();
    [
        byte(x * half + 0.5),
        byte(y * half + 0.5),
        byte(z * half + 0.5),
        255,
    ]
}

fn orm([r, g, b, coverage]: [u8; 4], [min, max]: [f32; 2]) -> [u8; 4] {
    // The paint compositor removes exposed substrate and sticker coverage
    // from A. Character surfaces instead use A as the textile blend.
    [
        b,
        r,
        byte(min + (max - min) * (f32::from(g) / 255.)),
        coverage,
    ]
}

type Image = (u32, u32, Vec<u8>);

// All five stickers share two samplers, one for linear data (projection
// masks and flake normals), one for sRGB artwork. Repeated stickers use
// the same spectrum/artwork, but each keeps its own position and wear.
#[derive(Default)]
struct Atlas(Vec<Image>);

impl Atlas {
    fn insert(&mut self, image: Image) -> usize {
        if let Some(index) = self.0.iter().position(|other| *other == image) {
            return index;
        }
        self.0.push(image);
        self.0.len() - 1
    }

    fn write(self, pixels: &mut Vec<Vec<u8>>) -> Result<Value> {
        let mut tiles = Vec::new();
        let (mut x, mut y, mut row, mut width) = (0, 0, 0, 0);
        for &(w, h, _) in &self.0 {
            if x + w > 2048 {
                x = 0;
                y += row;
                row = 0;
            }
            tiles.push([x, y, w, h]);
            x += w;
            width = width.max(x);
            row = row.max(h);
        }
        let height = y + row;
        if width > 8192 || height > 8192 || width * height > 8 * 1024 * 1024 {
            return Err("sticker atlas too large".into());
        }
        let mut data = vec![0; (width * height * 4) as usize];
        for ([left, top, w, _], (_, _, image)) in tiles.iter().copied().zip(self.0) {
            let first = ((top * width + left) * 4) as usize;
            for (i, line) in image.chunks_exact((w * 4) as usize).enumerate() {
                let start = first + i * (width * 4) as usize;
                data[start..start + line.len()].copy_from_slice(line);
            }
        }
        pixels.push(data);
        Ok(json!({"size": [width, height], "tiles":tiles}))
    }
}

// The projected UV coverage of one sticker is usually a tiny fraction
// of the full weapon. Retain a one-texel border for bilinear filtering.
fn projection((width, height, data): Image) -> Option<(Image, [u32; 4])> {
    let (mut left, mut right, mut top, mut bottom) = (width, 0, height, 0);
    for (y, line) in (0..height).zip(data.chunks_exact((width * 4) as usize)) {
        for (x, pixel) in (0..width).zip(line.as_chunks::<4>().0) {
            if pixel[0] != 0 {
                left = left.min(x.saturating_sub(1));
                right = right.max((x + 2).min(width));
                top = top.min(y.saturating_sub(1));
                bottom = bottom.max((y + 2).min(height));
            }
        }
    }
    if left >= right {
        return None;
    }
    let mut cropped = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
    for y in top..bottom {
        let offset = y * width;
        cropped.extend_from_slice(
            &data[((offset + left) * 4) as usize..((offset + right) * 4) as usize],
        );
    }
    Some((
        (right - left, bottom - top, cropped),
        [left, top, width, height],
    ))
}

fn finishes(
    mat: &NativeActorMaterial,
    model: &NativeSkinnedModel,
    pixels: &mut Vec<Vec<u8>>,
) -> Result<Value> {
    let image = |index: usize| decode_texture_rgba(&model.textures[index], 1024);
    let mut data = Atlas::default();
    let mut colors = Atlas::default();
    let mut layers = Vec::new();
    for finish in &mat.sticker_finishes {
        let Some((mask, crop)) = projection(image(finish.projection_texture)?) else {
            continue;
        };
        let mask = data.insert(mask);
        let boost = finish.sfx_boost;
        layers.push(match finish.kind {
            NativeStickerFinishKind::Holo { spectrum_texture, levels, boost_factor, clamp_spectrum } => json!({
                "kind":"holo", "mask":mask, "crop":crop, "boost":boost,
                "color":colors.insert(image(spectrum_texture)?), "levels":levels,
                "factor":boost_factor, "clamp":clamp_spectrum,
            }),
            NativeStickerFinishKind::Glitter { flake_normal_texture, color_texture, albedo_levels, glitter_scale, automatic_pbr } => json!({
                "kind":"glitter", "mask":mask, "crop":crop, "boost":boost,
                "color":colors.insert(image(color_texture)?), "levels":albedo_levels,
                "normal":data.insert(image(flake_normal_texture)?), "scale":glitter_scale, "fit":automatic_pbr,
            }),
        });
    }
    if layers.is_empty() {
        return Ok(Value::Null);
    }
    let data = data.write(pixels)?;
    let colors = colors.write(pixels)?;
    Ok(json!({"data":data, "colors":colors, "layers":layers}))
}

// Accessory parts can repeat the same complete material with distinct
// texture indices. Share only byte-identical draws, including finish metadata.
pub(super) fn materials(
    model: &mut NativeSkinnedModel,
    pixels: &mut Vec<Vec<u8>>,
    is_weapon: bool,
) -> Result<Vec<Value>> {
    let mut surfaces = Vec::new();
    let mut ranges = Vec::<std::ops::Range<usize>>::new();
    let mut remap = Vec::with_capacity(model.materials.len());
    for mat in &model.materials {
        let start = pixels.len();
        let meta = material(mat, model, pixels, is_weapon)?;
        let duplicate = surfaces
            .iter()
            .zip(&ranges)
            .position(|(other, range)| *other == meta && pixels[range.clone()] == pixels[start..]);
        if let Some(index) = duplicate {
            remap.push(index);
            pixels.truncate(start);
        } else {
            remap.push(surfaces.len());
            surfaces.push(meta);
            ranges.push(start..pixels.len());
        }
    }
    for draw in &mut model.draws {
        draw.material = remap[draw.material];
    }
    Ok(surfaces)
}

fn material(
    mat: &NativeActorMaterial,
    model: &NativeSkinnedModel,
    pixels: &mut Vec<Vec<u8>>,
    is_weapon: bool,
) -> Result<Value> {
    let mut layer = |index: Option<usize>,
                     edge,
                     convert: &dyn Fn([u8; 4]) -> [u8; 4]|
     -> Result<Option<[u32; 2]>> {
        let Some(index) = index else { return Ok(None) };
        let (width, height, mut bytes) = decode_texture_rgba(&model.textures[index], edge)?;
        for pixel in bytes.as_chunks_mut::<4>().0 {
            *pixel = convert(*pixel);
        }
        pixels.push(bytes);
        Ok(Some([width, height]))
    };
    let opaque = mat.alpha_mode == NativeAlphaMode::Opaque && !mat.metal_from_albedo_alpha;
    // Keep the decal's normal and surface boundaries at the same resolution
    // as its artwork. A softer packed mask leaks the base paint into the foil.
    let finish_edge = if mat.sticker_finishes.is_empty() {
        1024
    } else {
        2048
    };
    let color = layer(mat.albedo, 2048, &|[r, g, b, a]| {
        [r, g, b, if opaque { 255 } else { a }]
    })?;
    let normals = layer(mat.normal, finish_edge, &normal)?;
    let packed = if let Some(surface) = mat.roughness_metalness {
        layer(Some(surface), finish_edge, &|pixel| {
            orm(pixel, mat.metalness_range)
        })?
    } else if mat.normal_roughness_in_blue {
        layer(mat.normal, 1024, &|[_, _, rough, _]| {
            [255, rough, byte(mat.metalness), 0]
        })?
    } else {
        None
    };
    Ok(json!({
        "color":color, "normal":normals,"orm":packed,
        "finish": finishes(mat, model, pixels)?,
        "tint":mat.linear_tint, "opacity":mat.tint[3], "cutoff":if mat.alpha_cutout {mat.alpha_cutoff} else {0.},
        "transparent":mat.alpha_mode==NativeAlphaMode::Blend, "twoSided":mat.two_sided,
        "metal":mat.metalness, "metalFromAlpha":mat.metal_from_albedo_alpha,
        "weaponBias": (is_weapon && !mat.normal_roughness_in_blue).then_some(mat.metalness_transition_bias),
        "pearlescence":mat.pearlescent_scale,
        "sheen":(!is_weapon && mat.roughness_metalness.is_some())
            .then_some(mat.cloth_sheen.unwrap_or([1., 1., 1., 0.667])),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn converts_source_normals_and_packed_channels() {
        assert_eq!(normal([128, 128, 0, 0]), [128, 128, 255, 255]);
        assert_eq!(orm([37, 255, 78, 10], [0.1, 0.8]), [78, 37, 204, 10]);
        assert_eq!(orm([49, 0, 87, 0], [0., 1.]), [87, 49, 0, 0]);
    }

    #[test]
    fn preserves_mask_coordinates_and_shares_duplicate_tiles() {
        let mut data = vec![0; 6 * 6 * 4];
        data[(6 * 2 + 4) * 4] = 127;
        let (mask, crop) = projection((6, 6, data)).unwrap();
        assert_eq!(crop, [3, 1, 6, 6]);
        assert_eq!([mask.0, mask.1], [3, 3]);
        assert!(projection((4, 4, vec![0; 64])).is_none());
        let mut atlas = Atlas::default();
        assert_eq!(atlas.insert(mask.clone()), 0);
        assert_eq!(atlas.insert(mask), 0);
        assert_eq!(atlas.insert((1, 1, vec![255; 4])), 1);
        let mut pixels = vec![];
        let header = atlas.write(&mut pixels).unwrap();
        assert_eq!(header["size"], json!([4, 3]));
        assert_eq!(pixels[0][5 * 4], 127);
        assert_eq!(pixels[0][3 * 4], 255);
    }
}
