use crate::{Result, SourceAssetError};

use super::{
    DecodedVtexImage, FLAG_YCOCG_DXT5, Shape, TextureMetadata, VtexDecodeLimits,
    header::{
        checked_add, checked_mul, enforce_limit, invalid_texture, parse_resource,
        parse_texture_metadata, read_mip, read_u32, require_range, usize_from_u32,
        validate_texture_shape,
    },
};

pub fn decode_vtex_to_browser_image(bytes: &[u8]) -> Result<DecodedVtexImage> {
    decode_vtex_to_browser_image_with_limits(bytes, VtexDecodeLimits::default())
}

pub fn decode_vtex_to_browser_image_with_limits(
    bytes: &[u8],
    limits: VtexDecodeLimits,
) -> Result<DecodedVtexImage> {
    enforce_limit(
        "compiled texture input",
        bytes.len(),
        limits.max_resource_size,
    )?;
    let data = parse_resource(bytes, limits)?;
    let texture = parse_texture_metadata(bytes, data, limits, Shape::Flat)?;
    validate_texture_shape(&texture, limits)?;

    if matches!(texture.format, 15..=18 | 29 | 30) {
        return decode_embedded_image(bytes, &texture, limits);
    }
    if texture.flags & FLAG_YCOCG_DXT5 != 0 {
        return Err(SourceAssetError::UnsupportedCompiledTextureFormat(
            texture.format,
        ));
    }

    let mip = read_mip(bytes, &texture, 0)?;
    let rgba = decode_pixels(
        texture.format,
        usize::from(texture.width),
        usize::from(texture.height),
        &mip,
    )?;
    let rgba = crop_rgba(
        &rgba,
        usize::from(texture.width),
        usize::from(texture.actual_width),
        usize::from(texture.actual_height),
    )?;
    let png = encode_png(texture.actual_width, texture.actual_height, &rgba, limits)?;
    Ok(DecodedVtexImage {
        width: u32::from(texture.actual_width),
        height: u32::from(texture.actual_height),
        mime_type: "image/png",
        bytes: png,
    })
}

/// BC1 is colour only in these textures, whatever its blocks select.
pub(super) fn decode_material_pixels(
    format: u8,
    width: usize,
    height: usize,
    stored: &[u8],
) -> Result<Vec<u8>> {
    let mut rgba = decode_pixels(format, width, height, stored)?;
    if format == 1 {
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
    }
    Ok(rgba)
}

pub(super) fn decode_pixels(
    format: u8,
    width: usize,
    height: usize,
    bytes: &[u8],
) -> Result<Vec<u8>> {
    let pixels = checked_mul(width, height, "decoded pixel count")?;
    match format {
        3 => Ok(bytes
            .iter()
            .flat_map(|value| [*value, *value, *value, 255])
            .collect()),
        4 => Ok(bytes.to_vec()),
        22 => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
            .collect()),
        28 => Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
            .collect()),
        1 | 2 | 20 | 21 => {
            let mut decoded = vec![0_u32; pixels];
            let result = match format {
                1 => texture2ddecoder::decode_bc1(bytes, width, height, &mut decoded),
                2 => texture2ddecoder::decode_bc3(bytes, width, height, &mut decoded),
                20 => texture2ddecoder::decode_bc7(bytes, width, height, &mut decoded),
                21 => texture2ddecoder::decode_bc5(bytes, width, height, &mut decoded),
                _ => unreachable!(),
            };
            result.map_err(|message| SourceAssetError::TextureDecompression(message.to_owned()))?;
            Ok(decoded
                .into_iter()
                .flat_map(|pixel| {
                    let bgra = pixel.to_le_bytes();
                    [bgra[2], bgra[1], bgra[0], bgra[3]]
                })
                .collect())
        }
        _ => Err(SourceAssetError::UnsupportedCompiledTextureFormat(format)),
    }
}

fn decode_embedded_image(
    bytes: &[u8],
    texture: &TextureMetadata,
    limits: VtexDecodeLimits,
) -> Result<DecodedVtexImage> {
    if texture.mip_levels != 1 || texture.compressed_mips.is_some() {
        return Err(invalid_texture(
            texture.payload_offset,
            "embedded browser images must contain exactly one uncompressed mip",
        ));
    }
    let tail = bytes
        .get(texture.payload_offset..)
        .ok_or_else(|| invalid_texture(texture.payload_offset, "missing texture payload"))?;
    let (mime_type, length) = match texture.format {
        15 | 17 => ("image/jpeg", validated_jpeg_length(tail)?),
        16 | 18 => ("image/png", validated_png_length(tail)?),
        29 | 30 => ("image/webp", validated_webp_length(tail)?),
        _ => {
            return Err(SourceAssetError::UnsupportedCompiledTextureFormat(
                texture.format,
            ));
        }
    };
    enforce_limit(
        "embedded compiled texture image",
        length,
        limits.max_encoded_bytes,
    )?;
    Ok(DecodedVtexImage {
        width: u32::from(texture.actual_width),
        height: u32::from(texture.actual_height),
        mime_type,
        bytes: tail[..length].to_vec(),
    })
}

fn crop_rgba(bytes: &[u8], source_width: usize, width: usize, height: usize) -> Result<Vec<u8>> {
    if width == source_width
        && checked_mul(width, height, "cropped pixel count")?
            .checked_mul(4)
            .is_some_and(|length| length == bytes.len())
    {
        return Ok(bytes.to_vec());
    }
    let row_bytes = checked_mul(width, 4, "cropped row length")?;
    let source_row_bytes = checked_mul(source_width, 4, "source row length")?;
    let output_length = checked_mul(row_bytes, height, "cropped image length")?;
    let mut output = Vec::with_capacity(output_length);
    for row in 0..height {
        let start = checked_mul(row, source_row_bytes, "source row offset")?;
        output.extend_from_slice(require_range(bytes, start, row_bytes)?);
    }
    Ok(output)
}

fn encode_png(width: u16, height: u16, rgba: &[u8], limits: VtexDecodeLimits) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, u32::from(width), u32::from(height));
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| SourceAssetError::PngEncoding(error.to_string()))?;
        writer
            .write_image_data(rgba)
            .map_err(|error| SourceAssetError::PngEncoding(error.to_string()))?;
        writer
            .finish()
            .map_err(|error| SourceAssetError::PngEncoding(error.to_string()))?;
    }
    enforce_limit("encoded radar PNG", output.len(), limits.max_encoded_bytes)?;
    Ok(output)
}

fn validated_png_length(bytes: &[u8]) -> Result<usize> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if !bytes.starts_with(SIGNATURE) {
        return Err(invalid_texture(0, "embedded PNG signature is invalid"));
    }
    let mut offset = SIGNATURE.len();
    for _ in 0..4_096 {
        require_range(bytes, offset, 12)?;
        let length = usize::try_from(u32::from_be_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .map_err(|_| invalid_texture(offset, "invalid PNG chunk length"))?,
        ))
        .map_err(|_| invalid_texture(offset, "PNG chunk length is not representable"))?;
        let chunk_end = checked_add(offset, checked_add(length, 12, "PNG chunk")?, "PNG")?;
        require_range(bytes, offset, chunk_end - offset)?;
        if &bytes[offset + 4..offset + 8] == b"IEND" {
            if length != 0 {
                return Err(invalid_texture(offset, "PNG IEND chunk is not empty"));
            }
            return Ok(chunk_end);
        }
        offset = chunk_end;
    }
    Err(invalid_texture(offset, "PNG contains too many chunks"))
}

fn validated_jpeg_length(bytes: &[u8]) -> Result<usize> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return Err(invalid_texture(0, "embedded JPEG signature is invalid"));
    }
    bytes
        .windows(2)
        .rposition(|window| window == [0xff, 0xd9])
        .map(|offset| offset + 2)
        .ok_or_else(|| invalid_texture(bytes.len(), "embedded JPEG has no end marker"))
}

fn validated_webp_length(bytes: &[u8]) -> Result<usize> {
    require_range(bytes, 0, 12)?;
    if &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err(invalid_texture(0, "embedded WebP signature is invalid"));
    }
    let size = usize_from_u32(read_u32(bytes, 4)?, 4)?;
    let length = checked_add(8, size, "WebP length")?;
    require_range(bytes, 0, length)?;
    Ok(length)
}
