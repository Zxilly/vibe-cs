//! Procedural engraved-metal texture for weapon name tags (`weaponNametag` text).
//!
//! Text is normalised to printable upper-case ASCII, rasterised with an 8x8-cell 5x7 bitmap
//! font, and bound as the albedo of the `nametag_default` plate material.

use super::types::{NativeSkinnedModel, NativeWeaponLabel};
use crate::{Encoding, NativeMip, NativeTexture};

/// Longest engraved name; CS2 limits name tags to 20 visible characters.
pub const NAMETAG_MAX_CHARS: usize = 24;
/// Engraved texture size in texels.
pub const NAMETAG_TEXTURE_SIZE: (u32, u32) = (512, 64);
const CELL: u32 = 8;
const SCALE: u32 = 2;

/// Normalised, fixed-capacity name tag text usable inside `Copy` cache keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NametagText {
    len: usize,
    bytes: [u8; NAMETAG_MAX_CHARS],
}

impl NametagText {
    /// Upper-cases ASCII, replaces unsupported characters with `?`, trims, and truncates.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let mut bytes = [b' '; NAMETAG_MAX_CHARS];
        let mut len = 0;
        for ch in text.trim().chars().take(NAMETAG_MAX_CHARS) {
            bytes[len] = match ch {
                ' '..='~' => u8::try_from(ch.to_ascii_uppercase()).unwrap_or(b'?'),
                _ => b'?',
            };
            len += 1;
        }
        Self { len, bytes }
    }

    /// Normalised text as engraved.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or_default()
    }
}

/// Binds the engraved `text` texture to every name tag plate material; returns whether any
/// plate was found.
pub(super) fn engrave_nametag(model: &mut NativeSkinnedModel, text: &NametagText) -> bool {
    let plates: Vec<usize> = model
        .materials
        .iter()
        .enumerate()
        .filter(|(_, mat)| mat.label == Some(NativeWeaponLabel::NameTag))
        .map(|(index, _)| index)
        .collect();
    if plates.is_empty() {
        return false;
    }
    let texture = model.textures.len();
    model.textures.push(rasterize_nametag(text));
    for plate in plates {
        model.materials[plate].albedo = Some(texture);
    }
    true
}

/// Rasterises `text` into an RGBA8 brushed-metal plate with bevelled engraved glyphs.
#[must_use]
pub fn rasterize_nametag(text: &NametagText) -> NativeTexture {
    let (width, height) = NAMETAG_TEXTURE_SIZE;
    let mask = glyph_mask(text);
    let engraved = |x: u32, y: u32| mask[(y * width + x) as usize];
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let grain = y.wrapping_mul(2_654_435_761) >> 28;
        for x in 0..width {
            let fleck = (x ^ y.wrapping_mul(31)).wrapping_mul(747_796_405) >> 30;
            let base = 142 + u8::try_from(grain + fleck).unwrap_or(0);
            let upper_left = x > 0 && y > 0 && engraved(x - 1, y - 1);
            let value = match (engraved(x, y), upper_left) {
                (true, false) => 34,
                (true, true) => 62,
                (false, true) => 208,
                (false, false) => base,
            };
            data.extend_from_slice(&[value, value, value.saturating_add(4), 255]);
        }
    }
    NativeTexture {
        linear: false,
        encoding: Encoding::Rgba8,
        mips: vec![NativeMip {
            width,
            height,
            data,
        }],
    }
}

fn glyph_mask(text: &NametagText) -> Vec<bool> {
    let (width, height) = NAMETAG_TEXTURE_SIZE;
    let mut mask = vec![false; (width * height) as usize];
    let chars = text.as_str().as_bytes();
    let advance = CELL * SCALE;
    let count = u32::try_from(chars.len()).unwrap_or(0);
    let origin_x = (width - advance * count) / 2;
    let origin_y = (height - advance) / 2;
    for (slot, &ch) in (0u32..).zip(chars) {
        let cell_x = origin_x + slot * advance + SCALE;
        for (row, bits) in (0u32..).zip(glyph(ch)) {
            for col in 0..5u32 {
                if bits & (0x10u8 >> col) == 0 {
                    continue;
                }
                for dy in 0..SCALE {
                    for dx in 0..SCALE {
                        let x = cell_x + col * SCALE + dx;
                        let y = origin_y + row * SCALE + dy;
                        mask[(y * width + x) as usize] = true;
                    }
                }
            }
        }
    }
    mask
}

/// 5x7 glyph rows (bit 4 = leftmost column); unsupported characters render as a hollow box.
fn glyph(ch: u8) -> [u8; 7] {
    match ch {
        b' ' => [0; 7],
        b'0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        b'1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        b'3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        b'4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        b'5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        b'6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        b'7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        b'8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        b'9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        b'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        b'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        b'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        b'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        b'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        b'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        b'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        b'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        b'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        b'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        b'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        b'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        b'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        b'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        b'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        b'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        b'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        b'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        b'Y' => [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        b'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        b'-' => [0, 0, 0, 0x1F, 0, 0, 0],
        b'.' => [0, 0, 0, 0, 0, 0x0C, 0x0C],
        b'!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0, 0x04],
        b'?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0, 0x04],
        b'_' => [0, 0, 0, 0, 0, 0, 0x1F],
        b'\'' => [0x04, 0x04, 0x08, 0, 0, 0, 0],
        b'#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        b':' => [0, 0x0C, 0x0C, 0, 0x0C, 0x0C, 0],
        b'*' => [0, 0x04, 0x15, 0x0E, 0x15, 0x04, 0],
        b'+' => [0, 0x04, 0x04, 0x1F, 0x04, 0x04, 0],
        b'/' => [0, 0x01, 0x02, 0x04, 0x08, 0x10, 0],
        b'&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        b'(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        b')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texel(texture: &NativeTexture, x: u32, y: u32) -> u8 {
        let mip = &texture.mips[0];
        mip.data[((y * mip.width + x) * 4) as usize]
    }

    #[test]
    fn nametag_text_normalises_and_truncates() {
        assert_eq!(
            NametagText::new("  Ace_Of_Spades  ").as_str(),
            "ACE_OF_SPADES"
        );
        assert_eq!(NametagText::new("caf\u{e9}").as_str(), "CAF?");
        let long = NametagText::new(&"x".repeat(40));
        assert_eq!(long.as_str().len(), NAMETAG_MAX_CHARS);
        assert_eq!(NametagText::new("abc"), NametagText::new("ABC"));
    }

    #[test]
    fn nametag_raster_engraves_centered_glyphs() {
        let text = NametagText::new("I");
        let texture = rasterize_nametag(&text);
        let (width, height) = NAMETAG_TEXTURE_SIZE;
        assert!(matches!(texture.encoding, Encoding::Rgba8));
        assert_eq!(texture.mips[0].data.len(), (width * height * 4) as usize);
        // "I" top bar starts at column 1 of the centred cell; its stem is column 2.
        let cell_x = (width - CELL * SCALE) / 2 + SCALE;
        let top = (height - CELL * SCALE) / 2;
        let stem = texel(&texture, cell_x + 2 * SCALE, top + 3 * SCALE);
        let blank = texel(&texture, 4, 4);
        assert!(stem < 70, "engraved stem should be dark, got {stem}");
        assert!(blank > 120, "plate should be brushed metal, got {blank}");
        // Bevel highlight just below-right of the bottom bar.
        let rim = texel(&texture, cell_x + 4 * SCALE, top + 7 * SCALE);
        assert!(rim > 200, "engraving rim should catch light, got {rim}");
    }

    #[test]
    fn nametag_raster_differs_per_text() {
        let a = rasterize_nametag(&NametagText::new("ALPHA"));
        let b = rasterize_nametag(&NametagText::new("BRAVO"));
        let empty = rasterize_nametag(&NametagText::new(""));
        assert_ne!(a.mips[0].data, b.mips[0].data);
        assert!(
            empty.mips[0]
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[0] > 120)
        );
    }
}
