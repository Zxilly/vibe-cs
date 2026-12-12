use super::*;
use crate::map_render::tests::draw_call;

#[test]
fn scalar_texcoord2_follows_the_skinned_draw_vertex_remap() {
    let vertices = [16.0_f32, 16.0, 0.125, 0.0, 0.75]
        .into_iter()
        .flat_map(|curvature| [0.0, 0.0, 1.0, curvature])
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let indices = [7u16, 7, 7, 2, 0, 1].map(u16::to_le_bytes).concat();
    let stored = |bytes, count, stride, inputs| Stored {
        count,
        stride,
        inputs,
        packing: super::super::buffers::Packing::Raw,
        bytes,
    };
    let input = |semantic: &str, index, format, offset| Input {
        semantic: semantic.to_owned(),
        index,
        format,
        offset,
    };
    let mut buffers = Buffers::new(
        vec![
            stored(
                &vertices[..],
                5,
                16,
                vec![input("POSITION", 0, R32G32B32_FLOAT, 0)],
            ),
            stored(
                &vertices[..],
                5,
                16,
                vec![input("TEXCOORD", 2, R32_FLOAT, 12)],
            ),
        ],
        vec![stored(&indices[..], 6, 2, Vec::new())],
    );
    let call = draw_call("head.vmat");
    let skinned = buffers.draw(&call, Skinning::Read).unwrap();
    assert_eq!(skinned.sss_curvatures, [0.75, 0.125, 0.0]);
    assert_eq!(skinned.second_uvs, [] as [[f32; 2]; 0]);
    let prop = buffers.draw(&call, Skinning::Ignored).unwrap();
    assert_eq!(prop.sss_curvatures, [] as [f32; 0]);
}

#[test]
fn unpacks_the_normal_bits_without_reading_the_tangent() {
    let packed = (0x3ffu32 << 22) | (0x3ff << 12) | 0xa55;
    let bytes = packed.to_le_bytes();
    let buffer = Buffer {
        bytes: std::borrow::Cow::Borrowed(&bytes),
        count: 1,
        stride: 4,
    };
    let decoded = AttributeReader {
        buffer: &buffer,
        offset: 0,
        format: R32_UINT,
    }
    .normal(0)
    .unwrap();
    assert_eq!(
        decoded.map(f32::to_bits),
        [0.0f32, 0.0, -1.0].map(f32::to_bits)
    );
}
