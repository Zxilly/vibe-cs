//! Bilinear lightmap sampling and probe fallback for unbaked texels.
use crate::{
    bc6h::decode_bc6h_block,
    map_scene::{Encoding, Lightmap, LightmapImage},
};

use super::{Sample, atlas::Cache, decode, encode};

/// A lightmap texel this many times darker than the probes around it, or
/// darker still, was left unlit by the baker, which lights only what players
/// can see: the probes' irradiance lights it instead, while the share of the
/// sun stays the lightmap's. From [`BAKED_FROM`] on the lightmap is
/// kept as it is. Measured over the lightmapped surfaces of Mirage, Nuke,
/// Inferno and Ancient, the lightmap is within a stop of the probes on 75-86%
/// of the area. Where it is below 2^-10 of them it is near black (irradiance
/// under 0.002) on 96-100% of that area; from there to 2^-7 the near black
/// share falls off, and above it are shadows the probes are too coarse to
/// hold.
pub(super) const UNBAKED_BELOW: f32 = 1.0 / 1024.0;
pub(super) const BAKED_FROM: f32 = 1.0 / 256.0;

/// Reads a lightmap at the vertices of the draws that would sample it, into
/// the light they carry instead.
pub(in crate::map_render) struct LightmapSampler<'a> {
    lightmap: &'a Lightmap<LightmapImage>,
    irradiance: Cache<[f32; 3]>,
    shadow: Cache<[u8; 4]>,
}

/// The four texels around a point of an image with their bilinear weights,
/// clamped at its edges.
fn footprint(image: &LightmapImage, uv: [f32; 2]) -> [([usize; 2], f32); 4] {
    let edges = [image.level.width as usize, image.level.height as usize];
    #[allow(clippy::cast_precision_loss, reason = "a texture edge")]
    let at: [f32; 2] =
        std::array::from_fn(|i| (uv[i] * edges[i] as f32 - 0.5).clamp(0.0, (edges[i] - 1) as f32));
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "not negative"
    )]
    let base = at.map(|value| value as usize);
    #[allow(clippy::cast_precision_loss, reason = "a texel coordinate")]
    let blend: [f32; 2] = std::array::from_fn(|i| at[i] - base[i] as f32);
    std::array::from_fn(|corner| {
        let step = [corner & 1, corner >> 1];
        let texel = std::array::from_fn(|i| (base[i] + step[i]).min(edges[i] - 1));
        let weight = (0..2)
            .map(|i| {
                if step[i] == 1 {
                    blend[i]
                } else {
                    1.0 - blend[i]
                }
            })
            .product();
        (texel, weight)
    })
}

/// The block holding a texel of an image, and the texel's place in it.
fn place(image: &LightmapImage, [x, y]: [usize; 2]) -> (usize, usize) {
    let wide = (image.level.width as usize).div_ceil(4);
    ((y / 4) * wide + x / 4, (y % 4) * 4 + x % 4)
}

impl<'a> LightmapSampler<'a> {
    pub(in crate::map_render) fn new(lightmap: &'a Lightmap<LightmapImage>) -> Self {
        Self {
            lightmap,
            irradiance: Cache::new(),
            shadow: Cache::new(),
        }
    }

    /// The light at stored lightmap coordinates, where the probes give
    /// `probes`; the scene format's light bytes in and out. The probes stand in
    /// for the irradiance only: the share of the sun stays the lightmap's, as
    /// the probes are too coarse to place a shadow.
    pub(in crate::map_render) fn vertex(
        &mut self,
        coordinates: [u16; 2],
        probes: [u8; 4],
    ) -> [u8; 4] {
        let baked = self.sample(coordinates);
        let probes = decode(probes).irradiance;
        let share = unbaked(largest(baked.irradiance), largest(probes));
        encode(Sample {
            irradiance: std::array::from_fn(|i| {
                baked.irradiance[i] + (probes[i] - baked.irradiance[i]) * share
            }),
            sun: baked.sun,
        })
    }

    /// The light the lightmap holds at stored coordinates.
    fn sample(&mut self, coordinates: [u16; 2]) -> Sample {
        let scale = self.lightmap.uv_scale;
        let uv = std::array::from_fn(|i| f32::from(coordinates[i]) / 65_535.0 * scale[i]);
        let mut sample = Sample {
            irradiance: [0.0; 3],
            sun: 1.0,
        };
        let image = &self.lightmap.irradiance;
        for (texel, weight) in footprint(image, uv) {
            let address = place(image, texel);
            let value = self.irradiance.texel(0, address, || {
                let block = image.level.data[address.0 * 16..].first_chunk();
                decode_bc6h_block(block.expect("a level holds all the blocks of its size"))
            });
            for (sum, value) in sample.irradiance.iter_mut().zip(value) {
                *sum += weight * value;
            }
        }
        let image = &self.lightmap.shadow;
        let mask = self.lightmap.shadow_mask;
        // Bytes of one block.
        let size = if image.encoding == Encoding::Bc4 {
            8
        } else {
            16
        };
        for (texel, weight) in footprint(image, uv) {
            let address = place(image, texel);
            let value = self.shadow.texel(0, address, || {
                let mut words = [0_u32; 16];
                let block = &image.level.data[address.0 * size..][..size];
                match image.encoding {
                    Encoding::Bc4 => texture2ddecoder::decode_bc4_block(block, &mut words),
                    Encoding::Bc5 => texture2ddecoder::decode_bc5_block(block, &mut words),
                    _ => texture2ddecoder::decode_bc7_block(block, &mut words),
                }
                // The words are BGRA.
                words.map(|word| {
                    let [b, g, r, a] = word.to_le_bytes();
                    [r, g, b, a]
                })
            });
            let shadowed: f32 = value
                .iter()
                .zip(mask)
                .map(|(&byte, part)| f32::from(byte) / 255.0 * part)
                .sum();
            sample.sun -= weight * shadowed;
        }
        sample
    }
}

/// How much of a lightmapped point's irradiance the probes give instead of the lightmap,
/// from the largest channel of each one's irradiance: 1 where the baker left
/// the lightmap unlit, exactly 0 where it baked it. The scene's renderer
/// applies the same rule per pixel.
pub(super) fn unbaked(lightmap: f32, probes: f32) -> f32 {
    if probes <= 0.0 {
        return 0.0;
    }
    let t = ((lightmap / probes - UNBAKED_BELOW) / (BAKED_FROM - UNBAKED_BELOW)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

fn largest(irradiance: [f32; 3]) -> f32 {
    irradiance.into_iter().fold(0.0, f32::max)
}
