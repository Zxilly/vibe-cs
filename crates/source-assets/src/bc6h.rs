//! Unsigned BC6H blocks to linear floats, for the light probe atlases, which are
//! sampled here and not by a browser.
//!
//! Vendored from `texture2ddecoder` 0.1.2 (`src/bcn/bc6.rs`, `bcn/consts.rs`,
//! `bitreader.rs`), whose BC codecs derive from `Perfare/AssetStudio`
//! `Texture2DDecoderNative/bcn.cpp`; both MIT.
//! See ../licenses/texture2ddecoder-MIT.txt. The endpoint bit layout and the
//! tables are unchanged. Changed: the signed variant is removed, the bit reader
//! is a shifted `u128`, results are floats rather than bytes (through this
//! crate's own `half_to_f32`), and two faults are fixed:
//! - an unsigned endpoint was taken for the maximum when it equalled
//!   `1 << (bits - 1)`, the middle of its range, instead of `(1 << bits) - 1`;
//! - the mask of a transformed endpoint was computed in 16 bits, which
//!   overflows for the 16-bit mode.
#![allow(
    clippy::cast_possible_truncation,
    clippy::unreadable_literal,
    reason = "vendored code, kept close to its source"
)]

// BC 6 & 7
const S_BPTC_A2: [usize; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8,
    2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2,
    2, 15, 15, 15, 15, 15, 2, 2, 15,
];

const S_BPTC_FACTORS: [[u8; 16]; 3] = [
    [0, 21, 43, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 9, 18, 27, 37, 46, 55, 64, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64],
];

const S_BPTC_P2: [usize; 64] = [
    0xcccc, 0x8888, 0xeeee, 0xecc8, 0xc880, 0xfeec, 0xfec8, 0xec80, 0xc800, 0xffec, 0xfe80, 0xe800,
    0xffe8, 0xff00, 0xfff0, 0xf000, 0xf710, 0x008e, 0x7100, 0x08ce, 0x008c, 0x7310, 0x3100, 0x8cce,
    0x088c, 0x3110, 0x6666, 0x366c, 0x17e8, 0x0ff0, 0x718e, 0x399c, 0xaaaa, 0xf0f0, 0x5a5a, 0x33cc,
    0x3c3c, 0x55aa, 0x9696, 0xa55a, 0x73ce, 0x13c8, 0x324c, 0x3bdc, 0x6996, 0xc33c, 0x9966, 0x0660,
    0x0272, 0x04e4, 0x4e40, 0x2720, 0xc936, 0x936c, 0x39c6, 0x639c, 0x9336, 0x9cc6, 0x817e, 0xe718,
    0xccf0, 0x0fcc, 0x7744, 0xee22,
];

/// Endpoint precision and layout of one block mode.
struct Mode {
    /// Later endpoints are signed offsets from the first.
    transformed: bool,
    /// Two pairs of endpoints rather than one.
    partitioned: bool,
    endpoint_bits: u32,
    delta_bits: [u32; 3],
}

const fn mode_info(mode: u8) -> Option<Mode> {
    let (transformed, partitioned, endpoint_bits, delta_bits) = match mode {
        0 => (true, true, 10, [5, 5, 5]),
        1 => (true, true, 7, [6, 6, 6]),
        2 => (true, true, 11, [5, 4, 4]),
        3 => (false, false, 10, [10, 10, 10]),
        6 => (true, true, 11, [4, 5, 4]),
        7 => (true, false, 11, [9, 9, 9]),
        10 => (true, true, 11, [4, 4, 5]),
        11 => (true, false, 12, [8, 8, 8]),
        14 => (true, true, 9, [5, 5, 5]),
        15 => (true, false, 16, [4, 4, 4]),
        18 => (true, true, 8, [6, 5, 5]),
        22 => (true, true, 8, [5, 6, 5]),
        26 => (true, true, 8, [5, 5, 6]),
        30 => (false, true, 6, [6, 6, 6]),
        _ => return None,
    };
    Some(Mode {
        transformed,
        partitioned,
        endpoint_bits,
        delta_bits,
    })
}

/// The 128 bits of a block, read from the least significant upwards.
struct Bits(u128);

impl Bits {
    /// At most 16 bits.
    fn read(&mut self, count: u32) -> u16 {
        let value = (self.0 & ((1 << count) - 1)) as u16;
        self.0 >>= count;
        value
    }
}

fn unquantize(value: u16, bits: u32) -> u16 {
    if bits >= 15 || value == 0 {
        value
    } else if u32::from(value) == (1 << bits) - 1 {
        u16::MAX
    } else {
        (((u32::from(value) << 15) + 0x4000) >> (bits - 1)) as u16
    }
}

fn sign_extend(value: u16, bits: u32) -> u16 {
    let sign = 1_u16 << (bits - 1);
    (value ^ sign).wrapping_sub(sign)
}

/// The sixteen texels of a block, row by row. A reserved mode reads as black.
pub(crate) fn decode_bc6h_block(block: &[u8; 16]) -> [[f32; 3]; 16] {
    let mut bit = Bits(u128::from_le_bytes(*block));
    let mut texels = [[0.0; 3]; 16];
    let mut mode = bit.read(2) as u8;
    // The four endpoints of each channel.
    let mut ep_r = [0_u16; 4];
    let mut ep_g = [0_u16; 4];
    let mut ep_b = [0_u16; 4];

    if mode & 2 != 0 {
        // 5-bit mode
        mode |= (bit.read(3) << 2) as u8;
        match mode {
            2 => {
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(5);
                ep_r[0] |= bit.read(1) << 10;
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(4);
                ep_g[0] |= bit.read(1) << 10;
                ep_b[3] |= bit.read(1);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(4);
                ep_b[0] |= bit.read(1) << 10;
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 2;
                ep_r[3] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 3;
            }

            3 => {
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(10);
                ep_g[1] |= bit.read(10);
                ep_b[1] |= bit.read(10);
            }

            6 => {
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(4);
                ep_r[0] |= bit.read(1) << 10;
                ep_g[3] |= bit.read(1) << 4;
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(5);
                ep_g[0] |= bit.read(1) << 10;
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(4);
                ep_b[0] |= bit.read(1) << 10;
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(4);
                ep_b[3] |= bit.read(1);
                ep_b[3] |= bit.read(1) << 2;
                ep_r[3] |= bit.read(4);
                ep_g[2] |= bit.read(1) << 4;
                ep_b[3] |= bit.read(1) << 3;
            }

            7 => {
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(9);
                ep_r[0] |= bit.read(1) << 10;
                ep_g[1] |= bit.read(9);
                ep_g[0] |= bit.read(1) << 10;
                ep_b[1] |= bit.read(9);
                ep_b[0] |= bit.read(1) << 10;
            }

            10 => {
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(4);
                ep_r[0] |= bit.read(1) << 10;
                ep_b[2] |= bit.read(1) << 4;
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(4);
                ep_g[0] |= bit.read(1) << 10;
                ep_b[3] |= bit.read(1);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(5);
                ep_b[0] |= bit.read(1) << 10;
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(4);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[3] |= bit.read(1) << 2;
                ep_r[3] |= bit.read(4);
                ep_b[3] |= bit.read(1) << 4;
                ep_b[3] |= bit.read(1) << 3;
            }

            11 => {
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(8);
                ep_r[0] |= bit.read(1) << 11;
                ep_r[0] |= bit.read(1) << 10;
                ep_g[1] |= bit.read(8);
                ep_g[0] |= bit.read(1) << 11;
                ep_g[0] |= bit.read(1) << 10;
                ep_b[1] |= bit.read(8);
                ep_b[0] |= bit.read(1) << 11;
                ep_b[0] |= bit.read(1) << 10;
            }

            14 => {
                ep_r[0] |= bit.read(9);
                ep_b[2] |= bit.read(1) << 4;
                ep_g[0] |= bit.read(9);
                ep_g[2] |= bit.read(1) << 4;
                ep_b[0] |= bit.read(9);
                ep_b[3] |= bit.read(1) << 4;
                ep_r[1] |= bit.read(5);
                ep_g[3] |= bit.read(1) << 4;
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(5);
                ep_b[3] |= bit.read(1);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 2;
                ep_r[3] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 3;
            }

            15 => {
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(4);
                ep_r[0] |= bit.read(1) << 15;
                ep_r[0] |= bit.read(1) << 14;
                ep_r[0] |= bit.read(1) << 13;
                ep_r[0] |= bit.read(1) << 12;
                ep_r[0] |= bit.read(1) << 11;
                ep_r[0] |= bit.read(1) << 10;
                ep_g[1] |= bit.read(4);
                ep_g[0] |= bit.read(1) << 15;
                ep_g[0] |= bit.read(1) << 14;
                ep_g[0] |= bit.read(1) << 13;
                ep_g[0] |= bit.read(1) << 12;
                ep_g[0] |= bit.read(1) << 11;
                ep_g[0] |= bit.read(1) << 10;
                ep_b[1] |= bit.read(4);
                ep_b[0] |= bit.read(1) << 15;
                ep_b[0] |= bit.read(1) << 14;
                ep_b[0] |= bit.read(1) << 13;
                ep_b[0] |= bit.read(1) << 12;
                ep_b[0] |= bit.read(1) << 11;
                ep_b[0] |= bit.read(1) << 10;
            }

            18 => {
                ep_r[0] |= bit.read(8);
                ep_g[3] |= bit.read(1) << 4;
                ep_b[2] |= bit.read(1) << 4;
                ep_g[0] |= bit.read(8);
                ep_b[3] |= bit.read(1) << 2;
                ep_g[2] |= bit.read(1) << 4;
                ep_b[0] |= bit.read(8);
                ep_b[3] |= bit.read(1) << 3;
                ep_b[3] |= bit.read(1) << 4;
                ep_r[1] |= bit.read(6);
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(5);
                ep_b[3] |= bit.read(1);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(6);
                ep_r[3] |= bit.read(6);
            }

            22 => {
                ep_r[0] |= bit.read(8);
                ep_b[3] |= bit.read(1);
                ep_b[2] |= bit.read(1) << 4;
                ep_g[0] |= bit.read(8);
                ep_g[2] |= bit.read(1) << 5;
                ep_g[2] |= bit.read(1) << 4;
                ep_b[0] |= bit.read(8);
                ep_g[3] |= bit.read(1) << 5;
                ep_b[3] |= bit.read(1) << 4;
                ep_r[1] |= bit.read(5);
                ep_g[3] |= bit.read(1) << 4;
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(6);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 2;
                ep_r[3] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 3;
            }

            26 => {
                ep_r[0] |= bit.read(8);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(1) << 4;
                ep_g[0] |= bit.read(8);
                ep_b[2] |= bit.read(1) << 5;
                ep_g[2] |= bit.read(1) << 4;
                ep_b[0] |= bit.read(8);
                ep_b[3] |= bit.read(1) << 5;
                ep_b[3] |= bit.read(1) << 4;
                ep_r[1] |= bit.read(5);
                ep_g[3] |= bit.read(1) << 4;
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(5);
                ep_b[3] |= bit.read(1);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(6);
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 2;
                ep_r[3] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 3;
            }

            30 => {
                ep_r[0] |= bit.read(6);
                ep_g[3] |= bit.read(1) << 4;
                ep_b[3] |= bit.read(1);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(1) << 4;
                ep_g[0] |= bit.read(6);
                ep_g[2] |= bit.read(1) << 5;
                ep_b[2] |= bit.read(1) << 5;
                ep_b[3] |= bit.read(1) << 2;
                ep_g[2] |= bit.read(1) << 4;
                ep_b[0] |= bit.read(6);
                ep_g[3] |= bit.read(1) << 5;
                ep_b[3] |= bit.read(1) << 3;
                ep_b[3] |= bit.read(1) << 5;
                ep_b[3] |= bit.read(1) << 4;
                ep_r[1] |= bit.read(6);
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(6);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(6);
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(6);
                ep_r[3] |= bit.read(6);
            }
            _ => {}
        }
    } else {
        match mode {
            0 => {
                ep_g[2] |= bit.read(1) << 4;
                ep_b[2] |= bit.read(1) << 4;
                ep_b[3] |= bit.read(1) << 4;
                ep_r[0] |= bit.read(10);
                ep_g[0] |= bit.read(10);
                ep_b[0] |= bit.read(10);
                ep_r[1] |= bit.read(5);
                ep_g[3] |= bit.read(1) << 4;
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(5);
                ep_b[3] |= bit.read(1);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 2;
                ep_r[3] |= bit.read(5);
                ep_b[3] |= bit.read(1) << 3;
            }

            1 => {
                ep_g[2] |= bit.read(1) << 5;
                ep_g[3] |= bit.read(1) << 4;
                ep_g[3] |= bit.read(1) << 5;
                ep_r[0] |= bit.read(7);
                ep_b[3] |= bit.read(1);
                ep_b[3] |= bit.read(1) << 1;
                ep_b[2] |= bit.read(1) << 4;
                ep_g[0] |= bit.read(7);
                ep_b[2] |= bit.read(1) << 5;
                ep_b[3] |= bit.read(1) << 2;
                ep_g[2] |= bit.read(1) << 4;
                ep_b[0] |= bit.read(7);
                ep_b[3] |= bit.read(1) << 3;
                ep_b[3] |= bit.read(1) << 5;
                ep_b[3] |= bit.read(1) << 4;
                ep_r[1] |= bit.read(6);
                ep_g[2] |= bit.read(4);
                ep_g[1] |= bit.read(6);
                ep_g[3] |= bit.read(4);
                ep_b[1] |= bit.read(6);
                ep_b[2] |= bit.read(4);
                ep_r[2] |= bit.read(6);
                ep_r[3] |= bit.read(6);
            }
            _ => {}
        }
    }

    let Some(info) = mode_info(mode) else {
        return texels;
    };
    let endpoints = if info.partitioned { 4 } else { 2 };
    if info.transformed {
        let mask = ((1_u32 << info.endpoint_bits) - 1) as u16;
        let channels = [&mut ep_r, &mut ep_g, &mut ep_b];
        for (values, bits) in channels.into_iter().zip(info.delta_bits) {
            let base = values[0];
            for value in &mut values[1..endpoints] {
                *value = sign_extend(*value, bits).wrapping_add(base) & mask;
            }
        }
    }
    for values in [&mut ep_r, &mut ep_g, &mut ep_b] {
        for value in &mut values[..endpoints] {
            *value = unquantize(*value, info.endpoint_bits);
        }
    }

    let partition = if info.partitioned {
        usize::from(bit.read(5))
    } else {
        0
    };
    let index_bits = if info.partitioned { 3 } else { 4 };
    let weights = &S_BPTC_FACTORS[index_bits as usize - 2];
    for (texel, out) in texels.iter_mut().enumerate() {
        let (mut subset, mut anchor) = (0, 0);
        if info.partitioned {
            subset = (S_BPTC_P2[partition] >> texel) & 1;
            if subset != 0 {
                anchor = S_BPTC_A2[partition];
            }
        }
        // The anchor texel of a subset is stored one bit shorter.
        let index = bit.read(index_bits - u32::from(texel == anchor));
        let weight = u32::from(weights[usize::from(index)]);
        *out = [&ep_r, &ep_g, &ep_b].map(|values| {
            let low = u32::from(values[subset * 2]);
            let high = u32::from(values[subset * 2 + 1]);
            let value = (low * (64 - weight) + high * weight + 32) >> 6;
            half_to_f32(((value * 31) >> 6) as u16)
        });
    }
    texels
}

/// IEEE 754 binary16, which stable Rust has no type for.
pub(crate) fn half_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from(bits >> 10) & 0x1f;
    let mantissa = u32::from(bits) & 0x3ff;
    let magnitude = match exponent {
        // Subnormal: mantissa * 2^-24.
        0 => {
            #[allow(clippy::cast_precision_loss, reason = "ten bits are exact")]
            let value = mantissa as f32 * (1.0 / 16_777_216.0);
            value.to_bits()
        }
        0x1f => 0x7f80_0000 | (mantissa << 13),
        _ => ((exponent + 112) << 23) | (mantissa << 13),
    };
    f32::from_bits(sign | magnitude)
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "halves are exact in f32")]
mod tests {
    use super::*;

    /// Fields in the order they are stored, as `(value, bits)`.
    fn block(fields: impl IntoIterator<Item = (u32, u32)>) -> [u8; 16] {
        let (mut bits, mut at) = (0_u128, 0);
        for (value, count) in fields {
            bits |= u128::from(value) << at;
            at += count;
        }
        assert!(at <= 128);
        bits.to_le_bytes()
    }

    /// Mode 3: two 10-bit endpoints per channel, stored outright, then indices.
    fn ten_bit(endpoints: [u32; 6]) -> [u8; 16] {
        block(
            [(0x03, 5)]
                .into_iter()
                .chain(endpoints.map(|value| (value, 10))),
        )
    }

    /// The format's own arithmetic for an unsigned value: `x * 31 / 64` as a
    /// half float.
    fn finished(unquantized: u32) -> f32 {
        half_to_f32(u16::try_from(unquantized * 31 / 64).expect("a half"))
    }

    #[test]
    fn an_endpoint_in_the_middle_of_its_range_is_not_the_maximum() {
        // ((512 << 15) + 0x4000) >> 9 = 32800, which displays as about 1.5.
        let middle = decode_bc6h_block(&ten_bit([512; 6]));
        assert_eq!(middle, [[finished(32800); 3]; 16]);
        assert!((middle[0][0] - 1.5146).abs() < 1e-4, "{}", middle[0][0]);
        // Only all ones is the largest half there is.
        let most = decode_bc6h_block(&ten_bit([1023; 6]));
        assert_eq!(most, [[65504.0; 3]; 16]);
        // And one below it follows the formula: ((1022 << 15) + 0x4000) >> 9.
        let below = decode_bc6h_block(&ten_bit([1022; 6]));
        assert_eq!(below, [[finished(65440); 3]; 16]);
    }

    /// Mode 15: a 16-bit endpoint, its four low bits beside a 4-bit delta and
    /// its upper six reversed, then indices.
    fn sixteen_bit(base: u32, delta: u32, indices: [u32; 16]) -> [u8; 16] {
        let mut fields = vec![(0x0f, 5)];
        fields.extend([(base & 0x3ff, 10); 3]);
        for _ in 0..3 {
            fields.push((delta, 4));
            fields.extend((10..16).rev().map(|bit| ((base >> bit) & 1, 1)));
        }
        fields.extend(indices.into_iter().enumerate().map(|(texel, index)| {
            // The first texel's index is one bit shorter.
            (index, if texel == 0 { 3 } else { 4 })
        }));
        block(fields)
    }

    #[test]
    fn sixteen_bit_endpoints_keep_all_their_bits() {
        // 31711 * 31 / 64 is 0x3c00, which is one.
        let mut indices = [15; 16];
        indices[0] = 0;
        let up = decode_bc6h_block(&sixteen_bit(31711, 7, indices));
        assert_eq!(up[0], [1.0; 3]);
        assert_eq!(up[1..], [[finished(31718); 3]; 15]);
        assert!(up[1][0] > 1.0);
        // A delta of -8.
        let down = decode_bc6h_block(&sixteen_bit(31711, 8, indices));
        assert_eq!(down[15], [finished(31703); 3]);
        assert!(down[15][0] < 1.0);
    }

    #[test]
    fn reserved_modes_are_black() {
        for mode in [19, 23, 27, 31] {
            let block = block([(mode, 5), (u32::MAX, 32)]);
            assert_eq!(decode_bc6h_block(&block), [[0.0; 3]; 16], "mode {mode}");
        }
    }

    #[test]
    fn widens_half_floats() {
        for (bits, value) in [
            (0x0000, 0.0),
            (0x3c00, 1.0),
            (0xc000, -2.0),
            (0x3800, 0.5),
            (0x7bff, 65504.0),
            (0x0400, 1.0 / 16384.0),
            (0x0001, 1.0 / 16_777_216.0),
            (0x7c00, f32::INFINITY),
        ] {
            assert_eq!(half_to_f32(bits), value, "{bits:#06x}");
        }
        assert!(half_to_f32(0x7e00).is_nan());
    }
}
