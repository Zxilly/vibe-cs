use vibe_cs_source_assets::{Encoding, NativeBatch, NativeBlend, NativeMaterial, NativeTexture};

type Rgb = [f32; 3];

fn unit(value: u8) -> f32 {
    f32::from(value) / 255.
}

fn linear(value: u8) -> f32 {
    let x = unit(value);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn multiply(a: Rgb, b: Rgb) -> Rgb {
    std::array::from_fn(|i| a[i] * b[i])
}

// Average a small authored mip in linear space. The native scene keeps
// compressed blocks; texture2ddecoder returns BGRA, not RGBA.
fn average(texture: &NativeTexture, albedo: bool) -> Result<[f32; 4], &'static str> {
    let mip = texture
        .mips
        .iter()
        .find(|m| m.width.max(m.height) <= 16)
        .unwrap_or_else(|| texture.mips.last().unwrap());
    let width = mip.width as usize;
    let height = mip.height as usize;
    let mut pixels = vec![0; width * height];
    let decoded = match texture.encoding {
        Encoding::Bc1 => texture2ddecoder::decode_bc1,
        Encoding::Bc3 => texture2ddecoder::decode_bc3,
        Encoding::Bc7 => texture2ddecoder::decode_bc7,
        Encoding::Bc4 => texture2ddecoder::decode_bc4,
        Encoding::Bc5 => texture2ddecoder::decode_bc5,
        Encoding::R8 => return Ok(mean(mip.data.iter().map(|&v| [v, 0, 0, 255]), true)),
        Encoding::Rgba8 => {
            return Ok(mean(
                mip.data.as_chunks::<4>().0.iter().copied(),
                !albedo || texture.linear,
            ));
        }
        Encoding::Bc6h => return Err("unexpected HDR surface encoding"),
    };
    decoded(&mip.data, width, height, &mut pixels)?;
    Ok(mean(
        pixels.into_iter().map(|pixel| {
            let [b, g, r, a] = pixel.to_le_bytes();
            [r, g, b, a]
        }),
        !albedo || texture.linear,
    ))
}

fn mean(pixels: impl Iterator<Item = [u8; 4]>, is_linear: bool) -> [f32; 4] {
    let mut sum = [0.; 4];
    let mut count = 0.;
    for rgb in pixels {
        for i in 0..4 {
            sum[i] += if is_linear || i == 3 {
                unit(rgb[i])
            } else {
                linear(rgb[i])
            };
        }
        count += 1.;
    }
    sum.map(|s| s / count)
}

pub(super) struct Albedo {
    layers: Vec<Rgb>,
    model_tint: f32,
    surface: [u8; 3],
}

impl Albedo {
    pub(super) fn new(
        material: &NativeMaterial,
        textures: &[NativeTexture],
    ) -> Result<Self, &'static str> {
        let color = |i: usize| average(&textures[i], true).map(|[r, g, b, _]| [r, g, b]);
        let mut model_tint = 1.;
        let base = material.texture.map(color).transpose()?.unwrap_or([1.; 3]);
        let layers = match &material.blend {
            Some(NativeBlend::Height {
                color_tint,
                model_tint_amount,
                layers,
                ..
            }) => {
                // Native batches precombine placement and material tints except for height blends.
                model_tint = *model_tint_amount;
                layers
                    .iter()
                    .map(|layer| {
                        let [r, g, b] = color(layer.texture)?;
                        let m = &layer.tinted;
                        let corrected = std::array::from_fn(|i| {
                            let row = &m[i * 4..];
                            (row[0] * r + row[1] * g + row[2] * b + row[3]).max(0.)
                        });
                        Ok(multiply(corrected, *color_tint))
                    })
                    .collect::<Result<_, &'static str>>()?
            }
            Some(NativeBlend::Mask {
                layer2,
                tint1,
                tint2,
                ..
            }) => vec![multiply(base, *tint1), multiply(color(*layer2)?, *tint2)],
            _ => vec![
                material
                    .water
                    .as_ref()
                    .map_or(base, |water| water.fog_color),
            ],
        };
        // Match map_full.wgsl's base normal B and authored AO channel. Unlike
        // albedo these are raw data, even when sharing a color texture.
        let raw = |i: usize| average(&textures[i], false);
        let roughness = match (material.water.as_ref(), material.normal0) {
            (Some(water), _) => water.roughness[0],
            (_, Some((i, ..))) => raw(i)?[2],
            _ => 0.75,
        };
        let ao = match material.ao0 {
            Some((i, _, _, channel)) => raw(i)?[usize::from(channel)],
            None => 1.,
        };
        let metalness = match material.metalness_texture {
            Some(i) => raw(i)?[3],
            None => material.metalness,
        };
        Ok(Self {
            layers,
            model_tint,
            surface: [roughness, ao, metalness].map(encode),
        })
    }

    pub(super) fn vertex(&self, batch: &NativeBatch, i: usize) -> [u8; 12] {
        let paint = batch.paint.get(i).copied().unwrap_or_default();
        let mut color = self.layers[0];
        for (layer, weight) in self.layers[1..].iter().zip(paint) {
            color = std::array::from_fn(|c| color[c] + (layer[c] - color[c]) * unit(weight));
        }
        let tint = batch.tints[i];
        let mut packed = [255; 12];
        for c in 0..3 {
            packed[c] = encode(color[c] * (1. + self.model_tint * (linear(tint[c]) - 1.)));
        }
        if let Some(light) = batch.vlight.get(i) {
            packed[4..8].copy_from_slice(light);
        } else {
            packed[11] = 0;
        }
        packed[8..11].copy_from_slice(&self.surface);
        packed
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded normalized color byte"
)]
fn encode(value: f32) -> u8 {
    (255. * value.clamp(0., 1.)).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_cs_source_assets::NativeMip;

    #[test]
    fn only_srgb_albedo_decodes_rgb_and_never_alpha() {
        let mut texture = NativeTexture {
            encoding: Encoding::Rgba8,
            linear: false,
            mips: vec![NativeMip {
                width: 1,
                height: 1,
                data: vec![128; 4],
            }],
        };
        assert_eq!(
            average(&texture, true).unwrap().map(encode),
            [55, 55, 55, 128]
        );
        assert_eq!(average(&texture, false).unwrap().map(encode), [128; 4]);
        texture.linear = true;
        assert_eq!(average(&texture, true).unwrap().map(encode), [128; 4]);
    }
}
