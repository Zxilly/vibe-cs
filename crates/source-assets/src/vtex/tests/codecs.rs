//! ZSTD levels, `YCoCg` colour and the linear flag, on textures built in code.
use super::{
    super::material::ycocg_to_rgb, build_resource, compressed_mip_extra, shaped_header,
    texture_header,
};
use crate::vtex::{VtexEncoding, decode_vtex_mip_chain};

/// `compressed_mip_extra` whose compression method is `method`.
fn mip_extra_with_method(compressed_size: usize, method: u32) -> Vec<u8> {
    let mut extra = compressed_mip_extra(compressed_size);
    extra[12..16].copy_from_slice(&method.to_le_bytes());
    extra
}

#[test]
fn decompresses_a_zstd_level_to_its_exact_size() {
    let red = [0x00, 0xf8, 0x00, 0x00, 0, 0, 0, 0];
    let large = red.repeat(16);
    let compressed = zstd::bulk::compress(&large, 19).expect("compress fixture");
    assert!(compressed.len() < large.len());
    let extra = mip_extra_with_method(compressed.len(), 2);
    let resource = build_resource(&texture_header(16, 16, 1, 1, &extra), &compressed);

    let chain = decode_vtex_mip_chain(&resource, 512).expect("ZSTD chain");
    assert_eq!(chain.encoding, VtexEncoding::Bc1);
    assert_eq!(chain.mips[0].data, large);

    // Bytes that are not a ZSTD frame are a decompression error, not a panic.
    let junk = build_resource(
        &texture_header(16, 16, 1, 1, &mip_extra_with_method(16, 2)),
        &[0xab; 16],
    );
    assert!(decode_vtex_mip_chain(&junk, 512).is_err());
    // Methods beyond ZSTD are refused.
    let unknown = build_resource(
        &texture_header(16, 16, 1, 1, &mip_extra_with_method(compressed.len(), 3)),
        &compressed,
    );
    assert!(decode_vtex_mip_chain(&unknown, 512).is_err());
}

#[test]
fn converts_ycocg_texels_to_rgb() {
    // Co = 136, Cg = 120, scale byte 8 (s = 2), Y = 100.
    let mut pixels = [136, 120, 8, 100, 128, 128, 0, 50];
    ycocg_to_rgb(&mut pixels);
    assert_eq!(pixels, [108, 96, 100, 255, 50, 50, 50, 255]);
}

#[test]
fn decodes_ycocg_dxt5_chains_to_rgba() {
    // Alpha 200 everywhere, colour endpoint 0 pure red (Co 255, Cg 0, scale 0).
    let block = [
        200, 200, 0, 0, 0, 0, 0, 0, 0x00, 0xf8, 0x00, 0x00, 0, 0, 0, 0,
    ];
    let plain = build_resource(&shaped_header([4, 4, 1], 2, 1, 0), &block);
    let plain = decode_vtex_mip_chain(&plain, 512).expect("DXT5 chain");
    assert_eq!(plain.encoding, VtexEncoding::Bc3);

    let ycocg = build_resource(&shaped_header([4, 4, 1], 2, 1, 1 << 8), &block);
    let chain = decode_vtex_mip_chain(&ycocg, 512).expect("YCoCg chain");
    assert_eq!(chain.encoding, VtexEncoding::Rgba8);
    // s = 1, Co = 127, Cg = -128, Y = 200.
    assert_eq!(chain.mips[0].data, [255, 72, 201, 255].repeat(16));

    // Only DXT5 carries YCoCg.
    let bc1 = build_resource(&shaped_header([4, 4, 1], 1, 1, 1 << 8), &block[8..]);
    assert!(decode_vtex_mip_chain(&bc1, 512).is_err());
}

#[test]
fn reports_the_linear_api_flag() {
    let texels = [10, 20, 30, 255].repeat(16);
    let srgb = build_resource(&shaped_header([4, 4, 1], 28, 1, 0), &texels);
    assert!(
        !decode_vtex_mip_chain(&srgb, 512)
            .expect("sRGB chain")
            .linear
    );
    let linear = build_resource(&shaped_header([4, 4, 1], 28, 1, 1 << 9), &texels);
    let chain = decode_vtex_mip_chain(&linear, 512).expect("linear chain");
    assert!(chain.linear);
    assert_eq!(chain.encoding, VtexEncoding::Rgba8);
}
