//! Repacks compiled 2D `.vtex_c` textures to a bounded maximum dimension with
//! Zstd-compressed mip payloads, preserving valid Source 2 resource framing.

use crate::{Result, SourceAssetError};

use super::{
    EXTRA_COMPRESSED_MIP_SIZE, EXTRA_ENTRY_LENGTH, EXTRA_METADATA, FLAG_CUBE_TEXTURE,
    FLAG_TEXTURE_ARRAY, FLAG_VOLUME_TEXTURE, FLAG_YCOCG_DXT5, Shape, TEXTURE_HEADER_LENGTH,
    VtexDecodeLimits, VtexMip,
    browser::decode_material_pixels,
    header::{parse_resource, parse_texture_metadata, read_mip, validate_payload_length},
    material::bounded_level,
};

const RESOURCE_HEADER_LENGTH: usize = 16;
const BLOCK_ENTRY_LENGTH: usize = 12;
const RESOURCE_HEADER_VERSION: u16 = 12;
const COMPRESSION_ZSTD: u32 = 2;
const FORMAT_RGBA8888: u8 = 4;
const FORMAT_BC7: u8 = 20;
const FORMAT_BC4: u8 = 27;

/// Encodes a single-channel R8 image into BC4 (ATI1N) 4×4 blocks.
fn encode_bc4(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let bw = width.div_ceil(4) as usize;
    let bh = height.div_ceil(4) as usize;
    let mut out = Vec::with_capacity(bw * bh * 8);
    let img_w = width as usize;
    let img_h = height as usize;

    for by in 0..bh {
        for bx in 0..bw {
            let mut block = [0_u8; 16];
            let mut min_v = 255_u8;
            let mut max_v = 0_u8;
            for py in 0..4 {
                let row = (by * 4 + py).min(img_h - 1);
                for px in 0..4 {
                    let col = (bx * 4 + px).min(img_w - 1);
                    let sample = pixels[row * img_w + col];
                    block[py * 4 + px] = sample;
                    min_v = min_v.min(sample);
                    max_v = max_v.max(sample);
                }
            }
            out.push(max_v);
            out.push(min_v);
            if max_v == min_v {
                out.extend_from_slice(&[0_u8; 6]);
                continue;
            }
            let a0 = u32::from(max_v);
            let a1 = u32::from(min_v);
            let palette = [
                a0,
                a1,
                (6 * a0 + a1 + 3) / 7,
                (5 * a0 + 2 * a1 + 3) / 7,
                (4 * a0 + 3 * a1 + 3) / 7,
                (3 * a0 + 4 * a1 + 3) / 7,
                (2 * a0 + 5 * a1 + 3) / 7,
                (a0 + 6 * a1 + 3) / 7,
            ];
            let mut bits: u64 = 0;
            for (i, &v) in block.iter().enumerate() {
                let target = u32::from(v);
                let mut best_idx = 0_u64;
                let mut best_err = u32::MAX;
                for (idx, &cand) in palette.iter().enumerate() {
                    let err = target.abs_diff(cand);
                    if err < best_err {
                        best_err = err;
                        best_idx = idx as u64;
                    }
                }
                bits |= best_idx << (i * 3);
            }
            out.extend_from_slice(&bits.to_le_bytes()[..6]);
        }
    }
    out
}

/// Trims upper mip levels larger than `max_edge` (downsampling single-mip BC7
/// and BC4 textures when needed) and re-compresses kept mip payloads with Zstd
/// inside a valid compiled `.vtex_c` container.
///
/// Non-flat textures (cube, volume, array, or sprite-sheet textures) are
/// returned unchanged.
pub fn repack_vtex(bytes: &[u8], max_edge: u32, zstd_level: i32) -> Result<Vec<u8>> {
    let limits = VtexDecodeLimits::default();
    let data_block = parse_resource(bytes, limits)?;
    let Ok(texture) = parse_texture_metadata(bytes, data_block, limits, Shape::Flat) else {
        return Ok(bytes.to_vec());
    };
    let arrangement = texture.flags & (FLAG_CUBE_TEXTURE | FLAG_VOLUME_TEXTURE | FLAG_TEXTURE_ARRAY);
    if arrangement != 0 || texture.depth != 1 || texture.sprite_sheet.is_some() {
        return Ok(bytes.to_vec());
    }
    validate_payload_length(bytes.len(), &texture)?;

    let mut drop_levels: u8 = 0;
    while drop_levels + 1 < texture.mip_levels {
        let cur_w = u32::from((texture.width >> drop_levels).max(1));
        let cur_h = u32::from((texture.height >> drop_levels).max(1));
        if cur_w.max(cur_h) <= max_edge {
            break;
        }
        drop_levels += 1;
    }

    let mut new_mip_levels = texture.mip_levels - drop_levels;
    let mut new_width = (texture.width >> drop_levels).max(1);
    let mut new_height = (texture.height >> drop_levels).max(1);
    let mut new_actual_width = (texture.actual_width >> drop_levels).max(1).min(new_width);
    let mut new_actual_height = (texture.actual_height >> drop_levels)
        .max(1)
        .min(new_height);
    let mut new_format = texture.format;
    let mut downsampled = false;

    let mut stored_mips: Vec<Vec<u8>> = Vec::with_capacity(usize::from(new_mip_levels));
    if new_mip_levels == 1
        && u32::from(new_width.max(new_height)) > max_edge
        && texture.flags & FLAG_YCOCG_DXT5 == 0
        && matches!(texture.format, FORMAT_BC7 | FORMAT_BC4)
    {
        let raw = read_mip(bytes, &texture, drop_levels)?;
        let (src_w, src_h) = (u32::from(new_width), u32::from(new_height));
        let packed_raw = if texture.format == FORMAT_BC7 {
            let decoded =
                decode_material_pixels(FORMAT_BC7, src_w as usize, src_h as usize, &raw)?;
            let shrunk = bounded_level::<4>(
                &VtexMip {
                    width: src_w,
                    height: src_h,
                    data: decoded,
                },
                max_edge,
            );
            new_width = u16::try_from(shrunk.width)
                .map_err(|_| SourceAssetError::ArithmeticOverflow("repacked width"))?;
            new_height = u16::try_from(shrunk.height)
                .map_err(|_| SourceAssetError::ArithmeticOverflow("repacked height"))?;
            new_format = FORMAT_RGBA8888;
            shrunk.data
        } else {
            let mut words = vec![0_u32; src_w as usize * src_h as usize];
            texture2ddecoder::decode_bc4(&raw, src_w as usize, src_h as usize, &mut words)
                .map_err(|msg| SourceAssetError::TextureDecompression(msg.to_owned()))?;
            let r8: Vec<u8> = words
                .into_iter()
                .map(|pixel| pixel.to_le_bytes()[2])
                .collect();
            let shrunk = bounded_level::<1>(
                &VtexMip {
                    width: src_w,
                    height: src_h,
                    data: r8,
                },
                max_edge,
            );
            new_width = u16::try_from(shrunk.width)
                .map_err(|_| SourceAssetError::ArithmeticOverflow("repacked width"))?;
            new_height = u16::try_from(shrunk.height)
                .map_err(|_| SourceAssetError::ArithmeticOverflow("repacked height"))?;
            encode_bc4(shrunk.width, shrunk.height, &shrunk.data)
        };
        new_actual_width = new_actual_width.min(new_width);
        new_actual_height = new_actual_height.min(new_height);
        new_mip_levels = 1;
        downsampled = true;
        let compressed = zstd::bulk::compress(&packed_raw, zstd_level)
            .map_err(|error| SourceAssetError::TextureDecompression(error.to_string()))?;
        if compressed.len() < packed_raw.len() {
            stored_mips.push(compressed);
        } else {
            stored_mips.push(packed_raw);
        }
    } else {
        for new_level in 0..new_mip_levels {
            let orig_level = new_level + drop_levels;
            let raw = read_mip(bytes, &texture, orig_level)?;
            let compressed = zstd::bulk::compress(&raw, zstd_level)
                .map_err(|error| SourceAssetError::TextureDecompression(error.to_string()))?;
            if compressed.len() < raw.len() {
                stored_mips.push(compressed);
            } else {
                stored_mips.push(raw.into_owned());
            }
        }
    }

    let need_metadata = new_actual_width != new_width
        || new_actual_height != new_height
        || texture.motion_vector_distance != 0;
    let extra_count: usize = if need_metadata { 2 } else { 1 };
    let comp_payload_size = 12 + usize::from(new_mip_levels) * 4;
    let meta_payload_size = if need_metadata { 8 } else { 0 };
    let data_block_len =
        TEXTURE_HEADER_LENGTH + extra_count * EXTRA_ENTRY_LENGTH + comp_payload_size + meta_payload_size;
    let declared_size = RESOURCE_HEADER_LENGTH + BLOCK_ENTRY_LENGTH + data_block_len;
    let payload_bytes: usize = stored_mips.iter().map(Vec::len).sum();
    let total_size = declared_size + payload_bytes;

    if drop_levels == 0 && !downsampled && total_size >= bytes.len() {
        return Ok(bytes.to_vec());
    }

    let overflow = || SourceAssetError::ArithmeticOverflow("repacked texture header");
    let to_u32 = |value: usize| u32::try_from(value).map_err(|_| overflow());
    let mip_len_i32 = |value: usize| i32::try_from(value).map_err(|_| overflow());

    let mut out = Vec::with_capacity(total_size);
    // Resource header (16 bytes)
    out.extend_from_slice(&to_u32(declared_size)?.to_le_bytes());
    out.extend_from_slice(&RESOURCE_HEADER_VERSION.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes()); // block directory starts at offset 16 (8 + 8)
    out.extend_from_slice(&1_u32.to_le_bytes()); // 1 block: DATA

    // Block directory entry (12 bytes at offset 16..28)
    out.extend_from_slice(b"DATA");
    out.extend_from_slice(&8_u32.to_le_bytes()); // DATA starts at offset 28 (20 + 8)
    out.extend_from_slice(&to_u32(data_block_len)?.to_le_bytes());

    // Texture header (40 bytes at offset 28..68)
    out.extend_from_slice(&1_u16.to_le_bytes()); // metadata version
    out.extend_from_slice(&texture.flags.to_le_bytes());
    for channel in texture.reflectivity {
        out.extend_from_slice(&channel.to_bits().to_le_bytes());
    }
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&new_width.to_le_bytes());
    out.extend_from_slice(&new_height.to_le_bytes());
    out.extend_from_slice(&texture.depth.to_le_bytes());
    out.push(new_format);
    out.push(new_mip_levels);
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes()); // extra_offset = 8 -> table immediately follows header
    out.extend_from_slice(&to_u32(extra_count)?.to_le_bytes());

    // Extra-data table
    let table_start = RESOURCE_HEADER_LENGTH + BLOCK_ENTRY_LENGTH + TEXTURE_HEADER_LENGTH;
    let payloads_start = table_start + extra_count * EXTRA_ENTRY_LENGTH;

    // Entry 0: EXTRA_COMPRESSED_MIP_SIZE
    let entry0_rel_field = table_start + 4;
    out.extend_from_slice(&EXTRA_COMPRESSED_MIP_SIZE.to_le_bytes());
    out.extend_from_slice(&to_u32(payloads_start - entry0_rel_field)?.to_le_bytes());
    out.extend_from_slice(&to_u32(comp_payload_size)?.to_le_bytes());

    if need_metadata {
        // Entry 1: EXTRA_METADATA
        let entry1_rel_field = table_start + EXTRA_ENTRY_LENGTH + 4;
        let meta_payload_offset = payloads_start + comp_payload_size;
        out.extend_from_slice(&EXTRA_METADATA.to_le_bytes());
        out.extend_from_slice(&to_u32(meta_payload_offset - entry1_rel_field)?.to_le_bytes());
        out.extend_from_slice(&to_u32(meta_payload_size)?.to_le_bytes());
    }

    // Payload 0: EXTRA_COMPRESSED_MIP_SIZE
    out.extend_from_slice(&COMPRESSION_ZSTD.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes()); // sizes immediately follow the 12-byte header
    out.extend_from_slice(&u32::from(new_mip_levels).to_le_bytes());
    for mip in &stored_mips {
        out.extend_from_slice(&mip_len_i32(mip.len())?.to_le_bytes());
    }

    if need_metadata {
        // Payload 1: EXTRA_METADATA
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&new_actual_width.to_le_bytes());
        out.extend_from_slice(&new_actual_height.to_le_bytes());
        out.extend_from_slice(&texture.motion_vector_distance.cast_unsigned().to_le_bytes());
    }

    debug_assert_eq!(out.len(), declared_size);

    // Mip payloads, smallest level first
    for mip in stored_mips.iter().rev() {
        out.extend_from_slice(mip);
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vtex::{archive::read_vtex_level, decode_vtex_mask_chain, decode_vtex_mip_chain};

    fn make_vtex(
        width: u16,
        height: u16,
        format: u8,
        raw_mips: &[Vec<u8>],
        actual: Option<(u16, u16)>,
    ) -> Vec<u8> {
        let mip_levels = u8::try_from(raw_mips.len()).unwrap();
        let extra_count = usize::from(actual.is_some());
        let meta_size = if actual.is_some() { 8 } else { 0 };
        let data_block_len = TEXTURE_HEADER_LENGTH + extra_count * EXTRA_ENTRY_LENGTH + meta_size;
        let declared_size = RESOURCE_HEADER_LENGTH + BLOCK_ENTRY_LENGTH + data_block_len;
        let mut out = Vec::new();
        out.extend_from_slice(&u32::try_from(declared_size).unwrap().to_le_bytes());
        out.extend_from_slice(&RESOURCE_HEADER_VERSION.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&8_u32.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());
        out.extend_from_slice(b"DATA");
        out.extend_from_slice(&8_u32.to_le_bytes());
        out.extend_from_slice(&u32::try_from(data_block_len).unwrap().to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        for c in [0.25_f32, 0.5, 0.75] {
            out.extend_from_slice(&c.to_bits().to_le_bytes());
        }
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.push(format);
        out.push(mip_levels);
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&(if extra_count > 0 { 8_u32 } else { 0_u32 }).to_le_bytes());
        out.extend_from_slice(&u32::try_from(extra_count).unwrap().to_le_bytes());
        if let Some((aw, ah)) = actual {
            out.extend_from_slice(&EXTRA_METADATA.to_le_bytes());
            out.extend_from_slice(&8_u32.to_le_bytes());
            out.extend_from_slice(&8_u32.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&aw.to_le_bytes());
            out.extend_from_slice(&ah.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
        }
        for mip in raw_mips.iter().rev() {
            out.extend_from_slice(mip);
        }
        out
    }

    fn make_rgba_vtex(
        width: u16,
        height: u16,
        mip_levels: u8,
        actual: Option<(u16, u16)>,
    ) -> Vec<u8> {
        let mut raw_mips = Vec::new();
        for level in 0..mip_levels {
            let w = usize::from((width >> level).max(1));
            let h = usize::from((height >> level).max(1));
            let mut data = vec![0_u8; w * h * 4];
            for (idx, chunk) in data.chunks_exact_mut(4).enumerate() {
                chunk[0] = ((idx + usize::from(level) * 31) % 256) as u8;
                chunk[1] = ((idx * 3 + usize::from(level) * 17) % 256) as u8;
                chunk[2] = 128;
                chunk[3] = 255;
            }
            raw_mips.push(data);
        }
        make_vtex(width, height, FORMAT_RGBA8888, &raw_mips, actual)
    }

    #[test]
    fn repacks_and_trims_upper_mips_bit_for_bit() {
        let original = make_rgba_vtex(64, 32, 6, None);
        let trimmed = repack_vtex(&original, 16, 3).unwrap();
        assert!(trimmed.len() < original.len());

        let orig_level = read_vtex_level(&original, 16).unwrap();
        let trimmed_level = read_vtex_level(&trimmed, 16).unwrap();
        assert_eq!(orig_level, trimmed_level);
        assert_eq!((trimmed_level.width, trimmed_level.height), (16, 8));

        let orig_chain = decode_vtex_mip_chain(&original, 16).unwrap();
        let trimmed_chain = decode_vtex_mip_chain(&trimmed, 16).unwrap();
        assert_eq!(orig_chain, trimmed_chain);
    }

    #[test]
    fn scales_extra_metadata_actual_dimensions() {
        let original = make_rgba_vtex(64, 32, 6, Some((60, 28)));
        let trimmed = repack_vtex(&original, 16, 3).unwrap();
        let limits = VtexDecodeLimits::default();
        let block = parse_resource(&trimmed, limits).unwrap();
        let meta = parse_texture_metadata(&trimmed, block, limits, Shape::Flat).unwrap();
        assert_eq!((meta.width, meta.height), (16, 8));
        assert_eq!((meta.actual_width, meta.actual_height), (15, 7));
    }

    #[test]
    fn preserves_single_mip_rgba_texture_even_above_cap() {
        let original = make_rgba_vtex(32, 32, 1, None);
        let repacked = repack_vtex(&original, 8, 3).unwrap();
        let orig_level = read_vtex_level(&original, 32).unwrap();
        let new_level = read_vtex_level(&repacked, 32).unwrap();
        assert_eq!(orig_level, new_level);
    }

    #[test]
    fn downsamples_single_mip_bc4_and_preserves_format() {
        let (w, h) = (16_u16, 16_u16);
        let pixels: Vec<u8> = (0..usize::from(w) * usize::from(h))
            .map(|i| ((i * 7) % 256) as u8)
            .collect();
        let bc4 = encode_bc4(u32::from(w), u32::from(h), &pixels);
        let original = make_vtex(w, h, FORMAT_BC4, &[bc4], None);
        let shrunk = repack_vtex(&original, 8, 3).unwrap();
        let level = read_vtex_level(&shrunk, 8).unwrap();
        assert_eq!(level.format, FORMAT_BC4);
        assert_eq!((level.width, level.height), (8, 8));
        let mask_chain = decode_vtex_mask_chain(&shrunk, 8).unwrap();
        assert_eq!(mask_chain[0].width, 8);
        assert_eq!(mask_chain[0].height, 8);
        // Original decoded -> box-filtered should closely match decoded BC4
        let orig_mask = decode_vtex_mask_chain(&original, 8).unwrap();
        for (a, b) in orig_mask[0].data.iter().zip(&mask_chain[0].data) {
            assert!(a.abs_diff(*b) <= 10, "diff too large: {a} vs {b}");
        }
    }
}
