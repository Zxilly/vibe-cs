use serde_json::{Value, json};

use super::{bounds::playable, glb::Writer};

fn unpack(bytes: &[u8]) -> (Value, &[u8]) {
    let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(&bytes[..4], b"glTF");
    assert_eq!(word(4), 2);
    assert_eq!(word(8), bytes.len());
    assert_eq!(&bytes[16..20], b"JSON");
    let end = 20 + word(12);
    assert_eq!(end % 4, 0);
    let doc: Value = serde_json::from_slice(&bytes[20..end]).unwrap();
    assert_eq!(&bytes[end + 4..end + 8], b"BIN\0");
    let bin = &bytes[end + 8..];
    assert_eq!(bin.len(), word(end));
    assert_eq!(doc["buffers"][0]["byteLength"], bin.len());
    (doc, bin)
}

#[test]
fn raw_coordinates_and_color_seams_survive_packing() {
    let mut writer = Writer::default();
    let a = ([-3.25, 1.5, 200.], [255, 0, 0, 255, 1, 2, 3, 4, 5, 6, 7, 8]);
    let b = ([2., 0., -1.], a.1);
    let c = ([9., 1., 0.], a.1);
    let blue = (a.0, [0, 0, 255, 255, 1, 2, 3, 4, 5, 6, 7, 8]);
    writer.triangle([a, b, c]);
    writer.triangle([blue, c, b]);
    writer.triangle([a, blue, b]);
    let (bytes, _) = writer.finish("fixture").unwrap();
    let (doc, bin) = unpack(&bytes);
    assert_eq!(doc["accessors"][0]["count"], 4);
    assert_eq!(doc["accessors"][0]["min"], json!([-3.25, 0., -1.]));
    assert_eq!(doc["accessors"][0]["max"], json!([9., 1.5, 200.]));
    assert_eq!(doc["accessors"][1]["normalized"], true);
    assert_eq!(doc["accessors"][4]["count"], 6);
    assert_eq!(doc["bufferViews"][1]["byteStride"], 12);
    assert_eq!(doc["accessors"][2]["byteOffset"], 4);
    assert_eq!(doc["accessors"][3]["byteOffset"], 8);
    assert_eq!(&bin[..12], a.0.map(f32::to_le_bytes).as_flattened());
    assert_eq!(&bin[48..60], &a.1);
    assert_eq!(&bin[84..96], &blue.1);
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
fn split_before_reserved_index_and_pad_odd_triangle_counts() {
    let mut writer = Writer::default();
    for i in 0..=u16::MAX / 3 {
        let x = f32::from(i);
        writer.triangle([[x, 0., 0.], [x, 1., 0.], [x, 0., 1.]].map(|v| (v, [255; 12])));
    }
    let (bytes, _) = writer.finish("fixture").unwrap();
    let (doc, bin) = unpack(&bytes);
    assert_eq!(doc["accessors"][0]["count"], 65535);
    assert_eq!(doc["accessors"][5]["count"], 3);
    assert_eq!(doc["meshes"][0]["primitives"][1]["indices"], 9);
    assert_eq!(&bin[bin.len() - 8..], &[0, 0, 1, 0, 2, 0, 0, 0]);
    for view in doc["bufferViews"].as_array().unwrap() {
        assert_eq!(view["byteOffset"].as_u64().unwrap() % 4, 0);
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
