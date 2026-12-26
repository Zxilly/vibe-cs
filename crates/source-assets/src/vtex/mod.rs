use std::ops::Range;

#[cfg(test)]
use crate::Result;

mod archive;
mod browser;
mod header;
mod light;
mod material;
mod repack;

#[cfg(test)]
mod tests;

pub(crate) use archive::{
    VtexSprite, archive_texture_header, read_vtex_archive_level, read_vtex_archive_rgba_level,
    read_vtex_archive_sprite, read_vtex_level, sprite_sheet_extra,
};
pub use browser::{decode_vtex_to_browser_image, decode_vtex_to_browser_image_with_limits};
pub(crate) use light::{
    lightmap_level, read_color_volume, read_rgba_volume, read_vtex_cube, read_vtex_lightmap,
    read_vtex_volume,
};
pub(crate) use material::{
    decode_model_rg, decode_vtex_atlas_chain, decode_vtex_colour_bounded, decode_vtex_linear_chain,
    mask_chain, material_chain, vtex_reflectivity,
};
pub use material::{decode_vtex_mask_chain, decode_vtex_mip_chain};
pub use repack::{repack_vtex, repack_vtex_with_webp};

const EXTRA_ENTRY_LENGTH: usize = 12;
const TEXTURE_HEADER_LENGTH: usize = 40;
const FLAG_CUBE_TEXTURE: u16 = 1 << 4;
const FLAG_VOLUME_TEXTURE: u16 = 1 << 5;
const FLAG_TEXTURE_ARRAY: u16 = 1 << 6;
const FLAG_YCOCG_DXT5: u16 = 1 << 8;
/// `CREATE_LINEAR_API_TEXTURE`: colour stored linear, sampled without sRGB decode.
const FLAG_LINEAR_API_TEXTURE: u16 = 1 << 9;
const EXTRA_SPRITE_SHEET: u32 = 2;
const EXTRA_METADATA: u32 = 3;
const EXTRA_COMPRESSED_MIP_SIZE: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VtexDecodeLimits {
    pub max_resource_size: usize,
    pub max_blocks: usize,
    pub max_extra_entries: usize,
    pub max_mip_levels: u8,
    pub max_dimension: u16,
    pub max_pixels: usize,
    pub max_decoded_bytes: usize,
    pub max_encoded_bytes: usize,
}

impl Default for VtexDecodeLimits {
    fn default() -> Self {
        Self {
            max_resource_size: 256 * 1024 * 1024,
            max_blocks: 64,
            max_extra_entries: 64,
            max_mip_levels: 16,
            max_dimension: 8_192,
            max_pixels: 4_096 * 4_096,
            max_decoded_bytes: 64 * 1024 * 1024,
            max_encoded_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedVtexImage {
    pub width: u32,
    pub height: u32,
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
}

/// How the images of a texture are arranged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// One two-dimensional image.
    Flat,
    /// A two-dimensional image, possibly stored as an array of one layer.
    OneLayer,
    /// Slices of a volume, which halve with each level like the other edges.
    Volume,
    /// Six square faces, +X -X +Y -Y +Z -Z.
    Cube,
}

#[derive(Debug)]
struct TextureMetadata {
    flags: u16,
    /// Linear average colour, as the compiler measured it.
    reflectivity: [f32; 3],
    width: u16,
    height: u16,
    /// One unless the texture is a volume.
    depth: u16,
    actual_width: u16,
    actual_height: u16,
    format: u8,
    mip_levels: u8,
    compressed_mips: Option<Vec<usize>>,
    compression: MipCompression,
    sprite_sheet: Option<Range<usize>>,
    motion_vector_distance: i16,
    payload_offset: usize,
}

/// How the compiler packed the levels that are stored smaller than raw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MipCompression {
    None,
    Lz4,
    Zstd,
    WebP,
}

#[derive(Debug, Clone, Copy)]
struct DataBlock {
    offset: usize,
    end: usize,
}

/// Pixel layout of the levels of a [`VtexMipChain`]. Whether colour is sRGB
/// encoded is not stored in the texture: it follows from the material
/// parameter that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtexEncoding {
    /// Two independent linear channels in 4x4 RGTC blocks.
    Bc5,
    /// 4x4 blocks of 8 bytes, RGB without alpha (`RGB_S3TC_DXT1`).
    Bc1,
    /// 4x4 blocks of 16 bytes.
    Bc3,
    /// 4x4 blocks of 16 bytes.
    Bc7,
    /// Four bytes per pixel, row major.
    Rgba8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VtexMip {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Stored levels of a texture from a chosen size downwards.
#[derive(Debug, Clone, PartialEq)]
pub struct VtexMipChain {
    pub encoding: VtexEncoding,
    /// Largest first, each half the size of the one before. Compiled chains
    /// usually stop at 4x4, so a renderer must not sample beyond the last.
    pub mips: Vec<VtexMip>,
    /// The linear average colour of the texture, which material colour
    /// adjustments pivot on.
    pub reflectivity: [f32; 3],
    /// The compiler flagged the colour as linear (`CREATE_LINEAR_API_TEXTURE`),
    /// so it must be sampled without an sRGB decode.
    pub linear: bool,
}

#[cfg(test)]
impl VtexMipChain {
    /// Pixels of one level, to inspect what compressed blocks hold.
    pub(crate) fn rgba8(&self, level: usize) -> Result<Vec<u8>> {
        let mip = self
            .mips
            .get(level)
            .ok_or_else(|| header::invalid_texture(0, format!("there is no mip level {level}")))?;
        let format = match self.encoding {
            VtexEncoding::Bc1 => 1,
            VtexEncoding::Bc5 => 21,
            VtexEncoding::Bc3 => 2,
            VtexEncoding::Bc7 => 20,
            VtexEncoding::Rgba8 => return Ok(mip.data.clone()),
        };
        browser::decode_material_pixels(format, mip.width as usize, mip.height as usize, &mip.data)
    }
}

/// The sampler semantics determine which compiler conversions are meaningful.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextureUse {
    Colour,
    Atlas,
    /// The authored RG hemi-octahedral normal and its linear B roughness, kept
    /// so the GPU filters the encoded channels before decoding the normal.
    NormalRoughness,
    LinearData,
}

/// Block formats of the textures the world's light baker writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VtexBlockFormat {
    /// Unsigned HDR colour, 16 bytes a block.
    Bc6h,
    Bc7,
    /// One channel, 8 bytes a block.
    Bc4,
    /// Two channels: a `Bc4` block for each.
    Bc5,
}

/// One stored level of a baked light texture, its blocks as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VtexBlocks {
    pub(crate) format: VtexBlockFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Slices that follow each other in `data`.
    pub(crate) depth: u32,
    pub(crate) data: Vec<u8>,
}

/// The levels of a sky cube, their blocks as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VtexCube {
    /// Face edge of the first level.
    pub(crate) size: u32,
    /// Largest first; each holds its six unsigned BC6H faces, +X -X +Y -Y +Z
    /// -Z.
    pub(crate) levels: Vec<Vec<u8>>,
}

/// One stored level of a two-dimensional texture, its texels as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VtexLevel {
    /// The compiled format code, such as 20 for BC7 or 10 for RGBA16F.
    pub(crate) format: u8,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data: Vec<u8>,
}
