use std::{fs, io::Read as _, path::Path};

use super::{HLAE_TGA_HEADER_BYTES, HLAE_TGA_MAX_DECODED_BYTES, HlaeCaptureArtifactError, invalid};

const TOP_DOWN: u8 = 1 << 5;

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
    let (mut file, header) = open_tga(frame, width, height)?;
    let mut source = vec![0; header.source_bytes()];
    file.read_exact(&mut source)?;
    if header.top_down && header.bytes_per_pixel == 4 {
        return Ok(source);
    }
    let source_stride = header.width * header.bytes_per_pixel;
    let mut output = vec![0; header.width * header.height * 4];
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

impl TgaHeader {
    fn source_bytes(self) -> usize {
        self.width * self.height * self.bytes_per_pixel
    }
}

pub(super) fn validate_tga_file(
    path: &Path,
    width: u32,
    height: u32,
) -> Result<(), HlaeCaptureArtifactError> {
    open_tga(path, width, height).map(drop)
}

fn open_tga(
    path: &Path,
    width: u32,
    height: u32,
) -> Result<(fs::File, TgaHeader), HlaeCaptureArtifactError> {
    let metadata = fs::symlink_metadata(path)?;
    if super::snapshot::is_link(&metadata) || !metadata.is_file() {
        return invalid("HLAE frame must be a regular non-link file");
    }
    let mut file = fs::File::open(path)?;
    let file_bytes = usize::try_from(file.metadata()?.len())
        .map_err(|_| HlaeCaptureArtifactError::Invalid("TGA file length is unsupported".into()))?;
    let mut header_bytes = [0_u8; HLAE_TGA_HEADER_BYTES];
    file.read_exact(&mut header_bytes)?;
    let header = parse_tga_header(&header_bytes, width, height)?;
    if HLAE_TGA_HEADER_BYTES + header.source_bytes() != file_bytes {
        return invalid("HLAE TGA byte length does not match its dimensions");
    }
    Ok((file, header))
}

fn parse_tga_header(
    bytes: &[u8; HLAE_TGA_HEADER_BYTES],
    width: u32,
    height: u32,
) -> Result<TgaHeader, HlaeCaptureArtifactError> {
    let actual_width = u16::from_le_bytes([bytes[12], bytes[13]]);
    let actual_height = u16::from_le_bytes([bytes[14], bytes[15]]);
    let (bytes_per_pixel, expected_attribute_bits) = match bytes[16] {
        24 => (3, 0),
        32 => (4, 8),
        other => return invalid(format!("unsupported HLAE TGA bit depth: {other}")),
    };
    if bytes[0] != 0
        || bytes[1] != 0
        || bytes[2] != 2
        || bytes[3..12] != [0; 9]
        || bytes[17] & !TOP_DOWN != expected_attribute_bits
        || width == 0
        || height == 0
        || u32::from(actual_width) != width
        || u32::from(actual_height) != height
    {
        return invalid("HLAE frame is not the expected uncompressed true-color TGA");
    }
    // HLAE writes packed BGR or BGRA. Both expand to four bytes per pixel.
    if usize::from(actual_width) * usize::from(actual_height) > HLAE_TGA_MAX_DECODED_BYTES / 4 {
        return invalid("HLAE TGA decoded size exceeds the resource limit");
    }
    Ok(TgaHeader {
        width: usize::from(actual_width),
        height: usize::from(actual_height),
        bytes_per_pixel,
        top_down: bytes[17] & TOP_DOWN != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgr_header(width: u16, height: u16) -> [u8; 18] {
        let mut header = [0; 18];
        header[2] = 2;
        header[12..14].copy_from_slice(&width.to_le_bytes());
        header[14..16].copy_from_slice(&height.to_le_bytes());
        header[16] = 24;
        header
    }

    #[test]
    fn limits_bgr_frames_by_their_expanded_bgra_size() {
        // 8192² pixels need exactly 256 MiB as BGRA and only 192 MiB as BGR.
        let size = |height: u16| {
            parse_tga_header(&bgr_header(8192, height), 8192, u32::from(height))
                .map(TgaHeader::source_bytes)
        };
        assert_eq!(size(8192).unwrap(), 8192 * 8192 * 3);
        assert!(size(8193).unwrap_err().to_string().contains("decoded size"));
    }

    #[test]
    fn rejects_interleaved_rows_during_inspection_and_decode() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("00000.tga");
        let mut bytes = bgr_header(1, 4).to_vec();
        bytes.extend_from_slice(&[0; 12]);
        for descriptor in [0x40, 0x80, 0xc0] {
            bytes[17] = descriptor;
            fs::write(&path, &bytes).unwrap();
            assert!(validate_tga_file(&path, 1, 4).is_err());
            assert!(decode_hlae_tga_bgra(&path, 1, 4).is_err());
        }
    }

    #[test]
    fn decode_rechecks_the_exact_payload_length_after_inspection() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("00000.tga");
        let mut bytes = bgr_header(1, 2).to_vec();
        bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        fs::write(&path, &bytes).unwrap();
        validate_tga_file(&path, 1, 2).unwrap();
        assert_eq!(
            decode_hlae_tga_bgra(&path, 1, 2).unwrap(),
            [4, 5, 6, 255, 1, 2, 3, 255]
        );
        for size in [23, 25] {
            bytes.resize(size, 0);
            fs::write(&path, &bytes).unwrap();
            assert!(decode_hlae_tga_bgra(&path, 1, 2).is_err());
        }
    }
}
