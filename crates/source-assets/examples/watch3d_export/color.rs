use vibe_cs_source_assets::{
    Encoding, NativeBatch, NativeBlend, NativeLighting, NativeMaterial, NativeTexture,
};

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
fn average(texture: &NativeTexture) -> Result<Rgb, &'static str> {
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
        Encoding::Rgba8 => {
            return Ok(mean(
                mip.data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&[r, g, b, _]| [r, g, b]),
                texture.linear,
            ));
        }
        _ => return Err("unexpected albedo encoding"),
    };
    decoded(&mip.data, width, height, &mut pixels)?;
    Ok(mean(
        pixels.into_iter().map(|pixel| {
            let [b, g, r, _] = pixel.to_le_bytes();
            [r, g, b]
        }),
        texture.linear,
    ))
}

fn mean(pixels: impl Iterator<Item = [u8; 3]>, is_linear: bool) -> Rgb {
    let mut sum = [0.; 3];
    let mut count = 0.;
    for rgb in pixels {
        for i in 0..3 {
            sum[i] += if is_linear {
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
}

impl Albedo {
    pub(super) fn new(
        material: &NativeMaterial,
        textures: &[NativeTexture],
    ) -> Result<Self, &'static str> {
        let color = |i: usize| average(&textures[i]);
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
        Ok(Self { layers, model_tint })
    }

    pub(super) fn shade(
        &self,
        batch: &NativeBatch,
        i: usize,
        normal: Rgb,
        light: &NativeLighting,
    ) -> [u8; 4] {
        let paint = batch.paint.get(i).copied().unwrap_or_default();
        let mut color = self.layers[0];
        for (layer, weight) in self.layers[1..].iter().zip(paint) {
            color = std::array::from_fn(|c| color[c] + (layer[c] - color[c]) * unit(weight));
        }
        let tint = batch.tints[i];
        let length = normal
            .iter()
            .map(|n| n * n)
            .sum::<f32>()
            .sqrt()
            .max(f32::EPSILON);
        let incidence = normal
            .iter()
            .zip(light.sun_direction)
            .map(|(a, b)| a * b)
            .sum::<f32>()
            / length;
        let mut rgba = [255; 4];
        for c in 0..3 {
            // map_render::probes encodes sqrt(irradiance / 25) and sun visibility.
            // Keep shadow detail readable from above and roll bright surfaces off smoothly.
            let illumination = batch.vlight.get(i).map_or(1., |probe| {
                let ambient = 25. * unit(probe[c]).powi(2);
                let direct = unit(probe[3]) * incidence.max(0.) * light.sun_color[c];
                0.42 + 0.73 * ambient.sqrt() + 0.48 * direct
            });
            let radiance =
                color[c] * (1. + self.model_tint * (linear(tint[c]) - 1.)) * illumination;
            rgba[c] = encode(radiance);
        }
        rgba
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded normalized color byte"
)]
fn encode(value: f32) -> u8 {
    (255. * (value / (1. + value)).clamp(0., 1.)).round() as u8
}
