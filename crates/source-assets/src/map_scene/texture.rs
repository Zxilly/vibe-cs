//! The textures of a scene: their encodings and levels, how decoded textures
//! become them, and the check that every level is whole.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    encode::Writer,
    format::{invalid, view},
};
use crate::{
    Result, SourceAssetError, VtexEncoding, VtexMaskChain, VtexMaskEncoding, VtexMip, VtexMipChain,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Encoding {
    Bc1,
    Bc3,
    Bc7,
    Rgba8,
    /// One linear byte per texel.
    R8,
    /// Two linear bytes per texel, red then green.
    Rg8,
    /// One linear channel in blocks: masks and the sun's lightmap shadows.
    Bc4,
    /// Two linear channels in blocks: masks and lightmap shadows.
    Bc5,
    /// Unsigned HDR; lightmap irradiance only.
    Bc6h,
}

impl Encoding {
    /// Whether a material can name a texture of this encoding as a colour.
    pub(super) const fn is_colour(self) -> bool {
        matches!(self, Self::Bc1 | Self::Bc3 | Self::Bc7 | Self::Rgba8)
    }

    /// Whether a material can name a texture of this encoding as a mask, read
    /// from red.
    pub(super) const fn is_mask(self) -> bool {
        matches!(self, Self::R8 | Self::Rg8 | Self::Bc4 | Self::Bc5)
    }

    /// Bytes of one level, `None` when the count overflows.
    pub(super) fn level_bytes(self, width: u32, height: u32) -> Option<usize> {
        let (width, height) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
        let texel = |bytes: usize| width.checked_mul(height)?.checked_mul(bytes);
        let block = |bytes: usize| {
            width
                .div_ceil(4)
                .checked_mul(height.div_ceil(4))?
                .checked_mul(bytes)
        };
        match self {
            Self::R8 => texel(1),
            Self::Rg8 => texel(2),
            Self::Rgba8 => texel(4),
            Self::Bc1 | Self::Bc4 => block(8),
            Self::Bc3 | Self::Bc5 | Self::Bc7 | Self::Bc6h => block(16),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Texture {
    pub(super) encoding: Encoding,
    /// Largest first, uploaded exactly as listed.
    pub(super) mips: Vec<Mip>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Mip {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) offset: usize,
    pub(super) length: usize,
}

/// What a texture of a blend or water material may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// BC1, BC3, BC7 or RGBA.
    Colour,
    /// Also a mask, which some blend masks are.
    ColourOrMask,
}

/// The decoded textures the materials name, by the names they use.
#[derive(Debug, Default)]
pub(super) struct Textures {
    pub(super) colors: BTreeMap<String, VtexMipChain>,
    /// A tint mask that a batch names but this does not hold is left out.
    pub(super) masks: BTreeMap<String, VtexMaskChain>,
}

impl Writer {
    pub(super) fn texture(&mut self, encoding: Encoding, mips: Vec<VtexMip>) -> Result<usize> {
        let mips = mips
            .into_iter()
            .map(|mip| {
                let length = mip.data.len();
                self.stats.texture_bytes += length;
                Ok(Mip {
                    width: mip.width,
                    height: mip.height,
                    offset: self.view(mip.data)?,
                    length,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.manifest.textures.push(Texture { encoding, mips });
        Ok(self.manifest.textures.len() - 1)
    }

    pub(super) fn color(&mut self, name: &str) -> Result<usize> {
        if let Some(&index) = self.color_indices.get(name) {
            return Ok(index);
        }
        let chain = self
            .source
            .colors
            .remove(name)
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))?;
        let encoding = match chain.encoding {
            VtexEncoding::Bc1 => Encoding::Bc1,
            VtexEncoding::Bc3 => Encoding::Bc3,
            VtexEncoding::Bc7 => Encoding::Bc7,
            VtexEncoding::Rgba8 => Encoding::Rgba8,
        };
        let index = self.texture(encoding, chain.mips)?;
        self.color_indices.insert(name.to_owned(), index);
        Ok(index)
    }

    pub(super) fn mask(&mut self, name: &str) -> Result<Option<usize>> {
        if let Some(&index) = self.mask_indices.get(name) {
            return Ok(Some(index));
        }
        let Some(chain) = self.source.masks.remove(name) else {
            return Ok(None);
        };
        let encoding = match chain.encoding {
            VtexMaskEncoding::Bc4 => Encoding::Bc4,
            VtexMaskEncoding::Bc5 => Encoding::Bc5,
            VtexMaskEncoding::R8 => Encoding::R8,
            VtexMaskEncoding::Rg8 => Encoding::Rg8,
        };
        let index = self.texture(encoding, chain.mips)?;
        self.mask_indices.insert(name.to_owned(), index);
        Ok(Some(index))
    }

    /// A texture that a blend or water material names.
    pub(super) fn named(&mut self, name: &str, slot: Slot) -> Result<usize> {
        let held_as_colour =
            self.color_indices.contains_key(name) || self.source.colors.contains_key(name);
        if slot == Slot::ColourOrMask && !held_as_colour {
            return self
                .mask(name)?
                .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()));
        }
        self.color(name)
    }
}

/// Every texture has levels, each as long as its encoding makes it and inside
/// the binary section.
pub(super) fn check_levels(textures: &[Texture], binary: &[u8]) -> Result<()> {
    for texture in textures {
        if texture.mips.is_empty() {
            return Err(invalid("texture without levels"));
        }
        for mip in &texture.mips {
            // A short or long level would only show as a GL error and a black
            // surface.
            if mip.width == 0
                || mip.height == 0
                || texture.encoding.level_bytes(mip.width, mip.height) != Some(mip.length)
            {
                return Err(invalid("texture level size"));
            }
            view(binary, mip.offset, mip.length)?;
        }
    }
    Ok(())
}

pub(super) fn texture(textures: &[Texture], index: usize) -> Result<&Texture> {
    textures
        .get(index)
        .ok_or_else(|| invalid("texture reference"))
}
