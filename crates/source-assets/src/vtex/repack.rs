//! Repacks compiled 2D `.vtex_c` textures to a single bounded mip level with
//! Zstd or WebP payload compression, preserving valid Source 2 resource framing.

use crate::{Result, SourceAssetError};

use super::{
    EXTRA_COMPRESSED_MIP_SIZE, EXTRA_ENTRY_LENGTH, EXTRA_METADATA, FLAG_CUBE_TEXTURE,
    FLAG_TEXTURE_ARRAY, FLAG_VOLUME_TEXTURE, FLAG_YCOCG_DXT5, Shape, TEXTURE_HEADER_LENGTH,
    TextureMetadata, VtexDecodeLimits, VtexMip,
    browser::decode_material_pixels,
    header::{parse_resource, parse_texture_metadata, read_mip, validate_payload_length},
    material::bounded_level,
};

const RESOURCE_HEADER_LENGTH: usize = 16;
const BLOCK_ENTRY_LENGTH: usize = 12;
const RESOURCE_HEADER_VERSION: u16 = 12;
const COMPRESSION_ZSTD: u32 = 2;
const COMPRESSION_WEBP: u32 = 3;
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

fn select_level(texture: &TextureMetadata, max_edge: u32) -> u8 {
    let mut selected: u8 = 0;
    while selected + 1 < texture.mip_levels {
        let cur_w = u32::from((texture.width >> selected).max(1));
        let cur_h = u32::from((texture.height >> selected).max(1));
        if cur_w.max(cur_h) <= max_edge {
            break;
        }
        selected += 1;
    }
    selected
}

#[allow(clippy::too_many_arguments, reason = "compiled VTEX header fields")]
fn write_single_mip_vtex(
    texture: &TextureMetadata,
    width: u16,
    height: u16,
    actual_width: u16,
    actual_height: u16,
    format: u8,
    compression_flag: u32,
    payload: &[u8],
) -> Result<Vec<u8>> {
    let need_metadata =
        actual_width != width || actual_height != height || texture.motion_vector_distance != 0;
    let extra_count: usize = if need_metadata { 2 } else { 1 };
    let comp_payload_size = 12 + 4;
    let meta_payload_size = if need_metadata { 8 } else { 0 };
    let data_block_len = TEXTURE_HEADER_LENGTH
        + extra_count * EXTRA_ENTRY_LENGTH
        + comp_payload_size
        + meta_payload_size;
    let declared_size = RESOURCE_HEADER_LENGTH + BLOCK_ENTRY_LENGTH + data_block_len;
    let total_size = declared_size + payload.len();

    let overflow = || SourceAssetError::ArithmeticOverflow("repacked texture header");
    let to_u32 = |value: usize| u32::try_from(value).map_err(|_| overflow());
    let mip_len_i32 = |value: usize| i32::try_from(value).map_err(|_| overflow());

    let mut out = Vec::with_capacity(total_size);
    // Resource header (16 bytes)
    out.extend_from_slice(&to_u32(declared_size)?.to_le_bytes());
    out.extend_from_slice(&RESOURCE_HEADER_VERSION.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes());
    out.extend_from_slice(&1_u32.to_le_bytes());

    // Block directory entry (12 bytes)
    out.extend_from_slice(b"DATA");
    out.extend_from_slice(&8_u32.to_le_bytes());
    out.extend_from_slice(&to_u32(data_block_len)?.to_le_bytes());

    // Texture header (40 bytes)
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&texture.flags.to_le_bytes());
    for channel in texture.reflectivity {
        out.extend_from_slice(&channel.to_bits().to_le_bytes());
    }
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&texture.depth.to_le_bytes());
    out.push(format);
    out.push(1); // single mip level
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes());
    out.extend_from_slice(&to_u32(extra_count)?.to_le_bytes());

    let table_start = RESOURCE_HEADER_LENGTH + BLOCK_ENTRY_LENGTH + TEXTURE_HEADER_LENGTH;
    let payloads_start = table_start + extra_count * EXTRA_ENTRY_LENGTH;

    // Entry 0: EXTRA_COMPRESSED_MIP_SIZE
    let entry0_rel_field = table_start + 4;
    out.extend_from_slice(&EXTRA_COMPRESSED_MIP_SIZE.to_le_bytes());
    out.extend_from_slice(&to_u32(payloads_start - entry0_rel_field)?.to_le_bytes());
    out.extend_from_slice(&to_u32(comp_payload_size)?.to_le_bytes());

    if need_metadata {
        let entry1_rel_field = table_start + EXTRA_ENTRY_LENGTH + 4;
        let meta_payload_offset = payloads_start + comp_payload_size;
        out.extend_from_slice(&EXTRA_METADATA.to_le_bytes());
        out.extend_from_slice(&to_u32(meta_payload_offset - entry1_rel_field)?.to_le_bytes());
        out.extend_from_slice(&to_u32(meta_payload_size)?.to_le_bytes());
    }

    // Payload 0: EXTRA_COMPRESSED_MIP_SIZE
    out.extend_from_slice(&compression_flag.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes());
    out.extend_from_slice(&1_u32.to_le_bytes());
    out.extend_from_slice(&mip_len_i32(payload.len())?.to_le_bytes());

    if need_metadata {
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&actual_width.to_le_bytes());
        out.extend_from_slice(&actual_height.to_le_bytes());
        out.extend_from_slice(&texture.motion_vector_distance.cast_unsigned().to_le_bytes());
    }

    debug_assert_eq!(out.len(), declared_size);
    out.extend_from_slice(payload);
    Ok(out)
}

/// Repacks a 2D `.vtex_c` texture down to a single mip level capped at
/// `max_edge`, preserving block formats (downsampling oversized single-mip
/// BC7/BC4 textures) and compressing the payload with Zstd.
pub fn repack_vtex(bytes: &[u8], max_edge: u32, zstd_level: i32) -> Result<Vec<u8>> {
    let limits = VtexDecodeLimits::default();
    let data_block = parse_resource(bytes, limits)?;
    let Ok(texture) = parse_texture_metadata(bytes, data_block, limits, Shape::Flat) else {
        return Ok(bytes.to_vec());
    };
    let arrangement =
        texture.flags & (FLAG_CUBE_TEXTURE | FLAG_VOLUME_TEXTURE | FLAG_TEXTURE_ARRAY);
    if arrangement != 0 || texture.depth != 1 || texture.sprite_sheet.is_some() {
        return Ok(bytes.to_vec());
    }
    validate_payload_length(bytes.len(), &texture)?;

    let selected = select_level(&texture, max_edge);
    let mut new_width = (texture.width >> selected).max(1);
    let mut new_height = (texture.height >> selected).max(1);
    let mut new_actual_width = (texture.actual_width >> selected).max(1).min(new_width);
    let mut new_actual_height = (texture.actual_height >> selected).max(1).min(new_height);
    let mut new_format = texture.format;

    let raw = read_mip(bytes, &texture, selected)?;
    let mip_raw: Vec<u8> = if u32::from(new_width.max(new_height)) > max_edge
        && texture.flags & FLAG_YCOCG_DXT5 == 0
        && matches!(texture.format, FORMAT_BC7 | FORMAT_BC4)
    {
        let (src_w, src_h) = (u32::from(new_width), u32::from(new_height));
        if texture.format == FORMAT_BC7 {
            let decoded = decode_material_pixels(FORMAT_BC7, src_w as usize, src_h as usize, &raw)?;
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
        }
    } else {
        raw.into_owned()
    };
    new_actual_width = new_actual_width.min(new_width);
    new_actual_height = new_actual_height.min(new_height);

    let compressed = zstd::bulk::compress(&mip_raw, zstd_level)
        .map_err(|error| SourceAssetError::TextureDecompression(error.to_string()))?;
    let payload = if compressed.len() < mip_raw.len() {
        &compressed
    } else {
        &mip_raw
    };

    write_single_mip_vtex(
        &texture,
        new_width,
        new_height,
        new_actual_width,
        new_actual_height,
        new_format,
        COMPRESSION_ZSTD,
        payload,
    )
}

/// Repacks a colour-only 2D `.vtex_c` texture to a single bounded RGBA8 mip
/// compressed with WebP (`compression_flag = 3`). Falls back to [`repack_vtex`]
/// for non-colour formats, tiny textures, or whenever Zstd is smaller.
pub fn repack_vtex_with_webp(
    bytes: &[u8],
    max_edge: u32,
    zstd_level: i32,
    encode_webp: impl FnOnce(u32, u32, &[u8], bool) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let limits = VtexDecodeLimits::default();
    let data_block = parse_resource(bytes, limits)?;
    let Ok(texture) = parse_texture_metadata(bytes, data_block, limits, Shape::Flat) else {
        return Ok(bytes.to_vec());
    };
    let arrangement =
        texture.flags & (FLAG_CUBE_TEXTURE | FLAG_VOLUME_TEXTURE | FLAG_TEXTURE_ARRAY);
    if arrangement != 0
        || texture.depth != 1
        || texture.sprite_sheet.is_some()
        || texture.flags & FLAG_YCOCG_DXT5 != 0
        || !matches!(texture.format, 1 | 2 | 4 | 20 | 28)
    {
        return repack_vtex(bytes, max_edge, zstd_level);
    }
    validate_payload_length(bytes.len(), &texture)?;

    let selected = select_level(&texture, max_edge);
    let mut new_width = (texture.width >> selected).max(1);
    let mut new_height = (texture.height >> selected).max(1);
    if new_width.max(new_height) < 16 {
        return repack_vtex(bytes, max_edge, zstd_level);
    }

    let raw = read_mip(bytes, &texture, selected)?;
    let decoded = decode_material_pixels(
        texture.format,
        usize::from(new_width),
        usize::from(new_height),
        &raw,
    )?;
    let rgba = if u32::from(new_width.max(new_height)) > max_edge {
        let shrunk = bounded_level::<4>(
            &VtexMip {
                width: u32::from(new_width),
                height: u32::from(new_height),
                data: decoded,
            },
            max_edge,
        );
        new_width = u16::try_from(shrunk.width)
            .map_err(|_| SourceAssetError::ArithmeticOverflow("repacked width"))?;
        new_height = u16::try_from(shrunk.height)
            .map_err(|_| SourceAssetError::ArithmeticOverflow("repacked height"))?;
        shrunk.data
    } else {
        decoded
    };
    let has_alpha = rgba.as_chunks::<4>().0.iter().any(|&[_, _, _, a]| a != 255);
    let webp_bytes = encode_webp(
        u32::from(new_width),
        u32::from(new_height),
        &rgba,
        has_alpha,
    )?;
    if webp_bytes.len() >= rgba.len() {
        return repack_vtex(bytes, max_edge, zstd_level);
    }

    let new_actual_width = (texture.actual_width >> selected).max(1).min(new_width);
    let new_actual_height = (texture.actual_height >> selected).max(1).min(new_height);
    let webp_vtex = write_single_mip_vtex(
        &texture,
        new_width,
        new_height,
        new_actual_width,
        new_actual_height,
        FORMAT_RGBA8888,
        COMPRESSION_WEBP,
        &webp_bytes,
    )?;

    // Keep whichever is smaller (rarely, tiny solid-colour textures compress better as BC7+Zstd).
    let zstd_vtex = repack_vtex(bytes, max_edge, zstd_level)?;
    Ok(if webp_vtex.len() < zstd_vtex.len() {
        webp_vtex
    } else {
        zstd_vtex
    })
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
            for (idx, chunk) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                chunk[0] = u8::try_from((idx + usize::from(level) * 31) % 256).unwrap();
                chunk[1] = u8::try_from((idx * 3 + usize::from(level) * 17) % 256).unwrap();
                chunk[2] = 128;
                chunk[3] = 255;
            }
            raw_mips.push(data);
        }
        make_vtex(width, height, FORMAT_RGBA8888, &raw_mips, actual)
    }

    #[test]
    fn repacks_to_single_top_mip_bit_for_bit() {
        let original = make_rgba_vtex(64, 32, 6, None);
        let trimmed = repack_vtex(&original, 16, 3).unwrap();
        assert!(trimmed.len() < original.len());

        let orig_level = read_vtex_level(&original, 16).unwrap();
        let trimmed_level = read_vtex_level(&trimmed, 16).unwrap();
        assert_eq!(orig_level, trimmed_level);
        assert_eq!((trimmed_level.width, trimmed_level.height), (16, 8));

        let trimmed_chain = decode_vtex_mip_chain(&trimmed, 16).unwrap();
        assert_eq!(trimmed_chain.mips.len(), 1);
        assert_eq!(trimmed_chain.mips[0].data, orig_level.data);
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
        assert_eq!(meta.mip_levels, 1);
    }

    #[test]
    fn downsamples_single_mip_bc4_and_preserves_format() {
        let (w, h) = (16_u16, 16_u16);
        let pixels: Vec<u8> = (0..usize::from(w) * usize::from(h))
            .map(|i| u8::try_from((i * 7) % 256).unwrap())
            .collect();
        let bc4 = encode_bc4(u32::from(w), u32::from(h), &pixels);
        let original = make_vtex(w, h, FORMAT_BC4, &[bc4], None);
        let shrunk = repack_vtex(&original, 8, 3).unwrap();
        let level = read_vtex_level(&shrunk, 8).unwrap();
        assert_eq!(level.format, FORMAT_BC4);
        assert_eq!((level.width, level.height), (8, 8));
        let mask_chain = decode_vtex_mask_chain(&shrunk, 8).unwrap();
        let orig_mask = decode_vtex_mask_chain(&original, 8).unwrap();
        for (a, b) in orig_mask[0].data.iter().zip(&mask_chain[0].data) {
            assert!(a.abs_diff(*b) <= 10, "diff too large: {a} vs {b}");
        }
    }

    #[test]
    fn webp_repack_round_trips_opaque_and_transparent_textures() {
        let (w, h) = (64_u16, 64_u16);
        for has_alpha in [false, true] {
            let mut rgba = vec![0_u8; usize::from(w) * usize::from(h) * 4];
            for y in 0..usize::from(h) {
                for x in 0..usize::from(w) {
                    let i = (y * usize::from(w) + x) * 4;
                    rgba[i] = u8::try_from(x * 4).unwrap();
                    rgba[i + 1] = u8::try_from(y * 4).unwrap();
                    rgba[i + 2] = 160;
                    rgba[i + 3] = if has_alpha {
                        u8::try_from((x + y) * 2).unwrap()
                    } else {
                        255
                    };
                }
            }
            let original = make_vtex(w, h, FORMAT_RGBA8888, &[rgba.clone()], None);
            let encoded = repack_vtex_with_webp(&original, 64, 3, |ew, eh, px, alpha| {
                assert_eq!(alpha, has_alpha);
                let out = if alpha {
                    webp::Encoder::from_rgba(px, ew, eh).encode(90.0)
                } else {
                    let mut rgb = Vec::with_capacity((ew * eh * 3) as usize);
                    for &[r, g, b, _] in px.as_chunks::<4>().0 {
                        rgb.extend_from_slice(&[r, g, b]);
                    }
                    webp::Encoder::from_rgb(&rgb, ew, eh).encode(90.0)
                };
                Ok(out.to_vec())
            })
            .unwrap();
            assert!(encoded.len() < original.len());
            let decoded = read_vtex_level(&encoded, 64).unwrap();
            assert_eq!((decoded.width, decoded.height), (64, 64));
            assert_eq!(decoded.format, FORMAT_RGBA8888);
            // Alpha channel must be preserved accurately (VP8L lossless alpha in libwebp)
            for (orig, dec) in rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(decoded.data.as_chunks::<4>().0)
            {
                assert!(orig[3].abs_diff(dec[3]) <= 1, "alpha mismatch");
                assert!(orig[0].abs_diff(dec[0]) <= 16, "r mismatch");
            }
        }
    }
}
