use crate::{Kv3Value, SourceAssetError, VpkArchive, test_support::light_texture};

use super::super::{
    EXTRA_SPRITE_SHEET, FLAG_CUBE_TEXTURE, FLAG_TEXTURE_ARRAY, FLAG_VOLUME_TEXTURE,
    FLAG_YCOCG_DXT5, TEXTURE_HEADER_LENGTH, TextureUse, VtexBlockFormat, VtexEncoding, VtexMip,
    decode_vtex_atlas_chain, decode_vtex_mask_chain, decode_vtex_mip_chain, lightmap_level,
    mask_chain, material::colour_conversion, material_chain, read_vtex_cube, read_vtex_lightmap,
    read_vtex_volume,
};
use super::{
    build_resource, compressed_mip_extra, decode_vtex_normal_roughness, display_rect_extra,
    shaped_header, strict, texture_header,
};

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
fn reads_no_level_larger_than_the_one_kept() {
    // Stored smallest first: the 8x2 BC7 level, then the 16x4 one.
    let payload = [[9_u8; 32].as_slice(), &(0..64).collect::<Vec<u8>>()].concat();
    let resource = build_resource(&texture_header(16, 4, 20, 2, &[]), &payload);
    let offset = resource.len() - payload.len();
    let head = &resource[..offset];
    for (max_edge, end) in [(8, offset + 32), (16, resource.len())] {
        assert_eq!(
            material_chain(
                head,
                resource.len(),
                strict(&resource, end),
                max_edge,
                TextureUse::Colour,
                false,
            )
            .unwrap(),
            decode_vtex_mip_chain(&resource, max_edge).unwrap()
        );
    }

    let low = [200, 10, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24];
    let payload = [low.as_slice(), &[0; 32]].concat();
    let resource = build_resource(&texture_header(8, 8, 27, 2, &[]), &payload);
    let offset = resource.len() - payload.len();
    assert_eq!(
        mask_chain(
            &resource[..offset],
            resource.len(),
            strict(&resource, offset + 8),
            4
        )
        .unwrap(),
        decode_vtex_mask_chain(&resource, 4).unwrap()
    );

    let payload = [(100..116).collect::<Vec<u8>>(), (0..64).collect()].concat();
    let header = shaped_header([8, 8, 1], 19, 2, FLAG_TEXTURE_ARRAY);
    let resource = build_resource(&header, &payload);
    let offset = resource.len() - payload.len();
    assert_eq!(
        lightmap_level(
            &resource[..offset],
            resource.len(),
            strict(&resource, offset + 16),
            7
        )
        .unwrap(),
        read_vtex_lightmap(&resource, 7).unwrap()
    );
}

#[test]
fn a_packaged_texture_is_read_in_part_but_damage_that_stops_it_still_fails() {
    use crate::{
        material::decode_compiled_texture,
        test_support::{TestEntry, TestLocation, write_vpk},
    };

    // A 128x128 BC7 texture whose 64x64 level ends past the first read.
    let payload = [vec![1_u8; 4096], vec![2; 16384]].concat();
    let resource = build_resource(&texture_header(128, 128, 20, 2, &[]), &payload);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("pak01_dir.vpk");
    write_vpk(
        &path,
        &[TestEntry::new(
            "materials/t.vtex_c",
            &[],
            &resource,
            TestLocation::Inline,
        )],
    );
    let decode = |max_edge| {
        let archive = VpkArchive::open(&path).unwrap();
        decode_compiled_texture(&[&archive], "materials/t.vtex", |head, length, read| {
            material_chain(head, length, read, max_edge, TextureUse::Colour, false)
        })
    };
    let kept = decode(64).unwrap();
    assert_eq!((kept.mips[0].width, kept.mips[0].data.len()), (64, 4096));
    assert_eq!(decode(128).unwrap().mips.len(), 2);

    let mut package = std::fs::read(&path).unwrap();
    let start = package.len() - resource.len();
    // Damage to a level that is not read goes unseen; read whole, it fails.
    package[start + resource.len() - 1] ^= 1;
    std::fs::write(&path, &package).unwrap();
    assert_eq!(decode(64).unwrap(), kept);
    assert!(matches!(
        decode(128),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
    // Damage that stops a part from decoding is reported as the package's.
    // The format code, 26 bytes into the DATA block at 28.
    package[start + 54] = 99;
    std::fs::write(&path, &package).unwrap();
    assert!(matches!(
        decode(64),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
    let archive = VpkArchive::open(&path).unwrap();
    assert!(matches!(
        decode_compiled_texture(&[&archive], "materials/missing.vtex", |_, _, _| Ok(())),
        Err(SourceAssetError::EntryNotFound(_))
    ));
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
    let cube = read_vtex_cube(&texture, 512).expect("cube");
    assert_eq!(cube.size, 8);
    assert_eq!(cube.levels, [vec![8; 6 * 64], vec![4; 6 * 16]]);
    assert_eq!(read_vtex_cube(&texture, 4).expect("cube").size, 4);
    assert!(read_vtex_cube(&texture, 2).is_err());
    // Another format, and a texture that is no cube.
    let other = light_texture(20, [4, 4, 1], FLAG_CUBE_TEXTURE, &[0; 96]);
    assert!(matches!(
        read_vtex_cube(&other, 512),
        Err(SourceAssetError::UnsupportedCompiledTextureFormat(20))
    ));
    let flat = light_texture(19, [4, 4, 1], 0, &[0; 16]);
    assert!(read_vtex_cube(&flat, 512).is_err());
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
fn filters_oversized_linear_textures_with_no_authored_preview_mip() {
    let mut blocks = [0u8; 16];
    blocks[0] = 40;
    blocks[8] = 160;
    let mask = build_resource(&texture_header(8, 4, 27, 1, &[]), &blocks);
    let levels = decode_vtex_mask_chain(&mask, 2).expect("BC4 without a small mip");
    assert_eq!(
        levels[0],
        VtexMip {
            width: 2,
            height: 1,
            data: vec![40, 160]
        }
    );
    assert_eq!(levels[1].data, [100]);

    let pixels: Vec<u8> = [[16, 128, 80, 255], [144, 96, 40, 255], [80, 64, 0, 255]].concat();
    let normal = build_resource(&texture_header(3, 1, 4, 1, &[]), &pixels);
    let chain = decode_vtex_normal_roughness(&normal, 1).expect("non-power-of-two normal");
    assert_eq!(chain.encoding, VtexEncoding::Rgba8);
    assert_eq!(chain.mips[0].data, [80, 96, 40, 255]);
    assert!(decode_vtex_normal_roughness(&normal, 0).is_err());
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
    for header in [&cube, &texture_header(4, 4, 2, 1, &sheet)] {
        assert!(decode_vtex_mip_chain(&build_resource(header, &block), 512).is_err());
    }
    // YCoCg DXT5 is converted to RGB for materials.
    assert!(decode_vtex_mip_chain(&build_resource(&ycocg, &block), 512).is_ok());
    // A sheet is read only for a material that steps through it; its other
    // faults still count.
    let atlas = build_resource(&texture_header(4, 4, 2, 1, &sheet), &block);
    assert!(decode_vtex_atlas_chain(&atlas, 512).is_ok());
    assert!(decode_vtex_atlas_chain(&build_resource(&ycocg, &block), 512).is_ok());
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
    assert!(
        colour_conversion(&converted, TextureUse::Colour, false)
            .expect("steps")
            .is_some()
    );
    let hemi = edit_info("Texture Compiler Version HemiOctIsoRoughness");
    assert!(
        colour_conversion(&hemi, TextureUse::Colour, false)
            .expect("steps")
            .is_some()
    );
    assert!(
        colour_conversion(&hemi, TextureUse::NormalRoughness, false)
            .expect("steps")
            .is_none()
    );
    assert!(
        colour_conversion(&converted, TextureUse::NormalRoughness, false)
            .expect("steps")
            .is_some()
    );
    let mapped = decode_vtex_normal_roughness(&normal, 512).expect("raw BC5 channels");
    assert_eq!(mapped.encoding, VtexEncoding::Rgba8);
    assert_eq!(mapped.mips[0].data.len(), 4 * 4 * 4);
    let plain = edit_info("Texture Compiler Version Mip Box");
    assert_eq!(
        colour_conversion(&plain, TextureUse::Colour, false).expect("steps"),
        None
    );
}
