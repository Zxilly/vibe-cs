//! The compiled texture (`.vtex_c`) container: its checked header, extra data
//! and level layout, and the unpacking of stored levels. [`browser`], [`mips`]
//! and [`blocks`] read it for their consumers.
use crate::{Resource, Result, SourceAssetError};

mod blocks;
mod browser;
mod mips;
#[cfg(test)]
mod tests;

pub(crate) use blocks::{
    VtexBlockFormat, VtexBlocks, VtexCubeFormat, read_vtex_cube, read_vtex_lightmap,
    read_vtex_volume,
};
pub use browser::{
    DecodedVtexImage, decode_vtex_to_browser_image, decode_vtex_to_browser_image_with_limits,
};
pub use mips::{VtexEncoding, VtexMaskChain, VtexMaskEncoding, VtexMip, VtexMipChain};
pub(crate) use mips::{decode_vtex_atlas_chain, decode_vtex_mask_chain, decode_vtex_mip_chain};

const EXTRA_ENTRY_LENGTH: usize = 12;
const TEXTURE_HEADER_LENGTH: usize = 40;
const FLAG_CUBE_TEXTURE: u16 = 1 << 4;
const FLAG_VOLUME_TEXTURE: u16 = 1 << 5;
const FLAG_TEXTURE_ARRAY: u16 = 1 << 6;
const FLAG_YCOCG_DXT5: u16 = 1 << 8;
const EXTRA_SPRITE_SHEET: u32 = 2;
const EXTRA_METADATA: u32 = 3;
const EXTRA_COMPRESSED_MIP_SIZE: u32 = 4;
const EXTRA_CUBEMAP_RADIANCE_SH: u32 = 5;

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

/// How the images of a texture are arranged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// One two-dimensional image.
    Flat,
    /// A two-dimensional image, possibly stored as an array of one layer.
    OneLayer,
    /// Slices of a volume, which halve with each level like the other edges.
    Volume,
    /// Six square faces, +X -X +Y -Y +Z -Z, or an array of such cubes.
    Cube,
}

/// The stored formats that are read, numbered as `ValveResourceFormat`'s
/// `VTexFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum VtexFormat {
    Dxt1 = 1,
    Dxt5 = 2,
    I8 = 3,
    Rgba8888 = 4,
    JpegRgba8888 = 15,
    PngRgba8888 = 16,
    JpegDxt5 = 17,
    PngDxt5 = 18,
    Bc6h = 19,
    Bc7 = 20,
    Ati2n = 21,
    Ia88 = 22,
    Ati1n = 27,
    Bgra8888 = 28,
    WebpRgba8888 = 29,
    WebpDxt5 = 30,
}

impl TryFrom<u8> for VtexFormat {
    type Error = SourceAssetError;

    fn try_from(byte: u8) -> Result<Self> {
        Ok(match byte {
            1 => Self::Dxt1,
            2 => Self::Dxt5,
            3 => Self::I8,
            4 => Self::Rgba8888,
            15 => Self::JpegRgba8888,
            16 => Self::PngRgba8888,
            17 => Self::JpegDxt5,
            18 => Self::PngDxt5,
            19 => Self::Bc6h,
            20 => Self::Bc7,
            21 => Self::Ati2n,
            22 => Self::Ia88,
            27 => Self::Ati1n,
            28 => Self::Bgra8888,
            29 => Self::WebpRgba8888,
            30 => Self::WebpDxt5,
            _ => return Err(SourceAssetError::UnsupportedCompiledTextureFormat(byte)),
        })
    }
}

impl VtexFormat {
    /// Bytes of one 4x4 block, `None` for formats that are not block
    /// compressed.
    const fn block_bytes(self) -> Option<usize> {
        match self {
            Self::Dxt1 | Self::Ati1n => Some(8),
            Self::Dxt5 | Self::Bc6h | Self::Bc7 | Self::Ati2n => Some(16),
            _ => None,
        }
    }

    /// An image file the browser decodes itself.
    const fn is_embedded_image(self) -> bool {
        matches!(
            self,
            Self::JpegRgba8888
                | Self::PngRgba8888
                | Self::JpegDxt5
                | Self::PngDxt5
                | Self::WebpRgba8888
                | Self::WebpDxt5
        )
    }

    fn unsupported(self) -> SourceAssetError {
        SourceAssetError::UnsupportedCompiledTextureFormat(self as u8)
    }
}

#[derive(Debug)]
struct TextureMetadata {
    flags: u16,
    /// Linear average colour, as the compiler measured it.
    reflectivity: [f32; 3],
    width: u16,
    height: u16,
    /// One unless the texture is a volume or an array of cubes.
    depth: u16,
    actual_width: u16,
    actual_height: u16,
    format: VtexFormat,
    mip_levels: u8,
    compressed_mips: Option<Vec<usize>>,
    compressed: bool,
    sprite_sheet: bool,
    /// Where an environment map's radiance coefficients start, and how many
    /// floats there are: nine a channel for each cube.
    radiance: Option<(usize, usize)>,
    payload_offset: usize,
}

/// A compiled texture, read from its start only as far as a decoder asks. The
/// payload stores the smallest level first, so the large levels a decoder
/// leaves out are the tail and need not be read at all.
pub(crate) trait TextureBytes {
    /// Length of the whole texture.
    fn total(&self) -> usize;
    /// At least the first `length` bytes; `length` is at most the total.
    fn prefix(&mut self, length: usize) -> Result<&[u8]>;
}

impl<T: AsRef<[u8]> + ?Sized> TextureBytes for &T {
    fn total(&self) -> usize {
        (*self).as_ref().len()
    }

    fn prefix(&mut self, _: usize) -> Result<&[u8]> {
        Ok((*self).as_ref())
    }
}

fn level_size(texture: &TextureMetadata, level: u8) -> (u32, u32) {
    (
        u32::from((texture.width >> level).max(1)),
        u32::from((texture.height >> level).max(1)),
    )
}

/// Images that follow each other in one level: the slices of a volume or the
/// faces of each cube.
fn level_depth(texture: &TextureMetadata, level: u8) -> u32 {
    if texture.flags & FLAG_CUBE_TEXTURE != 0 {
        return 6 * u32::from(texture.depth);
    }
    u32::from((texture.depth >> level).max(1))
}

/// Unpacked bytes of one level, all its slices together.
fn level_bytes(texture: &TextureMetadata, level: u8) -> Result<usize> {
    checked_mul(
        mip_size(texture.format, texture.width, texture.height, level)?,
        level_depth(texture, level) as usize,
        "mip slices",
    )
}

/// The payload of a texture of `total` bytes holds exactly the declared
/// levels, smallest first.
fn validate_payload_length(total: usize, texture: &TextureMetadata) -> Result<()> {
    let payload = levels_end(texture, 0)? - texture.payload_offset;
    if total - texture.payload_offset != payload {
        return Err(invalid_texture(
            texture.payload_offset,
            format!(
                "payload of {} bytes does not match the {payload} bytes of its mip levels",
                total - texture.payload_offset
            ),
        ));
    }
    Ok(())
}

/// Where the levels from `base` down end: the bytes a decoder of those levels
/// reads.
fn levels_end(texture: &TextureMetadata, base: u8) -> Result<usize> {
    (base..texture.mip_levels).try_fold(texture.payload_offset, |end, level| {
        checked_add(end, stored_mip_size(texture, level)?, "mip payload")
    })
}

/// Where the `DATA` block lies, the texture header at its start.
#[derive(Debug, Clone, Copy)]
struct DataBlock {
    offset: usize,
    end: usize,
}

/// The resource of a compiled texture of `shape` and its checked header, read
/// as far as the size the resource declares for them.
fn open_texture(
    source: &mut impl TextureBytes,
    limits: VtexDecodeLimits,
    shape: Shape,
) -> Result<(Resource<'_>, TextureMetadata)> {
    let total = source.total();
    enforce_limit("compiled texture input", total, limits.max_resource_size)?;
    let declared = source
        .prefix(total.min(4))?
        .first_chunk::<4>()
        .map_or(total, |size| {
            usize::try_from(u32::from_le_bytes(*size)).map_or(total, |size| size.min(total))
        });
    let bytes = source.prefix(declared)?;
    // Container faults are reported as texture faults, which callers expect.
    let resource = Resource::parse_with_block_limit(bytes, limits.max_blocks)
        .and_then(|resource| Ok((resource.required(*b"DATA")?, resource)));
    let (data, resource) = resource.map_err(|error| match error {
        SourceAssetError::InvalidResource { offset, message } => invalid_texture(offset, message),
        other => other,
    })?;
    let data = DataBlock {
        offset: data.offset,
        end: data.offset + data.data.len(),
    };
    if data.end != resource.declared_size() {
        return Err(invalid_texture(
            data.end,
            "texture payload does not immediately follow the DATA block",
        ));
    }
    let texture = parse_texture_metadata(bytes, data, limits, shape)?;
    Ok((resource, texture))
}

fn parse_texture_metadata(
    bytes: &[u8],
    data: DataBlock,
    limits: VtexDecodeLimits,
    shape: Shape,
) -> Result<TextureMetadata> {
    require_range_with_end(bytes, data.offset, TEXTURE_HEADER_LENGTH, data.end)?;
    if read_u16(bytes, data.offset)? != 1 {
        return Err(invalid_texture(
            data.offset,
            "unsupported texture metadata version",
        ));
    }
    let flags = read_u16(bytes, data.offset + 2)?;
    let mut reflectivity = [0.0; 3];
    for (channel, value) in reflectivity.iter_mut().enumerate() {
        let stored = f32::from_bits(read_u32(bytes, data.offset + 4 + channel * 4)?);
        // Colour adjustments pivot on it and a black one drops a self
        // illumination mask: a junk value counts as black.
        *value = if stored.is_finite() { stored } else { 0.0 };
    }
    let arrangement = flags & (FLAG_CUBE_TEXTURE | FLAG_VOLUME_TEXTURE | FLAG_TEXTURE_ARRAY);
    let (fits, expected) = match shape {
        Shape::Flat => (
            arrangement == 0,
            "only two-dimensional textures are supported",
        ),
        Shape::OneLayer => (
            arrangement == 0 || arrangement == FLAG_TEXTURE_ARRAY,
            "expected a two-dimensional texture or an array",
        ),
        Shape::Volume => (
            arrangement == FLAG_VOLUME_TEXTURE,
            "expected a volume texture",
        ),
        Shape::Cube => (
            arrangement == FLAG_CUBE_TEXTURE
                || arrangement == FLAG_CUBE_TEXTURE | FLAG_TEXTURE_ARRAY,
            "expected a cube texture",
        ),
    };
    if !fits {
        return Err(invalid_texture(data.offset + 2, expected));
    }
    let width = read_u16(bytes, data.offset + 20)?;
    let height = read_u16(bytes, data.offset + 22)?;
    let depth = read_u16(bytes, data.offset + 24)?;
    let cubes = shape == Shape::Cube && arrangement & FLAG_TEXTURE_ARRAY != 0;
    if shape != Shape::Volume && !(cubes && depth > 0) && depth != 1 {
        return Err(invalid_texture(
            data.offset + 24,
            format!("expected texture depth 1, got {depth}"),
        ));
    }
    let format = read_u8(bytes, data.offset + 26)?;
    let mip_levels = read_u8(bytes, data.offset + 27)?;
    if mip_levels == 0 || mip_levels > limits.max_mip_levels {
        return Err(invalid_texture(
            data.offset + 27,
            format!("invalid mip level count {mip_levels}"),
        ));
    }

    let extra_offset = usize_from_u32(read_u32(bytes, data.offset + 32)?, data.offset + 32)?;
    let extra_count = usize_from_u32(read_u32(bytes, data.offset + 36)?, data.offset + 36)?;
    enforce_limit(
        "compiled texture extra-data entry count",
        extra_count,
        limits.max_extra_entries,
    )?;
    let mut actual_width = width;
    let mut actual_height = height;
    let mut compressed_mips = None;
    let mut compressed = false;
    let mut sprite_sheet = false;
    let mut radiance = None;

    if extra_count > 0 {
        if extra_offset < 8 {
            return Err(invalid_texture(
                data.offset + 32,
                "extra-data relative offset is smaller than its base",
            ));
        }
        let current = checked_add(data.offset, TEXTURE_HEADER_LENGTH, "texture header end")?;
        let table = checked_add(current, extra_offset - 8, "extra-data table offset")?;
        let table_length = checked_mul(extra_count, EXTRA_ENTRY_LENGTH, "extra-data table length")?;
        require_range_with_end(bytes, table, table_length, data.end)?;

        for index in 0..extra_count {
            let entry = checked_add(
                table,
                checked_mul(index, EXTRA_ENTRY_LENGTH, "extra-data entry offset")?,
                "extra-data entry offset",
            )?;
            let kind = read_u32(bytes, entry)?;
            let relative_field = entry + 4;
            let relative = usize_from_u32(read_u32(bytes, relative_field)?, relative_field)?;
            let payload = checked_add(relative_field, relative, "extra-data payload offset")?;
            let size = usize_from_u32(read_u32(bytes, entry + 8)?, entry + 8)?;
            require_range_with_end(bytes, payload, size, data.end)?;

            match kind {
                EXTRA_SPRITE_SHEET => sprite_sheet = true,
                EXTRA_CUBEMAP_RADIANCE_SH => {
                    require_range_with_end(bytes, payload, 8, data.end)?;
                    let relative = usize_from_u32(read_u32(bytes, payload)?, payload)?;
                    let count = usize_from_u32(read_u32(bytes, payload + 4)?, payload + 4)?;
                    let start = checked_add(payload, relative, "radiance coefficient offset")?;
                    let length = checked_mul(count, 4, "radiance coefficients")?;
                    require_range_with_end(bytes, start, length, data.end)?;
                    radiance = Some((start, count));
                }
                EXTRA_METADATA if size >= 6 => {
                    let candidate_width = read_u16(bytes, payload + 2)?;
                    let candidate_height = read_u16(bytes, payload + 4)?;
                    if candidate_width > 0
                        && candidate_height > 0
                        && candidate_width <= width
                        && candidate_height <= height
                    {
                        actual_width = candidate_width;
                        actual_height = candidate_height;
                    }
                }
                EXTRA_COMPRESSED_MIP_SIZE => {
                    if compressed_mips.is_some() {
                        return Err(invalid_texture(entry, "duplicate compressed-mip metadata"));
                    }
                    require_range_with_end(bytes, payload, 12, data.end)?;
                    let compression_flag = read_u32(bytes, payload)?;
                    if compression_flag > 1 {
                        return Err(invalid_texture(
                            payload,
                            format!("invalid compressed-mip flag {compression_flag}"),
                        ));
                    }
                    let sizes_relative =
                        usize_from_u32(read_u32(bytes, payload + 4)?, payload + 4)?;
                    let count = usize_from_u32(read_u32(bytes, payload + 8)?, payload + 8)?;
                    if count != usize::from(mip_levels) {
                        return Err(invalid_texture(
                            payload + 8,
                            format!(
                                "compressed-mip count {count} does not match {mip_levels} levels"
                            ),
                        ));
                    }
                    let sizes_start =
                        checked_add(payload + 4, sizes_relative, "compressed-mip size offset")?;
                    let sizes_length = checked_mul(count, 4, "compressed-mip size table")?;
                    require_range_with_end(bytes, sizes_start, sizes_length, data.end)?;
                    let mut sizes = Vec::with_capacity(count);
                    for mip in 0..count {
                        let offset = sizes_start + mip * 4;
                        let size = read_i32(bytes, offset)?;
                        if size <= 0 {
                            return Err(invalid_texture(
                                offset,
                                format!("invalid compressed mip size {size}"),
                            ));
                        }
                        sizes.push(usize::try_from(size).map_err(|_| {
                            invalid_texture(offset, "compressed mip size is not representable")
                        })?);
                    }
                    compressed = compression_flag == 1;
                    compressed_mips = Some(sizes);
                }
                _ => {}
            }
        }
    }

    Ok(TextureMetadata {
        flags,
        reflectivity,
        width,
        height,
        depth,
        actual_width,
        actual_height,
        format: VtexFormat::try_from(format)?,
        mip_levels,
        compressed_mips,
        compressed,
        sprite_sheet,
        radiance,
        payload_offset: data.end,
    })
}

fn validate_texture_shape(texture: &TextureMetadata, limits: VtexDecodeLimits) -> Result<()> {
    if texture.width == 0 || texture.height == 0 {
        return Err(invalid_texture(
            texture.payload_offset,
            "texture dimensions must be non-zero",
        ));
    }
    if texture.width > limits.max_dimension || texture.height > limits.max_dimension {
        return Err(SourceAssetError::LimitExceeded {
            kind: "compiled texture dimension",
            actual: u64::from(texture.width.max(texture.height)),
            limit: u64::from(limits.max_dimension),
        });
    }
    let pixels = checked_mul(
        usize::from(texture.width),
        usize::from(texture.height),
        "texture pixel count",
    )?;
    enforce_limit("compiled texture pixel count", pixels, limits.max_pixels)?;
    let decoded = checked_mul(pixels, 4, "decoded texture byte count")?;
    enforce_limit(
        "decoded compiled texture",
        decoded,
        limits.max_decoded_bytes,
    )
}

/// Bytes one level occupies in the payload, LZ4 compressed when smaller.
fn stored_mip_size(texture: &TextureMetadata, level: u8) -> Result<usize> {
    let raw_size = level_bytes(texture, level)?;
    Ok(texture
        .compressed_mips
        .as_ref()
        .map_or(raw_size, |sizes| raw_size.min(sizes[usize::from(level)])))
}

/// Unpacks one level. The payload stores the smallest level first.
fn read_mip(bytes: &[u8], texture: &TextureMetadata, level: u8) -> Result<Vec<u8>> {
    let cursor = levels_end(texture, level + 1)?;
    let raw_size = level_bytes(texture, level)?;
    let stored_size = stored_mip_size(texture, level)?;
    let stored = require_range(bytes, cursor, stored_size)?;
    if texture.compressed && stored_size < raw_size {
        let mut output = vec![0_u8; raw_size];
        let written = lz4_flex::block::decompress_into(stored, &mut output)
            .map_err(|error| SourceAssetError::TextureDecompression(error.to_string()))?;
        if written != raw_size {
            return Err(SourceAssetError::TextureDecompression(format!(
                "expected {raw_size} bytes, decoded {written}"
            )));
        }
        Ok(output)
    } else {
        if stored_size < raw_size {
            return Err(invalid_texture(
                cursor,
                "uncompressed mip is shorter than its declared format requires",
            ));
        }
        Ok(stored[..raw_size].to_vec())
    }
}

fn mip_size(format: VtexFormat, width: u16, height: u16, level: u8) -> Result<usize> {
    let width = usize::from((width >> level).max(1));
    let height = usize::from((height >> level).max(1));
    if let Some(bytes) = format.block_bytes() {
        return checked_mul(width.div_ceil(4), height.div_ceil(4), "BC block count")
            .and_then(|blocks| checked_mul(blocks, bytes, "BC mip size"));
    }
    let texel = match format {
        VtexFormat::I8 => 1,
        VtexFormat::Ia88 => 2,
        VtexFormat::Rgba8888 | VtexFormat::Bgra8888 => 4,
        other => return Err(other.unsupported()),
    };
    checked_mul(width, height, "mip pixels")
        .and_then(|pixels| checked_mul(pixels, texel, "mip size"))
}

fn decode_pixels(format: VtexFormat, width: usize, height: usize, bytes: &[u8]) -> Result<Vec<u8>> {
    type Decoder = fn(&[u8], usize, usize, &mut [u32]) -> std::result::Result<(), &'static str>;
    let blocks = |decode: Decoder| {
        let mut decoded = vec![0_u32; checked_mul(width, height, "decoded pixel count")?];
        decode(bytes, width, height, &mut decoded)
            .map_err(|message| SourceAssetError::TextureDecompression(message.to_owned()))?;
        Ok(decoded
            .into_iter()
            .flat_map(|pixel| {
                let bgra = pixel.to_le_bytes();
                [bgra[2], bgra[1], bgra[0], bgra[3]]
            })
            .collect())
    };
    match format {
        VtexFormat::I8 => Ok(bytes
            .iter()
            .flat_map(|value| [*value, *value, *value, 255])
            .collect()),
        VtexFormat::Rgba8888 => Ok(bytes.to_vec()),
        VtexFormat::Ia88 => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
            .collect()),
        VtexFormat::Bgra8888 => Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
            .collect()),
        VtexFormat::Dxt1 => blocks(texture2ddecoder::decode_bc1),
        VtexFormat::Dxt5 => blocks(texture2ddecoder::decode_bc3),
        VtexFormat::Bc7 => blocks(texture2ddecoder::decode_bc7),
        other => Err(other.unsupported()),
    }
}

fn enforce_limit(kind: &'static str, actual: usize, limit: usize) -> Result<()> {
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind,
            actual: u64::try_from(actual).unwrap_or(u64::MAX),
            limit: u64::try_from(limit).unwrap_or(u64::MAX),
        });
    }
    Ok(())
}

fn checked_add(left: usize, right: usize, context: &'static str) -> Result<usize> {
    left.checked_add(right)
        .ok_or(SourceAssetError::ArithmeticOverflow(context))
}

fn checked_mul(left: usize, right: usize, context: &'static str) -> Result<usize> {
    left.checked_mul(right)
        .ok_or(SourceAssetError::ArithmeticOverflow(context))
}

fn require_range(bytes: &[u8], offset: usize, length: usize) -> Result<&[u8]> {
    let end = checked_add(offset, length, "compiled texture range")?;
    bytes
        .get(offset..end)
        .ok_or_else(|| invalid_texture(offset, "range exceeds input"))
}

fn require_range_with_end(
    bytes: &[u8],
    offset: usize,
    length: usize,
    allowed_end: usize,
) -> Result<usize> {
    let end = checked_add(offset, length, "compiled texture range")?;
    if end > allowed_end {
        return Err(invalid_texture(
            offset,
            "range exceeds its containing block",
        ));
    }
    require_range(bytes, offset, length)?;
    Ok(end)
}

fn read_u8(bytes: &[u8], offset: usize) -> Result<u8> {
    require_range(bytes, offset, 1).map(|value| value[0])
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let value = require_range(bytes, offset, 2)?;
    Ok(u16::from_le_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let value = require_range(bytes, offset, 4)?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32> {
    let value = require_range(bytes, offset, 4)?;
    Ok(i32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn usize_from_u32(value: u32, offset: usize) -> Result<usize> {
    usize::try_from(value)
        .map_err(|_| invalid_texture(offset, "32-bit value is not representable on this platform"))
}

fn invalid_texture(offset: usize, message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidCompiledTexture {
        offset,
        message: message.into(),
    }
}
