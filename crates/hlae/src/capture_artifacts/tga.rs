use std::{fs, io::Read as _, path::Path};

use super::{HLAE_TGA_HEADER_BYTES, HLAE_TGA_MAX_DECODED_BYTES, HlaeCaptureArtifactError, invalid};

/// Decodes one validated HLAE TGA frame into tightly packed top-down BGRA.
///
/// # Errors
///
/// Returns an error when the file is not the expected uncompressed HLAE TGA
/// shape, has changed since inspection, or cannot be read.
pub fn decode_hlae_tga_bgra(
    frame: &Path,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, HlaeCaptureArtifactError> {
    let bytes = fs::read(frame)?;
    let header = validate_tga_bytes(&bytes, width, height)?;
    let source = &bytes[HLAE_TGA_HEADER_BYTES..];
    if header.top_down && header.bytes_per_pixel == 4 {
        return Ok(source.to_vec());
    }
    let source_stride = header
        .width
        .checked_mul(header.bytes_per_pixel)
        .ok_or_else(|| HlaeCaptureArtifactError::Invalid("TGA row size overflow".into()))?;
    let output_len = header
        .width
        .checked_mul(header.height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| HlaeCaptureArtifactError::Invalid("TGA output size overflow".into()))?;
    let mut output = vec![0_u8; output_len];
    for output_y in 0..header.height {
        let source_y = if header.top_down {
            output_y
        } else {
            header.height - output_y - 1
        };
        let source_row = &source[source_y * source_stride..(source_y + 1) * source_stride];
        let output_start = output_y * header.width * 4;
        let output_row = &mut output[output_start..output_start + header.width * 4];
        if header.bytes_per_pixel == 4 {
            output_row.copy_from_slice(source_row);
            continue;
        }
        for (source_pixel, output_pixel) in source_row
            .as_chunks::<3>()
            .0
            .iter()
            .zip(output_row.as_chunks_mut::<4>().0.iter_mut())
        {
            output_pixel[..3].copy_from_slice(source_pixel);
            output_pixel[3] = u8::MAX;
        }
    }
    Ok(output)
}

#[derive(Debug, Clone, Copy)]
struct TgaHeader {
    width: usize,
    height: usize,
    bytes_per_pixel: usize,
    top_down: bool,
}

pub(super) fn validate_tga_file(
    path: &Path,
    width: u32,
    height: u32,
) -> Result<(), HlaeCaptureArtifactError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return invalid("HLAE frame must be a regular non-link file");
    }
    let mut file = fs::File::open(path)?;
    let file_bytes = usize::try_from(file.metadata()?.len())
        .map_err(|_| HlaeCaptureArtifactError::Invalid("TGA file length is unsupported".into()))?;
    let mut header_bytes = [0_u8; HLAE_TGA_HEADER_BYTES];
    file.read_exact(&mut header_bytes)?;
    let header = parse_tga_header(&header_bytes, width, height)?;
    if expected_tga_file_bytes(header)? != file_bytes {
        return invalid("HLAE TGA byte length does not match its dimensions");
    }
    Ok(())
}

fn validate_tga_bytes(
    bytes: &[u8],
    width: u32,
    height: u32,
) -> Result<TgaHeader, HlaeCaptureArtifactError> {
    let header = parse_tga_header(bytes, width, height)?;
    if expected_tga_file_bytes(header)? != bytes.len() {
        return invalid("HLAE TGA byte length does not match its dimensions");
    }
    Ok(header)
}

fn parse_tga_header(
    bytes: &[u8],
    width: u32,
    height: u32,
) -> Result<TgaHeader, HlaeCaptureArtifactError> {
    if bytes.len() < HLAE_TGA_HEADER_BYTES {
        return invalid("HLAE frame has a truncated TGA header");
    }
    let actual_width = usize::from(u16::from_le_bytes([bytes[12], bytes[13]]));
    let actual_height = usize::from(u16::from_le_bytes([bytes[14], bytes[15]]));
    let (bytes_per_pixel, expected_attribute_bits) = match bytes[16] {
        24 => (3, 0),
        32 => (4, 8),
        other => return invalid(format!("unsupported HLAE TGA bit depth: {other}")),
    };
    if bytes[0] != 0
        || bytes[1] != 0
        || bytes[2] != 2
        || bytes[3..12] != [0; 9]
        || bytes[17] & 0b0001_0000 != 0
        || bytes[17] & 0b0000_1111 != expected_attribute_bits
        || actual_width != usize::try_from(width).unwrap_or(usize::MAX)
        || actual_height != usize::try_from(height).unwrap_or(usize::MAX)
    {
        return invalid("HLAE frame is not the expected uncompressed true-color TGA");
    }
    Ok(TgaHeader {
        width: actual_width,
        height: actual_height,
        bytes_per_pixel,
        top_down: bytes[17] & 0b0010_0000 != 0,
    })
}

fn expected_tga_file_bytes(header: TgaHeader) -> Result<usize, HlaeCaptureArtifactError> {
    let pixel_bytes = header
        .width
        .checked_mul(header.height)
        .and_then(|pixels| pixels.checked_mul(header.bytes_per_pixel))
        .ok_or_else(|| HlaeCaptureArtifactError::Invalid("TGA byte size overflow".into()))?;
    if pixel_bytes > HLAE_TGA_MAX_DECODED_BYTES {
        return invalid("HLAE TGA decoded size exceeds the resource limit");
    }
    HLAE_TGA_HEADER_BYTES
        .checked_add(pixel_bytes)
        .ok_or_else(|| HlaeCaptureArtifactError::Invalid("TGA file size overflow".into()))
}
