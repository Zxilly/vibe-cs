//! Sampling one stored level of a compiled texture. Block compressed levels
//! are decoded one 4x4 block at a time as samples reach them, from any number
//! of threads: the shared wear and grunge textures store a single 2048² level
//! of which a 256² bake reads a fraction.
use std::sync::OnceLock;

use crate::{Result, SourceAssetError, vtex::VtexLevel};

/// Blocks of a 2048² level: 17 MB of slots.
const MAX_CACHED_BLOCKS: usize = 512 * 512;

/// A decoder of one block into 16 words, each `0xAARRGGBB`.
type BlockDecoder = fn(&[u8], &mut [u32]);

#[derive(Debug)]
pub(in crate::native_actors) struct Image {
    width: u32,
    height: u32,
    texels: Texels,
}

#[derive(Debug)]
enum Texels {
    Blocks {
        decode: BlockDecoder,
        block_bytes: usize,
        /// Whether the decoded image carries a meaningful blue channel (false for 2-channel BC5).
        has_blue: bool,
        /// Whether the alpha a decoder reports is meaningful.
        alpha: bool,
        data: Vec<u8>,
        /// Decoded words of every block, filled as samples reach them;
        /// `None` for a level too large to hold a slot per block (a single
        /// 4096² level has a million), whose blocks are decoded per read.
        words: Option<Vec<OnceLock<[u32; 16]>>>,
    },
    Rgba8(Vec<u8>),
    /// Four half floats a texel.
    Rgba16f(Vec<u8>),
}

impl Image {
    pub(in crate::native_actors) fn from_level(level: VtexLevel) -> Result<Self> {
        let VtexLevel {
            format,
            width,
            height,
            data,
        } = level;
        let codec: Option<(BlockDecoder, usize, bool, bool)> = match format {
            1 => Some((texture2ddecoder::decode_bc1_block, 8, true, false)),
            2 => Some((texture2ddecoder::decode_bc3_block, 16, true, true)),
            20 => Some((texture2ddecoder::decode_bc7_block, 16, true, true)),
            21 => Some((texture2ddecoder::decode_bc5_block, 16, false, false)),
            27 => Some((texture2ddecoder::decode_bc4_block, 8, false, false)),
            _ => None,
        };
        if let Some((decode, block_bytes, has_blue, alpha)) = codec {
            let count = width.div_ceil(4) as usize * height.div_ceil(4) as usize;
            return Ok(Self {
                width,
                height,
                texels: Texels::Blocks {
                    decode,
                    block_bytes,
                    has_blue,
                    alpha,
                    data,
                    words: (count <= MAX_CACHED_BLOCKS)
                        .then(|| std::iter::repeat_with(OnceLock::new).take(count).collect()),
                },
            });
        }
        let texels = match format {
            4 => Texels::Rgba8(data),
            28 => Texels::Rgba8(
                data.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|&[b, g, r, a]| [r, g, b, a])
                    .collect(),
            ),
            3 => Texels::Rgba8(
                data.iter()
                    .flat_map(|&value| [value, value, value, 255])
                    .collect(),
            ),
            // VTEX_FORMAT_R8_UNORM stores glove tint IDs in the red channel.
            33 => Texels::Rgba8(data.iter().flat_map(|&r| [r, 0, 0, 255]).collect()),
            10 => Texels::Rgba16f(data),
            other => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(other)),
        };
        Ok(Self {
            width,
            height,
            texels,
        })
    }

    /// An image of RGBA8 texels, row major.
    pub(in crate::native_actors) fn rgba8(width: u32, height: u32, texels: Vec<u8>) -> Self {
        assert_eq!(texels.len(), width as usize * height as usize * 4);
        Self {
            width,
            height,
            texels: Texels::Rgba8(texels),
        }
    }

    pub(super) fn edge(&self) -> u32 {
        self.width.max(self.height)
    }

    #[allow(clippy::cast_precision_loss, reason = "bounded VTEX dimensions")]
    pub(super) fn texel_size(&self) -> [f32; 2] {
        [1. / self.width as f32, 1. / self.height as f32]
    }

    pub(super) fn has_blue(&self) -> bool {
        match &self.texels {
            Texels::Blocks { has_blue, .. } => *has_blue,
            Texels::Rgba8(_) | Texels::Rgba16f(_) => true,
        }
    }

    pub(super) fn has_alpha(&self) -> bool {
        match &self.texels {
            Texels::Blocks { alpha, .. } => *alpha,
            Texels::Rgba8(_) | Texels::Rgba16f(_) => true,
        }
    }

    pub(in crate::native_actors) fn rgba8_level(&self) -> crate::VtexMip {
        let data = (0..self.height)
            .flat_map(|y| {
                (0..self.width)
                    .flat_map(move |x| self.texel::<false>(x, y).map(super::composite::byte))
            })
            .collect();
        crate::VtexMip {
            width: self.width,
            height: self.height,
            data,
        }
    }

    /// The texel at `(x, y)`, each channel in 0..1 (floats as stored).
    fn texel<const SRGB: bool>(&self, x: u32, y: u32) -> [f32; 4] {
        let at = y as usize * self.width as usize + x as usize;
        match &self.texels {
            Texels::Rgba8(texels) => unorm::<SRGB>(&texels[at * 4..at * 4 + 4]),
            Texels::Rgba16f(texels) => {
                let half = |channel: usize| {
                    let offset = at * 8 + channel * 2;
                    half_to_f32(u16::from_le_bytes([texels[offset], texels[offset + 1]]))
                };
                let colour = |channel| {
                    let value = half(channel);
                    if SRGB { srgb_to_linear(value) } else { value }
                };
                [colour(0), colour(1), colour(2), half(3)]
            }
            Texels::Blocks {
                decode,
                block_bytes,
                has_blue: _,
                alpha,
                data,
                words,
            } => {
                let block = (y / 4) as usize * self.width.div_ceil(4) as usize + (x / 4) as usize;
                let unpack = || {
                    let start = block * *block_bytes;
                    let mut decoded = [0; 16];
                    decode(&data[start..start + *block_bytes], &mut decoded);
                    decoded
                };
                let offset = ((y % 4) * 4 + x % 4) as usize;
                let texel = match words {
                    Some(cache) => cache[block].get_or_init(unpack)[offset],
                    None => unpack()[offset],
                };
                let [blue, green, red, opacity] = texel.to_le_bytes();
                unorm::<SRGB>(&[red, green, blue, if *alpha { opacity } else { 255 }])
            }
        }
    }

    /// Bilinear sample with wrapping, texture coordinates spanning the image
    /// over 0..1.
    pub(super) fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        self.sample_clamped(u, v, [false; 2])
    }

    /// Bilinear sample that clamps the coordinates `clamp` names to the
    /// image's edge texels and wraps the others.
    pub(super) fn sample_clamped(&self, u: f32, v: f32, clamp: [bool; 2]) -> [f32; 4] {
        self.sample_with::<false>(u, v, clamp)
    }

    /// Samples an sRGB view, decoding the colour channels before filtering.
    pub(in crate::native_actors) fn sample_srgb(
        &self,
        u: f32,
        v: f32,
        clamp: [bool; 2],
    ) -> [f32; 4] {
        self.sample_with::<true>(u, v, clamp)
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "texel coordinates are brought into the image before conversion"
    )]
    fn sample_with<const SRGB: bool>(&self, u: f32, v: f32, clamp: [bool; 2]) -> [f32; 4] {
        let place = |coordinate: f32, clamped: bool, size: u32| {
            let coordinate = if clamped {
                coordinate.clamp(0.0, 1.0)
            } else {
                coordinate - coordinate.floor()
            };
            coordinate * size as f32 - 0.5
        };
        let x = place(u, clamp[0], self.width);
        let y = place(v, clamp[1], self.height);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        // After placing in [0, 1], the only out-of-bounds neighbours
        // are -1 and size. Avoid four floating remainders per sample.
        let index = |value: f32, clamped: bool, size: u32| {
            if value < 0.0 {
                if clamped { 0 } else { size - 1 }
            } else if value >= size as f32 {
                if clamped { size - 1 } else { 0 }
            } else {
                value as u32
            }
        };
        let (xa, xb) = (
            index(x0, clamp[0], self.width),
            index(x0 + 1.0, clamp[0], self.width),
        );
        let (ya, yb) = (
            index(y0, clamp[1], self.height),
            index(y0 + 1.0, clamp[1], self.height),
        );
        let sample = |x, y| self.texel::<SRGB>(x, y);
        // Base colour, masks and normal maps often share the bake grid.
        if fx == 0.0 && fy == 0.0 {
            return sample(xa, ya);
        }
        let top = mix(sample(xa, ya), sample(xb, ya), fx);
        let bottom = mix(sample(xa, yb), sample(xb, yb), fx);
        mix(top, bottom, fy)
    }

    /// The texel nearest to a point, with wrapping: for textures read far
    /// below their resolution, where filtering four texels would only decode
    /// more blocks.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "texel coordinates are wrapped into the image before conversion"
    )]
    pub(in crate::native_actors) fn nearest(&self, u: f32, v: f32) -> [f32; 4] {
        let x = ((u - u.floor()) * self.width as f32) as u32;
        let y = ((v - v.floor()) * self.height as f32) as u32;
        self.texel::<false>(x.min(self.width - 1), y.min(self.height - 1))
    }
}

static SRGB_TABLE: OnceLock<[f32; 256]> = OnceLock::new();

pub(in crate::native_actors) fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub(in crate::native_actors) fn linear_to_srgb(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn unorm<const SRGB: bool>(texel: &[u8]) -> [f32; 4] {
    if SRGB {
        let table = SRGB_TABLE.get_or_init(|| {
            #[allow(clippy::cast_precision_loss, reason = "only 256 table indices")]
            std::array::from_fn(|index| srgb_to_linear(index as f32 / 255.0))
        });
        [
            table[usize::from(texel[0])],
            table[usize::from(texel[1])],
            table[usize::from(texel[2])],
            f32::from(texel[3]) / 255.0,
        ]
    } else {
        [0, 1, 2, 3].map(|channel| f32::from(texel[channel]) / 255.0)
    }
}

pub(super) fn mix<const N: usize>(from: [f32; N], to: [f32; N], amount: f32) -> [f32; N] {
    std::array::from_fn(|index| from[index] + (to[index] - from[index]) * amount)
}

/// IEEE 754 binary16 to single precision.
fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2.0_f32.powi(-24),
        31 if mantissa == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + mantissa / 1024.0) * 2.0_f32.powi(exponent - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r8_unorm_preserves_red_only_tint_ids() {
        let image = Image::from_level(VtexLevel {
            format: 33,
            width: 2,
            height: 1,
            data: vec![18, 108],
        })
        .unwrap();
        assert_eq!(image.rgba8_level().data, [18, 0, 0, 255, 108, 0, 0, 255]);
    }

    #[test]
    fn converts_half_floats() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0x0001), 2.0_f32.powi(-24));
        assert!(half_to_f32(0x7c00).is_infinite());
    }

    #[test]
    fn samples_between_texels_and_wraps_at_the_edges() {
        let image = Image::rgba8(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]);
        // Texel centres are at u = 0.25 and 0.75.
        assert_eq!(image.sample(0.25, 0.5), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(image.sample(0.5, 0.5)[0], 0.5);
        // Halfway past the second centre the first one wraps in.
        assert_eq!(image.sample(1.0, 0.5)[0], 0.5);
        assert_eq!(image.sample(-0.25, 0.5)[0], 1.0);
    }

    #[test]
    fn clamps_and_wraps_independent_axes_at_corners() {
        let image = Image::rgba8(
            2,
            2,
            vec![
                0, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 255, 255, 0, 255,
            ],
        );
        assert_eq!(image.sample(-2.0, 3.0), [0.5, 0.5, 0.0, 1.0]);
        assert_eq!(
            image.sample_clamped(-2.0, 3.0, [true, false]),
            [0.0, 0.5, 0.0, 1.0]
        );
        assert_eq!(
            image.sample_clamped(2.0, -3.0, [true, true]),
            [1.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(
            image.sample_srgb(2.75, -3.25, [false; 2]),
            [1.0, 1.0, 0.0, 1.0]
        );
    }

    #[test]
    fn decodes_only_the_blocks_a_sample_reaches() {
        // Two BC4 blocks side by side: endpoints 255/255 then 0/0.
        let mut data = vec![255, 255, 0, 0, 0, 0, 0, 0];
        data.extend([0, 0, 0, 0, 0, 0, 0, 0]);
        let image = Image::from_level(VtexLevel {
            format: 27,
            width: 8,
            height: 4,
            data,
        })
        .unwrap();
        assert_eq!(image.texel::<false>(1, 1), [1.0, 0.0, 0.0, 1.0]);
        let Texels::Blocks { words, .. } = &image.texels else {
            panic!("block texels");
        };
        let words = words.as_ref().expect("a small level is cached");
        assert!(words[0].get().is_some() && words[1].get().is_none());
        assert_eq!(image.texel::<false>(5, 2)[0], 0.0);
    }

    #[test]
    fn nearest_samples_take_the_texel_under_the_point() {
        let image = Image::rgba8(2, 2, (0..16).collect());
        assert_eq!(image.nearest(0.75, 0.25), unorm::<false>(&[4, 5, 6, 7]));
        assert_eq!(image.nearest(0.25, 0.75), unorm::<false>(&[8, 9, 10, 11]));
        // Wrapped, and the far edge stays inside.
        assert_eq!(image.nearest(-0.25, 1.0), unorm::<false>(&[4, 5, 6, 7]));
        assert_eq!(
            image.nearest(0.999_999_9, 0.0),
            unorm::<false>(&[4, 5, 6, 7])
        );
    }

    #[test]
    fn reads_half_float_positions_and_swizzles_bgra() {
        let halves = [0x3c00_u16, 0x3800, 0, 0x3c00];
        let image = Image::from_level(VtexLevel {
            format: 10,
            width: 1,
            height: 1,
            data: halves.iter().flat_map(|half| half.to_le_bytes()).collect(),
        })
        .unwrap();
        assert_eq!(image.sample(0.3, 0.6), [1.0, 0.5, 0.0, 1.0]);
        let bgra = Image::from_level(VtexLevel {
            format: 28,
            width: 1,
            height: 1,
            data: vec![0, 0, 255, 255],
        })
        .unwrap();
        assert_eq!(bgra.sample(0.0, 0.0), [1.0, 0.0, 0.0, 1.0]);
        assert!(matches!(
            Image::from_level(VtexLevel {
                format: 19,
                width: 4,
                height: 4,
                data: vec![0; 16],
            }),
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(19))
        ));
    }
}
