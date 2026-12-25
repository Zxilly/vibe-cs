use serde_json::{Value, json};

use super::{
    bounds::playable,
    gltf::Writer,
    textures::{self, Images, Kind},
};
use vibe_cs_source_assets::{Encoding, NativeMip, NativeTexture};

#[test]
fn texture_roles_preserve_linear_data_and_alpha() {
    let mip = NativeMip {
        width: 1,
        height: 1,
        data: vec![128, 128, 36, 123],
    };
    let pixel = textures::rgba(Encoding::Rgba8, &mip).unwrap()[0];
    assert_eq!(textures::byte(textures::linear(pixel[0])), 55);
    assert_eq!(textures::normal(pixel), [128, 128, 255, 36]);
    let mut images = Images::default();
    assert_eq!(images.add(0, Kind::Color), 0);
    assert_eq!(images.add(0, Kind::Color), 0);
    assert_eq!(images.add(0, Kind::Channel(3)), 1);
    let mut writer = Writer::default();
    images
        .write(
            &mut writer,
            &[NativeTexture {
                encoding: Encoding::Rgba8,
                linear: true,
                mips: vec![mip],
            }],
        )
        .unwrap();
    writer.primitives.push(json!({"attributes":{"POSITION":0}}));
    writer.compressed(&[1, 2, 3], 3, 12, false).unwrap();
    writer.compressed(&[4, 5], 3, 2, true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    writer.finish(dir.path(), "fixture", &json!({})).unwrap();
    let doc: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("scene.gltf")).unwrap()).unwrap();
    let bin = std::fs::read(dir.path().join("scene.glbuf")).unwrap();
    assert_eq!(doc["buffers"][0]["byteLength"], bin.len());
    let detail = std::fs::read(dir.path().join("detail.glbuf")).unwrap();
    assert_eq!(doc["buffers"][1]["byteLength"], detail.len());
    assert_eq!(doc["buffers"][2]["byteLength"], 44);
    for view in doc["bufferViews"].as_array().unwrap() {
        assert_eq!(view["byteOffset"].as_u64().unwrap() % 4, 0);
    }
    for (i, expected) in [vec![188, 188, 105, 123], vec![123]].iter().enumerate() {
        let view = &doc["bufferViews"][i];
        assert_eq!(view["buffer"], i);
        let bin = [&bin, &detail][i];
        let start = usize::try_from(view["byteOffset"].as_u64().unwrap()).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(&bin[start..]))
            .read_info()
            .unwrap();
        let mut result = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut result).unwrap();
        assert_eq!(&result, expected);
    }
}

#[test]
fn quality_index_round_trips_as_a_standalone_gzip_file() {
    let dir = tempfile::tempdir().unwrap();
    let quality = json!({
        "sceneRevision": "abc12345",
        "textures": [{"texture": 0, "uri": "hd-12345678.glbuf"}],
        "cells": [[0, 0, -16, 20, 512, 64, 0, -32, 0]]
    });
    super::write_quality(dir.path(), &quality).unwrap();
    let file = std::fs::File::open(dir.path().join("quality.json.gz")).unwrap();
    let decoded: Value = serde_json::from_reader(flate2::read::GzDecoder::new(file)).unwrap();
    assert_eq!(decoded, quality);
}

#[test]
fn sun_split_preserves_linear_radiance() {
    for rgb in [[0.; 3], [1., 4., 2.]] {
        let (color, intensity) = super::split_sun(rgb);
        assert!(color.into_iter().all(|v| (0.0..=1.0).contains(&v)));
        assert_eq!(
            color.map(|v| (v * intensity).to_bits()),
            rgb.map(f32::to_bits)
        );
    }
}

#[test]
fn nav_bounds_skip_kv3_and_reject_truncated_or_nonfinite_corners() {
    let mut data = vec![0; 136];
    data[..4].copy_from_slice(&0xfeed_face_u32.to_le_bytes());
    data[4] = 36;
    data[16..20].copy_from_slice(&0x4b56_3305_u32.to_le_bytes());
    data[64] = 9;
    data.extend([0; 9]);
    data.extend(3_u32.to_le_bytes());
    data.extend(
        [3., 2., 1., -1., 3., 4., 6., -8., 2.]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    data.extend(1_u32.to_le_bytes());
    let bounds = playable(&data).unwrap();
    assert_eq!(json!(bounds.min), json!([-1., -8., 1.]));
    assert_eq!(json!(bounds.max), json!([6., 3., 4.]));
    assert!(playable(&data[..155]).is_err());
    data[149..153].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(playable(&data).is_err());
}
