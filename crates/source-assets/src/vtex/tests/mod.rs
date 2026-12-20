use std::{io::Cursor, ops::Range};

use crate::{Result, SourceAssetError};

use super::{
    EXTRA_COMPRESSED_MIP_SIZE, EXTRA_METADATA, Shape, TEXTURE_HEADER_LENGTH, TextureUse,
    VtexDecodeLimits, VtexEncoding, VtexMip, VtexMipChain,
    archive::whole,
    decode_model_rg, decode_vtex_mask_chain, decode_vtex_mip_chain, decode_vtex_to_browser_image,
    decode_vtex_to_browser_image_with_limits,
    header::{mip_range, parse_resource, parse_texture_metadata},
    material_chain, read_vtex_archive_level, read_vtex_level,
};

mod blocks;
mod codecs;

#[test]
#[ignore = "requires VIBE_CS2_INSTALL"]
fn real_ak_colour_reads_only_its_requested_mip() {
    let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
    let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
    let archive = store.package().expect("game package");
    let path = "weapons/models/ak47/materials/ak47_default_color_psd_5b66a23b.vtex_c";
    let full = archive.read(path).unwrap();
    let old = read_vtex_level(&full, 256).unwrap();
    let selected = read_vtex_archive_level(&archive, path, 256).unwrap();
    assert_eq!(
        (selected.format, selected.width, selected.height),
        (old.format, old.width, old.height)
    );
    assert_eq!(selected.data.len(), old.data.len());
    assert!(
        selected
            .data
            .iter()
            .zip(&old.data)
            .all(|(prefix, full)| prefix == full)
    );
    let limits = VtexDecodeLimits::default();
    let texture = parse_texture_metadata(
        &full,
        parse_resource(&full, limits).unwrap(),
        limits,
        Shape::Flat,
    )
    .unwrap();
    let low_mip = texture.width.ilog2() - selected.width.ilog2();
    let range = mip_range(&texture, u8::try_from(low_mip).unwrap()).unwrap();
    let read = texture.payload_offset.max(4096) + range.len();
    eprintln!(
        "AK HD colour: {} full-entry bytes, {read} upper bound for metadata and 256px mip",
        full.len()
    );
    assert!(read * 30 < full.len());
}

pub(super) fn decode_vtex_normal_roughness(bytes: &[u8], max_edge: u32) -> Result<VtexMipChain> {
    material_chain(
        bytes,
        bytes.len(),
        whole(bytes),
        max_edge,
        TextureUse::NormalRoughness,
        false,
    )
}

#[test]
fn r8_unorm_mip_uses_one_byte_per_texel() {
    let resource = build_resource(&texture_header(2, 2, 33, 2, &[]), &[67, 18, 108, 137, 226]);
    let level = read_vtex_level(&resource, 2).unwrap();
    assert_eq!((level.format, level.width, level.height), (33, 2, 2));
    assert_eq!(level.data, [18, 108, 137, 226]);
    assert_eq!(read_vtex_level(&resource, 1).unwrap().data, [67]);
}

#[test]
fn decodes_bgra_texture_and_preserves_rgba_pixels() {
    let resource = build_resource(
        &texture_header(2, 1, 28, 1, &[]),
        &[0, 0, 255, 255, 0, 255, 0, 128],
    );
    let decoded = decode_vtex_to_browser_image(&resource).expect("decode BGRA texture");

    assert_eq!((decoded.width, decoded.height), (2, 1));
    assert_eq!(decoded.mime_type, "image/png");
    assert_eq!(
        decode_png(&decoded.bytes),
        vec![255, 0, 0, 255, 0, 255, 0, 128]
    );
}

#[test]
fn decompresses_lz4_mip_with_declared_output_bound() {
    let raw = [0, 0, 255, 255].repeat(16);
    let compressed = lz4_flex::block::compress(&raw);
    assert!(compressed.len() < raw.len());
    let extra = compressed_mip_extra(compressed.len());
    let resource = build_resource(&texture_header(4, 4, 28, 1, &extra), &compressed);

    let decoded = decode_vtex_to_browser_image(&resource).expect("decode LZ4 texture");
    assert_eq!(decode_png(&decoded.bytes), [255, 0, 0, 255].repeat(16));
}

#[test]
fn decodes_a_bc1_block_without_native_code() {
    let red_block = [0x00, 0xf8, 0x00, 0x00, 0, 0, 0, 0];
    let resource = build_resource(&texture_header(4, 4, 1, 1, &[]), &red_block);
    let decoded = decode_vtex_to_browser_image(&resource).expect("decode BC1 texture");
    let pixels = decode_png(&decoded.bytes);

    assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 0, 0, 255])
    );
}

#[test]
fn rejects_unknown_formats_and_out_of_bounds_blocks() {
    let resource = build_resource(&texture_header(1, 1, 99, 1, &[]), &[0; 4]);
    assert!(matches!(
        decode_vtex_to_browser_image(&resource),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(99))
    ));

    let mut corrupt = resource;
    corrupt[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        decode_vtex_to_browser_image(&corrupt),
        Err(SourceAssetError::ArithmeticOverflow(_)
            | SourceAssetError::InvalidCompiledTexture { .. })
    ));
}

#[test]
fn enforces_decode_limits_before_allocation() {
    let resource = build_resource(&texture_header(2, 2, 28, 1, &[]), &[0; 16]);
    let limits = VtexDecodeLimits {
        max_pixels: 3,
        ..VtexDecodeLimits::default()
    };
    assert!(matches!(
        decode_vtex_to_browser_image_with_limits(&resource, limits),
        Err(SourceAssetError::LimitExceeded {
            kind: "compiled texture pixel count",
            ..
        })
    ));
}

#[test]
fn hands_through_stored_block_levels_within_the_edge_limit() {
    // 16x4 BC7: 4 blocks, then 2 blocks at 8x2, stored smallest first.
    let large: Vec<u8> = (0..64).collect();
    let small = [9_u8; 32];
    let payload = [small.as_slice(), &large].concat();
    let resource = build_resource(&texture_header(16, 4, 20, 2, &[]), &payload);

    let chain = decode_vtex_mip_chain(&resource, 16).expect("BC7 chain");
    assert_eq!(chain.encoding, VtexEncoding::Bc7);
    assert_eq!(
        chain.mips,
        [
            VtexMip {
                width: 16,
                height: 4,
                data: large,
            },
            VtexMip {
                width: 8,
                height: 2,
                data: small.to_vec(),
            },
        ]
    );
    // Level 1 alone could not be a first level: its height is not whole blocks.
    let lower = decode_vtex_mip_chain(&resource, 15).expect("lower level");
    assert_eq!(lower.encoding, VtexEncoding::Rgba8);
    assert_eq!((lower.mips.len(), lower.mips[0].data.len()), (1, 8 * 2 * 4));
    assert!(matches!(
        decode_vtex_mip_chain(&resource, 4),
        Err(SourceAssetError::LimitExceeded {
            kind: "smallest stored texture mip edge",
            actual: 8,
            limit: 4,
        })
    ));
}

#[test]
fn retains_both_bc5_channels_on_model_surfaces() {
    // One red and one green BC4 block form a BC5 block. Each selector is
    // zero, so the corresponding channel uses the first endpoint.
    let mut block = [0; 16];
    block[0] = 53;
    block[8] = 192;
    let texture = build_resource(&texture_header(4, 4, 21, 1, &[]), &block);
    for usage in [TextureUse::LinearData, TextureUse::NormalRoughness] {
        let chain = decode_model_rg(&texture, 4, usage).expect("model surface");
        assert_eq!(chain.encoding, VtexEncoding::Bc5);
        assert_eq!(chain.mips[0].data, block);
        let rgba = chain.rgba8(0).expect("decoded RG");
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[..2] == [53, 192])
        );
    }
    let map = decode_vtex_normal_roughness(&texture, 4).expect("map normal");
    assert_eq!(map.encoding, VtexEncoding::Rgba8);
}

#[test]
fn reads_the_average_colour_of_the_header() {
    let mut header = texture_header(4, 4, 1, 1, &[]);
    for (channel, value) in [0.25_f32, 0.5, f32::NAN].into_iter().enumerate() {
        header[4 + channel * 4..8 + channel * 4].copy_from_slice(&value.to_le_bytes());
    }
    let chain = decode_vtex_mip_chain(&build_resource(&header, &[0; 8]), 512).expect("chain");
    assert_eq!(
        chain.reflectivity.map(f32::to_bits),
        [0.25_f32, 0.5, 0.0].map(f32::to_bits)
    );
}

#[test]
fn decompresses_each_lz4_level_of_a_chain() {
    let red = [0x00, 0xf8, 0x00, 0x00, 0, 0, 0, 0];
    let blue = [0x1f, 0x00, 0x00, 0x00, 0, 0, 0, 0];
    let large = red.repeat(4);
    let compressed = lz4_flex::block::compress(&large);
    assert!(compressed.len() < large.len());
    // The small level is stored as is because compression would not help.
    let extra = compressed_mips_extra(&[compressed.len(), blue.len()]);
    let payload = [blue.as_slice(), &compressed].concat();
    let resource = build_resource(&texture_header(8, 8, 1, 2, &extra), &payload);

    let chain = decode_vtex_mip_chain(&resource, 512).expect("LZ4 chain");
    assert_eq!(chain.encoding, VtexEncoding::Bc1);
    assert_eq!(chain.mips[0].data, large);
    assert_eq!(chain.mips[1].data, blue);
    assert_eq!(
        chain.rgba8(0).expect("level 0"),
        [255, 0, 0, 255].repeat(64)
    );
    assert_eq!(
        chain.rgba8(1).expect("level 1"),
        [0, 0, 255, 255].repeat(16)
    );
    assert!(chain.rgba8(2).is_err());

    let truncated = &resource[..resource.len() - 1];
    assert!(decode_vtex_mip_chain(truncated, 512).is_err());
    let padded = [resource.as_slice(), &[0]].concat();
    assert!(decode_vtex_mip_chain(&padded, 512).is_err());
}

#[test]
fn decodes_other_formats_and_sizes_to_opaque_or_true_alpha_rgba() {
    // A 6x6 BC1 image is not a whole number of blocks; the block selects
    // the punch-through entry, which stays opaque black here.
    let punched = [0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff].repeat(4);
    let resource = build_resource(&texture_header(6, 6, 1, 1, &[]), &punched);
    let chain = decode_vtex_mip_chain(&resource, 512).expect("NPOT BC1");
    assert_eq!(chain.encoding, VtexEncoding::Rgba8);
    assert_eq!(chain.mips[0].data, [0, 0, 0, 255].repeat(36));

    let resource = build_resource(&texture_header(2, 1, 28, 1, &[]), &[1, 2, 3, 4, 5, 6, 7, 8]);
    let chain = decode_vtex_mip_chain(&resource, 512).expect("BGRA");
    assert_eq!(chain.encoding, VtexEncoding::Rgba8);
    assert_eq!(chain.mips[0].data, [3, 2, 1, 4, 7, 6, 5, 8]);
}

#[test]
fn decodes_mask_levels_to_one_byte_per_texel() {
    // Endpoints 200 and 10, with every 3 bit selector 0 or every one 1.
    let high = [200, 10, 0, 0, 0, 0, 0, 0];
    let low = [200, 10, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24];
    // The 4x4 level is stored first, then the four blocks of the 8x8 one.
    let payload = [low.as_slice(), &high.repeat(4)].concat();
    let resource = build_resource(&texture_header(8, 8, 27, 2, &[]), &payload);

    let mips = decode_vtex_mask_chain(&resource, 512).expect("mask chain");
    assert_eq!(
        mips,
        [
            VtexMip {
                width: 8,
                height: 8,
                data: vec![200; 64],
            },
            VtexMip {
                width: 4,
                height: 4,
                data: vec![10; 16],
            },
        ]
    );
    assert!(matches!(
        decode_vtex_mip_chain(&resource, 512),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(27))
    ));
    let colour = build_resource(&texture_header(4, 4, 1, 1, &[]), &[0; 8]);
    assert!(matches!(
        decode_vtex_mask_chain(&colour, 512),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(1))
    ));
}

/// `texture_header` arranged by `flags`, with `depth` slices.
pub(super) fn shaped_header(size: [u16; 3], format: u8, mip_levels: u8, flags: u16) -> Vec<u8> {
    let mut header = texture_header(size[0], size[1], format, mip_levels, &[]);
    header[2..4].copy_from_slice(&flags.to_le_bytes());
    header[24..26].copy_from_slice(&size[2].to_le_bytes());
    header
}

/// Serves `resource` and fails the test when asked for a byte past `end`.
pub(super) fn strict(
    resource: &[u8],
    end: usize,
) -> impl FnOnce(Range<usize>) -> Result<Vec<u8>> + '_ {
    move |range| {
        assert!(range.end <= end, "read {range:?} past the levels kept");
        Ok(resource[range].to_vec())
    }
}

pub(super) fn display_rect_extra(width: u16, height: u16) -> Vec<u8> {
    let mut extra = Vec::new();
    for value in [EXTRA_METADATA, 8, 6] {
        extra.extend_from_slice(&value.to_le_bytes());
    }
    for value in [0, width, height] {
        extra.extend_from_slice(&value.to_le_bytes());
    }
    extra
}

/// Stored sizes listed from the largest level down.
fn compressed_mips_extra(sizes: &[usize]) -> Vec<u8> {
    let word = |value: usize| u32::try_from(value).expect("fixture size").to_le_bytes();
    let mut extra = Vec::new();
    extra.extend_from_slice(&EXTRA_COMPRESSED_MIP_SIZE.to_le_bytes());
    for value in [8, 12 + 4 * sizes.len(), 1, 8, sizes.len()] {
        extra.extend_from_slice(&word(value));
    }
    for size in sizes {
        extra.extend_from_slice(&word(*size));
    }
    extra
}

pub(super) fn texture_header(
    width: u16,
    height: u16,
    format: u8,
    mip_levels: u8,
    extra: &[u8],
) -> Vec<u8> {
    let mut data = Vec::with_capacity(TEXTURE_HEADER_LENGTH + extra.len());
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.extend_from_slice(&0_u16.to_le_bytes());
    data.extend_from_slice(&[0; 16]);
    data.extend_from_slice(&width.to_le_bytes());
    data.extend_from_slice(&height.to_le_bytes());
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.push(format);
    data.push(mip_levels);
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&(if extra.is_empty() { 0_u32 } else { 8 }).to_le_bytes());
    data.extend_from_slice(&u32::from(!extra.is_empty()).to_le_bytes());
    data.extend_from_slice(extra);
    data
}

pub(super) fn compressed_mip_extra(compressed_size: usize) -> Vec<u8> {
    let mut extra = Vec::new();
    extra.extend_from_slice(&EXTRA_COMPRESSED_MIP_SIZE.to_le_bytes());
    extra.extend_from_slice(&8_u32.to_le_bytes());
    extra.extend_from_slice(&12_u32.to_le_bytes());
    extra.extend_from_slice(&1_u32.to_le_bytes());
    extra.extend_from_slice(&8_u32.to_le_bytes());
    extra.extend_from_slice(&1_u32.to_le_bytes());
    extra.extend_from_slice(
        &u32::try_from(compressed_size)
            .expect("compressed fixture size")
            .to_le_bytes(),
    );
    extra
}

pub(super) fn build_resource(data: &[u8], payload: &[u8]) -> Vec<u8> {
    let data_offset = 28_usize;
    let declared_size = data_offset + data.len();
    let mut resource = Vec::with_capacity(declared_size + payload.len());
    resource.extend_from_slice(
        &u32::try_from(declared_size)
            .expect("fixture resource size")
            .to_le_bytes(),
    );
    resource.extend_from_slice(&12_u16.to_le_bytes());
    resource.extend_from_slice(&1_u16.to_le_bytes());
    resource.extend_from_slice(&8_u32.to_le_bytes());
    resource.extend_from_slice(&1_u32.to_le_bytes());
    resource.extend_from_slice(b"DATA");
    resource.extend_from_slice(&8_u32.to_le_bytes());
    resource.extend_from_slice(
        &u32::try_from(data.len())
            .expect("fixture DATA size")
            .to_le_bytes(),
    );
    resource.extend_from_slice(data);
    resource.extend_from_slice(payload);
    resource
}

fn decode_png(bytes: &[u8]) -> Vec<u8> {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("read PNG header");
    let mut output = vec![0; reader.output_buffer_size().expect("PNG output bound")];
    let info = reader.next_frame(&mut output).expect("decode PNG");
    output.truncate(info.buffer_size());
    output
}
