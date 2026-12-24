//! In-memory, zero-depth scan lines with the layout used by HLAE.

use std::io::Write as _;

use flate2::{Compression, write::ZlibEncoder};

fn attribute(out: &mut Vec<u8>, name: &str, kind: &str, value: &[u8]) {
    write!(out, "{name}\0{kind}\0").unwrap();
    out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
    out.extend_from_slice(value);
}

/// Exercise bottom-up order and partial 16-line blocks with ZIP.
pub(super) fn depth_frame(width: u16, height: u16, zip: bool) -> Vec<u8> {
    let mut out = vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0];
    let mut channel = b"Z\0".to_vec();
    for field in [2_i32, 0, 1, 1] {
        channel.extend_from_slice(&field.to_le_bytes());
    }
    channel.push(0);
    attribute(&mut out, "channels", "chlist", &channel);
    attribute(
        &mut out,
        "compression",
        "compression",
        &[if zip { 3 } else { 0 }],
    );
    let window = [0, 0, i32::from(width) - 1, i32::from(height) - 1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect::<Vec<_>>();
    for name in ["dataWindow", "displayWindow"] {
        attribute(&mut out, name, "box2i", &window);
    }
    attribute(&mut out, "lineOrder", "lineOrder", &[u8::from(zip)]);
    attribute(&mut out, "pixelAspectRatio", "float", &1_f32.to_le_bytes());
    attribute(&mut out, "screenWindowCenter", "v2f", &[0; 8]);
    attribute(&mut out, "screenWindowWidth", "float", &1_f32.to_le_bytes());
    out.push(0);

    let table = out.len();
    let rows = if zip { 16 } else { 1 };
    let count = height.div_ceil(rows);
    out.resize(table + usize::from(count) * 8, 0);
    for block in 0..count {
        let index = if zip { count - 1 - block } else { block };
        let offset = table + usize::from(index) * 8;
        let position = out.len() as u64;
        out[offset..offset + 8].copy_from_slice(&position.to_le_bytes());
        let y = index * rows;
        let size = usize::from(width) * usize::from(rows.min(height - y)) * 4;
        let mut pixels = vec![0; size];
        if zip {
            // OpenEXR's delta predictor maps a zero plane to 0, 128, 128, ...
            let mut predicted = vec![128; size];
            predicted[0] = 0;
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(&predicted).unwrap();
            let packed = encoder.finish().unwrap();
            if packed.len() < size {
                pixels = packed;
            }
        }
        out.extend_from_slice(&i32::from(y).to_le_bytes());
        out.extend_from_slice(&u32::try_from(pixels.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&pixels);
    }
    out
}
