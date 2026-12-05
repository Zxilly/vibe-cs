//! Texture resources built in code: no game bytes are involved.

use std::io::Cursor;

use super::{mips::colour_conversion, *};
use crate::{
    Kv3Value,
    test_support::{environment_maps, light_texture},
};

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
fn numbers_each_read_format_as_the_header_stores_it() {
    let mut read = 0;
    for byte in 0..=u8::MAX {
        match VtexFormat::try_from(byte) {
            Ok(format) => {
                assert_eq!(format as u8, byte);
                read += 1;
            }
            Err(error) => assert!(matches!(
                error,
                SourceAssetError::UnsupportedCompiledTextureFormat(stored) if stored == byte
            )),
        }
    }
    assert_eq!(read, 16);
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

/// Hands out exactly what is asked for, and notes how far that was.
struct Strict {
    bytes: Vec<u8>,
    furthest: usize,
}

impl TextureBytes for &mut Strict {
    fn total(&self) -> usize {
        self.bytes.len()
    }

    fn prefix(&mut self, length: usize) -> Result<&[u8]> {
        self.furthest = self.furthest.max(length);
        Ok(&self.bytes[..length])
    }
}

#[test]
fn reads_no_further_than_the_levels_it_keeps() {
    // 16x4 BC7 and 16x4 BC4, two levels each, stored smallest first.
    for (format, block) in [(20, 16), (27, 8)] {
        let large = (0_u8..).take(4 * block).collect::<Vec<_>>();
        let small = vec![9_u8; 2 * block];
        let payload = [small.as_slice(), &large].concat();
        let resource = build_resource(&texture_header(16, 4, format, 2, &[]), &payload);
        let decode = |source: &mut Strict, max_edge| {
            if format == 20 {
                decode_vtex_mip_chain(source, max_edge).map(|chain| chain.mips)
            } else {
                decode_vtex_mask_chain(source, max_edge).map(|chain| chain.mips)
            }
        };
        for (max_edge, read) in [(16, resource.len()), (8, resource.len() - large.len())] {
            let mut source = Strict {
                bytes: resource.clone(),
                furthest: 0,
            };
            let mips = decode(&mut source, max_edge).expect("levels");
            assert_eq!(source.furthest, read, "format {format}, edge {max_edge}");
            assert_eq!(
                mips,
                decode(
                    &mut Strict {
                        bytes: resource.clone(),
                        furthest: 0,
                    },
                    max_edge
                )
                .expect("levels")
            );
        }
        // The payload is still measured against the whole texture.
        let mut longer = Strict {
            bytes: [resource.as_slice(), &[0]].concat(),
            furthest: 0,
        };
        assert!(matches!(
            decode(&mut longer, 8),
            Err(SourceAssetError::InvalidCompiledTexture { .. })
        ));
    }
}

#[test]
fn reads_a_packaged_texture_only_as_far_as_its_kept_levels() {
    // 256x256 BC7 over two levels, larger than the first read.
    let large = vec![7_u8; 64 * 64 * 16];
    let small = vec![9_u8; 32 * 32 * 16];
    let payload = [small.as_slice(), &large].concat();
    let resource = build_resource(&texture_header(256, 256, 20, 2, &[]), &payload);
    let directory = tempfile::tempdir().expect("temp directory");
    let path = directory.path().join("pak01_dir.vpk");
    let name = "materials/a/b.vtex";
    crate::test_support::write_vpk(
        &path,
        &[crate::test_support::TestEntry::new(
            "materials/a/b.vtex_c",
            b"",
            &resource,
            crate::test_support::TestLocation::External(0),
        )],
    );
    let chunk = directory.path().join("pak01_000.vpk");
    let intact = std::fs::read(&chunk).expect("chunk");
    let package = crate::VpkArchive::open(&path).expect("package");
    let packages = [&package];
    let decode = |max_edge| {
        crate::material::decode_compiled_texture(&packages, name, |texture| {
            decode_vtex_mip_chain(texture, max_edge)
        })
    };
    // A lightmap is read the same way.
    let lightmap = |max_edge| {
        crate::material::decode_compiled_texture(&packages, name, |texture| {
            read_vtex_lightmap(texture, max_edge)
        })
    };

    // The last byte of the largest level rots: nothing that is read.
    let mut damaged = intact.clone();
    *damaged.last_mut().expect("payload") ^= 1;
    std::fs::write(&chunk, damaged).expect("damage");
    assert_eq!(
        decode(128).expect("smaller level"),
        decode_vtex_mip_chain(&resource, 128).expect("smaller level")
    );
    assert_eq!(
        lightmap(128).expect("smaller level"),
        read_vtex_lightmap(&resource, 128).expect("smaller level")
    );
    // A texture used whole is checked whole.
    assert!(matches!(
        decode(256),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
    assert!(matches!(
        lightmap(256),
        Err(SourceAssetError::CrcMismatch { .. })
    ));

    // Damage in what is read is told from a texture that cannot be used.
    let mut damaged = intact;
    damaged[28 + 26] = 99;
    std::fs::write(&chunk, damaged).expect("damage");
    assert!(matches!(
        decode(128),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
    assert!(matches!(
        lightmap(128),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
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
fn hands_on_mask_blocks_and_decodes_those_that_are_not_whole() {
    // Endpoints 200 and 10, with every 3 bit selector 0 or every one 1.
    let high = [200, 10, 0, 0, 0, 0, 0, 0];
    let low = [200, 10, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24];
    // The 4x4 level is stored first, then the four blocks of the 8x8 one.
    let payload = [low.as_slice(), &high.repeat(4)].concat();
    let resource = build_resource(&texture_header(8, 8, 27, 2, &[]), &payload);
    let chain = decode_vtex_mask_chain(&resource, 512).expect("mask chain");
    assert_eq!(chain.encoding, VtexMaskEncoding::Bc4);
    assert_eq!(
        chain.mips,
        [
            VtexMip {
                width: 8,
                height: 8,
                data: high.repeat(4),
            },
            VtexMip {
                width: 4,
                height: 4,
                data: low.to_vec(),
            },
        ]
    );

    // Two channels: red from the first half of each block, green from the
    // second.
    let both = [high.as_slice(), &low].concat();
    let resource = build_resource(&texture_header(4, 4, 21, 1, &[]), &both);
    let chain = decode_vtex_mask_chain(&resource, 512).expect("two channels");
    assert_eq!(chain.encoding, VtexMaskEncoding::Bc5);
    assert_eq!(chain.mips[0].data, both);

    // A 2x2 first level is not a whole block, so its texels are decoded.
    let resource = build_resource(&texture_header(2, 2, 27, 1, &[]), &low);
    let chain = decode_vtex_mask_chain(&resource, 512).expect("small mask");
    assert_eq!(chain.encoding, VtexMaskEncoding::R8);
    assert_eq!(chain.mips[0].data, vec![10; 4]);
    let resource = build_resource(&texture_header(2, 2, 21, 1, &[]), &both);
    let chain = decode_vtex_mask_chain(&resource, 512).expect("small two channels");
    assert_eq!(chain.encoding, VtexMaskEncoding::Rg8);
    assert_eq!(chain.mips[0].data, [200, 10].repeat(4));

    assert!(matches!(
        decode_vtex_mip_chain(&resource, 512),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(21))
    ));
    let colour = build_resource(&texture_header(4, 4, 1, 1, &[]), &[0; 8]);
    assert!(matches!(
        decode_vtex_mask_chain(&colour, 512),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(1))
    ));
}

/// `texture_header` arranged by `flags`, with `depth` slices.
fn shaped_header(size: [u16; 3], format: u8, mip_levels: u8, flags: u16) -> Vec<u8> {
    let mut header = texture_header(size[0], size[1], format, mip_levels, &[]);
    header[2..4].copy_from_slice(&flags.to_le_bytes());
    header[24..26].copy_from_slice(&size[2].to_le_bytes());
    header
}

#[test]
fn reads_the_largest_lightmap_level_that_fits() {
    // An 8x8 BC6H array of one layer: four blocks after one, smallest first.
    let small: Vec<u8> = (100..116).collect();
    let large: Vec<u8> = (0..64).collect();
    let payload = [small.as_slice(), &large].concat();
    let header = shaped_header([8, 8, 1], 19, 2, FLAG_TEXTURE_ARRAY);
    let resource = build_resource(&header, &payload);

    let level = read_vtex_lightmap(&resource, 4096).expect("whole");
    assert_eq!(
        (level.format, level.width, level.height, level.depth),
        (VtexBlockFormat::Bc6h, 8, 8, 1)
    );
    assert_eq!(level.data, large);
    let lower = read_vtex_lightmap(&resource, 7).expect("smaller");
    assert_eq!((lower.width, lower.height, lower.data), (4, 4, small));
    // The larger level that is not kept is not read.
    let mut source = Strict {
        bytes: resource.clone(),
        furthest: 0,
    };
    read_vtex_lightmap(&mut source, 7).expect("smaller");
    assert_eq!(source.furthest, resource.len() - large.len());
    assert!(matches!(
        read_vtex_lightmap(&resource, 3),
        Err(SourceAssetError::LimitExceeded { actual: 4, .. })
    ));
    // A truncated payload is not read short.
    assert!(read_vtex_lightmap(&resource[..resource.len() - 1], 4096).is_err());
    // The material path still refuses an array.
    assert!(decode_vtex_mip_chain(&resource, 512).is_err());

    for (format, expected, length) in [
        (27, VtexBlockFormat::Bc4, 8),
        (20, VtexBlockFormat::Bc7, 16),
        (21, VtexBlockFormat::Bc5, 16),
    ] {
        let header = shaped_header([4, 4, 1], format, 1, 0);
        let level =
            read_vtex_lightmap(&build_resource(&header, &vec![7; length]), 4096).expect("format");
        assert_eq!((level.format, level.data.len()), (expected, length));
    }
    let colour = build_resource(&shaped_header([4, 4, 1], 1, 1, 0), &[0; 8]);
    assert!(matches!(
        read_vtex_lightmap(&colour, 4096),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(1))
    ));
    let cube = shaped_header([4, 4, 1], 19, 1, FLAG_CUBE_TEXTURE);
    assert!(read_vtex_lightmap(&build_resource(&cube, &[0; 16]), 4096).is_err());
}

#[test]
fn reads_the_cube_levels_within_the_edge_limit_down_to_one_block() {
    // An 8x8 cube with levels of 8, 4, 2 and 1 texels, stored smallest
    // first, each level six faces of BC6H blocks.
    let sizes = [1, 2, 4, 8_u32];
    let payload = sizes
        .iter()
        .flat_map(|&edge| {
            let blocks = edge.div_ceil(4).pow(2) as usize;
            vec![u8::try_from(edge).unwrap(); 6 * blocks * 16]
        })
        .collect::<Vec<_>>();
    let mut texture = light_texture(19, [8, 8, 1], FLAG_CUBE_TEXTURE, &payload);
    // The level count follows the format byte in the header.
    let header = texture.len() - payload.len() - TEXTURE_HEADER_LENGTH;
    texture[header + 27] = 4;
    let cube = read_vtex_cube(&texture, 0, 512).expect("cube");
    assert_eq!(
        (cube.format, cube.source_size, cube.size),
        (VtexCubeFormat::Bc6h, 8, 8)
    );
    assert_eq!(cube.levels, [vec![8; 6 * 64], vec![4; 6 * 16]]);
    let smaller = read_vtex_cube(&texture, 0, 4).expect("cube");
    assert_eq!((smaller.source_size, smaller.size), (8, 4));
    assert!(read_vtex_cube(&texture, 0, 2).is_err());
    // An LDR sky: DXT1 blocks of eight bytes.
    let ldr = light_texture(1, [4, 4, 1], FLAG_CUBE_TEXTURE, &[5; 48]);
    let ldr = read_vtex_cube(&ldr, 0, 512).expect("DXT1 cube");
    assert_eq!(
        (ldr.format, ldr.levels),
        (VtexCubeFormat::Bc1, vec![vec![5; 48]])
    );
    // Another format, and a texture that is no cube.
    let other = light_texture(20, [4, 4, 1], FLAG_CUBE_TEXTURE, &[0; 96]);
    assert!(matches!(
        read_vtex_cube(&other, 0, 512),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(20))
    ));
    let flat = light_texture(19, [4, 4, 1], 0, &[0; 16]);
    assert!(read_vtex_cube(&flat, 0, 512).is_err());
}

#[test]
fn reads_one_cube_of_an_array_with_its_radiance() {
    let radiance = (0..81_u8).map(f32::from).collect::<Vec<_>>();
    let maps = environment_maps(3, &radiance);
    let cube = read_vtex_cube(&maps, 1, 512).expect("second cube");
    assert_eq!((cube.format, cube.size), (VtexCubeFormat::Bc6h, 4));
    assert_eq!(cube.levels, [vec![1; 96]]);
    let coefficients = cube.radiance.expect("radiance");
    assert_eq!((coefficients[0], coefficients[26]), (27.0, 53.0));
    assert!(read_vtex_cube(&maps, 3, 512).is_err());
    // Too few coefficients for the cube: none.
    let short = environment_maps(3, &radiance[..60]);
    assert_eq!(
        read_vtex_cube(&short, 2, 512).expect("third cube").radiance,
        None
    );
}

#[test]
fn reads_every_slice_of_a_volume() {
    // Three slices of one BC7 block each.
    let slices = [[1_u8; 16], [2; 16], [3; 16]].concat();
    let header = shaped_header([4, 4, 3], 20, 1, FLAG_VOLUME_TEXTURE);
    let volume = read_vtex_volume(&build_resource(&header, &slices), usize::MAX).expect("volume");
    assert_eq!((volume.width, volume.height, volume.depth), (4, 4, 3));
    assert_eq!(volume.data, slices);

    // One LZ4 block holds all the slices of a level.
    let compressed = lz4_flex::block::compress(&slices);
    assert!(compressed.len() < slices.len());
    let mut header = texture_header(4, 4, 20, 1, &compressed_mip_extra(compressed.len()));
    header[2..4].copy_from_slice(&FLAG_VOLUME_TEXTURE.to_le_bytes());
    header[24..26].copy_from_slice(&3_u16.to_le_bytes());
    let resource = build_resource(&header, &compressed);
    assert_eq!(
        read_vtex_volume(&resource, usize::MAX)
            .expect("LZ4 volume")
            .data,
        slices
    );
    assert!(read_vtex_lightmap(&resource, 4096).is_err());

    let flat = build_resource(&shaped_header([4, 4, 1], 20, 1, 0), &[0; 16]);
    assert!(read_vtex_volume(&flat, usize::MAX).is_err());
}

#[test]
fn keeps_stored_size_for_constant_display_rectangles_and_refuses_padding() {
    let block = [0_u8; 8];
    let constant = build_resource(
        &texture_header(4, 4, 1, 1, &display_rect_extra(1, 1)),
        &block,
    );
    let chain = decode_vtex_mip_chain(&constant, 512).expect("constant");
    assert_eq!((chain.mips[0].width, chain.mips[0].height), (4, 4));

    // A rectangle larger than the stored size is the source image's.
    let halved = build_resource(
        &texture_header(4, 4, 1, 1, &display_rect_extra(8, 8)),
        &block,
    );
    assert!(decode_vtex_mip_chain(&halved, 512).is_ok());

    let padded = build_resource(
        &texture_header(4, 4, 1, 1, &display_rect_extra(3, 2)),
        &block,
    );
    assert!(decode_vtex_mip_chain(&padded, 512).is_err());
}

#[test]
fn refuses_textures_that_are_not_plain_colour() {
    let block = [0_u8; 16];
    let mut ycocg = texture_header(4, 4, 2, 1, &[]);
    ycocg[2..4].copy_from_slice(&FLAG_YCOCG_DXT5.to_le_bytes());
    let mut cube = texture_header(4, 4, 2, 1, &[]);
    cube[2..4].copy_from_slice(&FLAG_CUBE_TEXTURE.to_le_bytes());
    let mut sheet = display_rect_extra(4, 4);
    sheet[..4].copy_from_slice(&EXTRA_SPRITE_SHEET.to_le_bytes());
    for header in [&ycocg, &cube, &texture_header(4, 4, 2, 1, &sheet)] {
        assert!(decode_vtex_mip_chain(&build_resource(header, &block), 512).is_err());
    }
    // A sheet is read only for a material that steps through it; its other
    // faults still count.
    let atlas = build_resource(&texture_header(4, 4, 2, 1, &sheet), &block);
    assert!(decode_vtex_atlas_chain(&atlas, 512).is_ok());
    assert!(decode_vtex_atlas_chain(&build_resource(&ycocg, &block), 512).is_err());
    // Two-channel block formats are normal maps, never colour.
    let normal = build_resource(&texture_header(4, 4, 21, 1, &[]), &block);
    assert!(matches!(
        decode_vtex_mip_chain(&normal, 512),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(21))
    ));

    let edit_info = |step: &str| {
        Kv3Value::Object(
            [(
                "m_SpecialDependencies".to_owned(),
                Kv3Value::Array(vec![Kv3Value::Object(
                    [("m_String".to_owned(), Kv3Value::String(step.to_owned()))].into(),
                )]),
            )]
            .into(),
        )
    };
    let converted = edit_info("Texture Compiler Version Image YCoCg Conversion");
    assert!(colour_conversion(&converted).expect("steps").is_some());
    let plain = edit_info("Texture Compiler Version Mip Box");
    assert_eq!(colour_conversion(&plain).expect("steps"), None);
}

fn display_rect_extra(width: u16, height: u16) -> Vec<u8> {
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

fn texture_header(width: u16, height: u16, format: u8, mip_levels: u8, extra: &[u8]) -> Vec<u8> {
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

fn compressed_mip_extra(compressed_size: usize) -> Vec<u8> {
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

fn build_resource(data: &[u8], payload: &[u8]) -> Vec<u8> {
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
