use std::borrow::Cow;
use std::ops::Range;

use crate::{Resource, Result, SourceAssetError};

use super::{
    DataBlock, EXTRA_COMPRESSED_MIP_SIZE, EXTRA_ENTRY_LENGTH, EXTRA_METADATA, EXTRA_SPRITE_SHEET,
    FLAG_CUBE_TEXTURE, FLAG_TEXTURE_ARRAY, FLAG_VOLUME_TEXTURE, MipCompression, Shape,
    TEXTURE_HEADER_LENGTH, TextureMetadata, VtexDecodeLimits,
};

pub(super) fn parse_resource(bytes: &[u8], limits: VtexDecodeLimits) -> Result<DataBlock> {
    // Container faults are reported as texture faults, which callers expect.
    let resource = Resource::parse_with_block_limit(bytes, limits.max_blocks)
        .and_then(|resource| Ok((resource.required(*b"DATA")?, resource.declared_size())));
    let (data, declared_size) = resource.map_err(|error| match error {
        SourceAssetError::InvalidResource { offset, message } => invalid_texture(offset, message),
        other => other,
    })?;
    let data = DataBlock {
        offset: data.offset,
        end: data.offset + data.data.len(),
    };
    if data.end != declared_size {
        return Err(invalid_texture(
            data.end,
            "texture payload does not immediately follow the DATA block",
        ));
    }
    Ok(data)
}

pub(super) fn parse_texture_metadata(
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
        // Only colour adjustments read it, so a junk value just pivots on black.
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
        Shape::Cube => (arrangement == FLAG_CUBE_TEXTURE, "expected a cube texture"),
    };
    if !fits {
        return Err(invalid_texture(data.offset + 2, expected));
    }
    let width = read_u16(bytes, data.offset + 20)?;
    let height = read_u16(bytes, data.offset + 22)?;
    let depth = read_u16(bytes, data.offset + 24)?;
    if shape != Shape::Volume && depth != 1 {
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
    let mut compression = MipCompression::None;
    let mut sprite_sheet = None;
    let mut motion_vector_distance = 0;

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
                EXTRA_SPRITE_SHEET => {
                    if sprite_sheet.replace(payload..payload + size).is_some() {
                        return Err(invalid_texture(entry, "duplicate sprite sheet"));
                    }
                }
                EXTRA_METADATA if size >= 6 => {
                    let candidate_width = read_u16(bytes, payload + 2)?;
                    let candidate_height = read_u16(bytes, payload + 4)?;
                    if size >= 8 {
                        // MotionVecMax is signed, even when the display rect describes
                        // a larger source image than the compiled texture.
                        motion_vector_distance = read_u16(bytes, payload + 6)?.cast_signed();
                    }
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
                    if compression_flag > 3 {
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
                    compression = match compression_flag {
                        1 => MipCompression::Lz4,
                        2 => MipCompression::Zstd,
                        3 => MipCompression::WebP,
                        _ => MipCompression::None,
                    };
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
        format,
        mip_levels,
        compressed_mips,
        compression,
        sprite_sheet,
        motion_vector_distance,
        payload_offset: data.end,
    })
}

pub(super) fn validate_texture_shape(
    texture: &TextureMetadata,
    limits: VtexDecodeLimits,
) -> Result<()> {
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

pub(super) fn level_size(texture: &TextureMetadata, level: u8) -> (u32, u32) {
    (
        u32::from((texture.width >> level).max(1)),
        u32::from((texture.height >> level).max(1)),
    )
}

/// Images that follow each other in one level: the slices of a volume or the
/// faces of a cube.
pub(super) fn level_depth(texture: &TextureMetadata, level: u8) -> u32 {
    if texture.flags & FLAG_CUBE_TEXTURE != 0 {
        return 6;
    }
    u32::from((texture.depth >> level).max(1))
}

/// Unpacked bytes of one level, all its slices together.
pub(super) fn level_bytes(texture: &TextureMetadata, level: u8) -> Result<usize> {
    checked_mul(
        mip_size(texture.format, texture.width, texture.height, level)?,
        level_depth(texture, level) as usize,
        "mip slices",
    )
}

/// The payload holds exactly the declared levels, smallest first.
pub(super) fn validate_payload_length(length: usize, texture: &TextureMetadata) -> Result<()> {
    let mut payload = 0;
    for level in 0..texture.mip_levels {
        payload = checked_add(payload, stored_mip_size(texture, level)?, "mip payload")?;
    }
    let actual = length
        .checked_sub(texture.payload_offset)
        .ok_or_else(|| invalid_texture(texture.payload_offset, "texture payload exceeds input"))?;
    if actual != payload {
        return Err(invalid_texture(
            texture.payload_offset,
            format!(
                "payload of {actual} bytes does not match the {payload} bytes of its mip levels"
            ),
        ));
    }
    Ok(())
}

/// Bytes one level occupies in the payload, LZ4 or ZSTD compressed when smaller.
fn stored_mip_size(texture: &TextureMetadata, level: u8) -> Result<usize> {
    let raw_size = level_bytes(texture, level)?;
    Ok(texture
        .compressed_mips
        .as_ref()
        .map_or(raw_size, |sizes| raw_size.min(sizes[usize::from(level)])))
}

/// Unpacks one level. The payload stores the smallest level first.
pub(super) fn read_mip<'a>(
    bytes: &'a [u8],
    texture: &TextureMetadata,
    level: u8,
) -> Result<Cow<'a, [u8]>> {
    let range = mip_range(texture, level)?;
    let stored = require_range(bytes, range.start, range.len())?;
    unpack_mip(Cow::Borrowed(stored), texture, level, range.start)
}

pub(super) fn mip_range(texture: &TextureMetadata, level: u8) -> Result<Range<usize>> {
    let mut cursor = texture.payload_offset;
    for smaller in (level + 1..texture.mip_levels).rev() {
        let stored_size = stored_mip_size(texture, smaller)?;
        cursor = checked_add(cursor, stored_size, "mip payload offset")?;
    }
    let end = checked_add(cursor, stored_mip_size(texture, level)?, "mip payload end")?;
    Ok(cursor..end)
}

pub(super) fn unpack_mip<'a>(
    stored: Cow<'a, [u8]>,
    texture: &TextureMetadata,
    level: u8,
    cursor: usize,
) -> Result<Cow<'a, [u8]>> {
    let raw_size = level_bytes(texture, level)?;
    let stored_size = stored.len();
    if texture.compression != MipCompression::None && stored_size < raw_size {
        let decompression = |error: String| SourceAssetError::TextureDecompression(error);
        let output = match texture.compression {
            MipCompression::WebP => {
                let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(&*stored))
                    .map_err(|error| decompression(error.to_string()))?;
                let (width, height) = decoder.dimensions();
                let (expected_w, expected_h) = level_size(texture, level);
                if width != expected_w || height != expected_h {
                    return Err(decompression(format!(
                        "webp dimensions {width}x{height} do not match {expected_w}x{expected_h}"
                    )));
                }
                if decoder.has_alpha() {
                    let mut out = vec![0_u8; raw_size];
                    decoder
                        .read_image(&mut out)
                        .map_err(|error| decompression(error.to_string()))?;
                    out
                } else {
                    let rgb_len = checked_mul(
                        checked_mul(width as usize, height as usize, "webp pixels")?,
                        3,
                        "webp rgb bytes",
                    )?;
                    let mut rgb = vec![0_u8; rgb_len];
                    decoder
                        .read_image(&mut rgb)
                        .map_err(|error| decompression(error.to_string()))?;
                    let mut rgba = Vec::with_capacity(raw_size);
                    for &[r, g, b] in rgb.as_chunks::<3>().0 {
                        rgba.extend_from_slice(&[r, g, b, 255]);
                    }
                    rgba
                }
            }
            MipCompression::Zstd => zstd::bulk::decompress(&stored, raw_size)
                .map_err(|error| decompression(error.to_string()))?,
            MipCompression::Lz4 => {
                let mut output = vec![0_u8; raw_size];
                let written = lz4_flex::block::decompress_into(&stored, &mut output)
                    .map_err(|error| decompression(error.to_string()))?;
                output.truncate(written);
                output
            }
            MipCompression::None => unreachable!(),
        };
        if output.len() != raw_size {
            return Err(decompression(format!(
                "expected {raw_size} bytes, decoded {}",
                output.len()
            )));
        }
        Ok(Cow::Owned(output))
    } else {
        if stored_size < raw_size {
            return Err(invalid_texture(
                cursor,
                "uncompressed mip is shorter than its declared format requires",
            ));
        }
        Ok(match stored {
            Cow::Borrowed(bytes) => Cow::Borrowed(&bytes[..raw_size]),
            Cow::Owned(mut bytes) => {
                bytes.truncate(raw_size);
                Cow::Owned(bytes)
            }
        })
    }
}

fn mip_size(format: u8, width: u16, height: u16, level: u8) -> Result<usize> {
    let width = usize::from((width >> level).max(1));
    let height = usize::from((height >> level).max(1));
    match format {
        1 | 27 => checked_mul(width.div_ceil(4), height.div_ceil(4), "BC block count")
            .and_then(|blocks| checked_mul(blocks, 8, "BC mip size")),
        2 | 19..=21 => checked_mul(width.div_ceil(4), height.div_ceil(4), "BC block count")
            .and_then(|blocks| checked_mul(blocks, 16, "BC mip size")),
        3 | 33 => checked_mul(width, height, "I8 or R8_UNORM mip size"),
        4 | 28 => checked_mul(width, height, "RGBA mip pixels")
            .and_then(|pixels| checked_mul(pixels, 4, "RGBA mip size")),
        10 => checked_mul(width, height, "RGBA16F mip pixels")
            .and_then(|pixels| checked_mul(pixels, 8, "RGBA16F mip size")),
        22 => checked_mul(width, height, "IA88 mip pixels")
            .and_then(|pixels| checked_mul(pixels, 2, "IA88 mip size")),
        _ => Err(SourceAssetError::UnsupportedCompiledTextureFormat(format)),
    }
}

pub(super) fn enforce_limit(kind: &'static str, actual: usize, limit: usize) -> Result<()> {
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind,
            actual: u64::try_from(actual).unwrap_or(u64::MAX),
            limit: u64::try_from(limit).unwrap_or(u64::MAX),
        });
    }
    Ok(())
}

pub(super) fn checked_add(left: usize, right: usize, context: &'static str) -> Result<usize> {
    left.checked_add(right)
        .ok_or(SourceAssetError::ArithmeticOverflow(context))
}

pub(super) fn checked_mul(left: usize, right: usize, context: &'static str) -> Result<usize> {
    left.checked_mul(right)
        .ok_or(SourceAssetError::ArithmeticOverflow(context))
}

pub(super) fn require_range(bytes: &[u8], offset: usize, length: usize) -> Result<&[u8]> {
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

pub(super) fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let value = require_range(bytes, offset, 4)?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32> {
    let value = require_range(bytes, offset, 4)?;
    Ok(i32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

pub(super) fn usize_from_u32(value: u32, offset: usize) -> Result<usize> {
    usize::try_from(value)
        .map_err(|_| invalid_texture(offset, "32-bit value is not representable on this platform"))
}

pub(super) fn invalid_texture(offset: usize, message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidCompiledTexture {
        offset,
        message: message.into(),
    }
}
