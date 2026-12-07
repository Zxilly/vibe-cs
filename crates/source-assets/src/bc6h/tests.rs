#![allow(clippy::float_cmp, reason = "halves are exact in f32")]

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
