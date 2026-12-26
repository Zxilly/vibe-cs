use super::{Result, actor_texture::decode_texture_rgba};
use vibe_cs_source_assets::NativeTexture;

struct Image {
    w: usize,
    h: usize,
    pixels: Vec<u8>,
}
impl Image {
    fn read(texture: &NativeTexture, edge: u32) -> Result<Self> {
        let (w, h, pixels) = decode_texture_rgba(texture, edge)?;
        Ok(Self {
            w: w as usize,
            h: h as usize,
            pixels,
        })
    }

    // VPK masks and colour tiles can be different resolutions/aspect ratios.
    fn at(&self, base: &Self, index: usize) -> &[u8] {
        let x = index % base.w;
        let y = index / base.w;
        let col = (2 * x + 1) * self.w / (base.w * 2);
        let row = (2 * y + 1) * self.h / (base.h * 2);
        &self.pixels[(row * self.w + col) * 4..][..4]
    }

    // Hemi-octahedral normal map. Measure slope RMS, not average RGB,
    // so flat materials don't pick up detail from quantisation noise.
    fn variance(&self) -> f64 {
        let energy = self
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                let x = f64::from(p[0]) + f64::from(p[1]) - 256.;
                let y = f64::from(p[1]) - f64::from(p[0]);
                let z = (255. - x.abs() - y.abs()).max(1.);
                (x * x + y * y) / (x * x + y * y + z * z)
            })
            .sum::<f64>();
        energy / f64::from(u32::try_from(self.w * self.h).unwrap())
    }
}

// The glTF uses half-resolution normals. Conserve the missing octave of
// slope energy, within the range where the coarse normal is trustworthy.
pub(super) fn slope(texture: &NativeTexture) -> Result<f64> {
    let base = Image::read(texture, 512)?;
    let fine = Image::read(texture, 1024)?;
    Ok(((fine.variance() + 0.0001) / (base.variance() + 0.0001))
        .sqrt()
        .clamp(1., 2.))
}

#[derive(Default)]
struct Fit([[f64; 6]; 4]);

impl Fit {
    fn add(&mut self, row: [f64; 6]) {
        for (i, stats) in self.0.iter_mut().enumerate() {
            for (sum, v) in stats.iter_mut().zip(row) {
                *sum += v * row[i];
            }
        }
    }

    // Joint least squares for height and tint. Ridge on the three slopes
    // gives constant and collinear channels a unique solution too.
    fn finish(mut self) -> [[f64; 4]; 2] {
        let ridge = self.0[3][3] * 0.0002;
        for i in 0..3 {
            self.0[i][i] += ridge;
        }
        for k in 0..4 {
            let pivot = self.0[k][k];
            for x in &mut self.0[k] {
                *x /= pivot;
            }
            let row = self.0[k];
            for (i, other) in self.0.iter_mut().enumerate() {
                if i != k {
                    let factor = other[k];
                    for (x, y) in other.iter_mut().zip(row) {
                        *x -= factor * y;
                    }
                }
            }
        }
        std::array::from_fn(|i| self.0.map(|r| (r[4 + i] * 100_000.).round() / 100_000.))
    }
}

fn linear(v: u8, texture: &NativeTexture) -> f64 {
    let x = f64::from(v) / 255.;
    if texture.linear {
        x
    } else if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

// Secondary UVs are absent in the compact scene. Preserve the mean
// multiplier of the authored overlay after its nonlinear contrast curve.
pub(super) fn overlay(texture: &NativeTexture, dark: f32, bright: f32) -> Result<[f64; 3]> {
    let image = Image::read(texture, 128)?;
    let count = f64::from(u32::try_from(image.w * image.h)?);
    let (dark, bright) = (f64::from(dark), f64::from(bright));
    Ok(std::array::from_fn(|i| {
        let sum = image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                let value = linear(p[i], texture) * 2. - 1.;
                let high = (1. - (1. - value.max(0.)).max(1e-9).powf(bright)) * bright;
                let low = ((1. + value.min(0.)).max(1e-9).powf(dark) - 1.) * dark;
                (1. + high + low).max(0.)
            })
            .sum::<f64>();
        sum / count
    }))
}

// Reduce the original co-located texels to two short transfer functions of
// the available albedo, cavity and roughness. No pixel data is retained.
pub(super) fn response(
    color: &NativeTexture,
    normal: Option<&NativeTexture>,
    mask: &NativeTexture,
    tint: Option<[f32; 2]>,
    channel: u8,
) -> Result<[[f64; 4]; 2]> {
    let color_tile = Image::read(color, 256)?;
    let mask = Image::read(mask, 256)?;
    let detail = normal.map(|n| Image::read(n, 256)).transpose()?;
    let mut fit = Fit::default();
    let [contrast, brightness] = tint.unwrap_or([1., 1.]).map(f64::from);
    for (i, p) in color_tile.pixels.as_chunks::<4>().0.iter().enumerate() {
        let luma = 0.2126 * linear(p[0], color)
            + 0.7152 * linear(p[1], color)
            + 0.0722 * linear(p[2], color);
        let m = mask.at(&color_tile, i);
        let roughness = detail
            .as_ref()
            .map_or(0., |n| f64::from(n.at(&color_tile, i)[2]) / 255.);
        let amount = ((f64::from(m[usize::from(tint.is_some())]) / 255. - 0.5) * contrast + 0.5)
            * brightness;
        fit.add([
            luma,
            f64::from(p[3]) / 255.,
            roughness,
            1.,
            f64::from(m[usize::from(channel)]) / 255.,
            amount.clamp(0., 1.),
        ]);
    }
    Ok(fit.finish())
}

pub(super) fn mean_mask(texture: &NativeTexture, channel: u8) -> Result<[[f64; 4]; 2]> {
    let image = Image::read(texture, 128)?;
    let count = f64::from(u32::try_from(image.w * image.h)?) * 255.;
    Ok([usize::from(channel), 0].map(|i| {
        let sum = image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| f64::from(p[i]))
            .sum::<f64>();
        [0., 0., 0., sum / count]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flat_tiles_and_collinear_channels_have_stable_masks() {
        let mut fit = Fit::default();
        for i in 0..=255 {
            let a = f64::from(i) / 255.;
            fit.add([a, a, 0., 1., 1. - a, 0.45]);
        }
        let [height, mask] = fit.finish();
        for v in [0., 0.35, 1.] {
            let eval = |p: [f64; 4]| p[3] + v * (p[0] + p[1]);
            assert!((eval(height) - (1. - v)).abs() < 0.001);
            assert!((eval(mask) - 0.45).abs() < 0.001);
        }
    }
}
