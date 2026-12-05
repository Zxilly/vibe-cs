//! Model meshes and buffers built in code: no game bytes are involved.

use super::{
    super::tests::{Block, CORNERS, buffer, draw_call, input, model, with_buffers},
    *,
};
use crate::{
    SourceAssetError,
    test_support::kv3::{floats, int, list, object, with},
};

#[test]
fn picks_the_most_detailed_populated_level() {
    assert!(in_lowest_level(1, 0b111));
    assert!(!in_lowest_level(0b110, 0b111));
    // An empty level 0 makes level 1 the most detailed one.
    assert!(in_lowest_level(0b010, 0b110));
    assert!(!in_lowest_level(0b100, 0b110));
    assert!(in_lowest_level(255, 255));
}

#[test]
fn reads_only_referenced_vertices_through_offsets_and_split_streams() {
    let call = with(draw_call("a.vmat"), "m_vTintColor", floats([0.0, 1.0, 0.5]));
    let call = with(call, "m_flAlpha", Kv3Value::Float(0.25));
    let read = model(vec![call]).read().unwrap();
    let draw = &read.meshes[0].draws[0];
    assert_eq!(draw.positions, CORNERS);
    assert_eq!(draw.triangles, [[0, 1, 2]]);
    let uvs = [2.0, 3.0, 4.0].map(|vertex| [vertex / 32767.0, -1.0]);
    assert_eq!(draw.uvs, uvs);
    assert!(draw.has_uv);
    // The draw call colour is linear; 0.5 is about 0.735 in sRGB.
    assert!((draw.tint[2] - 0.735).abs() < 1e-3, "{:?}", draw.tint);
    assert_eq!([draw.tint[0], draw.tint[3]], [0.0, 0.25]);
}

#[test]
fn reads_float_half_and_unsigned_normalised_coordinates() {
    let shorts = |values: [u16; 2]| values.into_iter().flat_map(u16::to_le_bytes).collect();
    for (format, stride, bytes, expected) in [
        (
            16,
            8,
            [0.25_f32, 2.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
            [0.25, 2.0],
        ),
        (34, 4, shorts([0x3400, 0x4000]), [0.25, 2.0]),
        (35, 4, shorts([0x4000, 0xffff]), [16_384.0 / 65_535.0, 1.0]),
    ] {
        let mut fixture = model(vec![draw_call("a.vmat")]);
        fixture.blocks.0[2] = Block::Raw(bytes.repeat(5));
        let records = vec![
            buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
            buffer(
                2,
                5,
                stride,
                vec![
                    input("TEXCOORD", 0, format, 0),
                    input("TEXCOORD", 1, format, 0),
                ],
            ),
        ];
        let read = with_buffers(fixture, records).read().unwrap();
        let draw = &read.meshes[0].draws[0];
        assert_eq!(draw.uvs, [expected; 3], "format {format}");
        // Both sets take the same layouts.
        assert_eq!(draw.second_uvs, [expected; 3], "format {format}");
    }
}

#[test]
fn reads_raw_buffers_that_hold_more_bytes_than_their_elements() {
    let stored = Stored {
        count: 12,
        stride: 2,
        inputs: Vec::new(),
        packing: Packing::Raw,
        bytes: &[7; 27],
    };
    assert_eq!(Buffer::read(&stored, false).unwrap().bytes, [7; 24]);
    let short = Stored {
        bytes: &[7; 23],
        ..stored
    };
    assert!(Buffer::read(&short, false).is_err());

    let mut padded = model(vec![draw_call("a.vmat")]);
    let Block::Raw(positions) = &mut padded.blocks.0[1] else {
        panic!("raw positions");
    };
    positions.extend([0; 4]);
    assert_eq!(padded.read().unwrap().meshes[0].draws[0].positions, CORNERS);
}

/// The normals the fixture's one draw reads when vertices 2, 3 and 4 of a
/// NORMAL stream in `format` hold `elements`.
fn normals(format: i64, elements: [Vec<u8>; 3]) -> Vec<[f32; 3]> {
    let stride = elements[0].len();
    let mut fixture = model(vec![draw_call("a.vmat")]);
    let mut bytes = vec![0; stride * 2];
    bytes.extend(elements.into_iter().flatten());
    fixture.blocks.0[2] = Block::Raw(bytes);
    let records = vec![
        buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
        buffer(
            2,
            5,
            i64::try_from(stride).unwrap(),
            vec![input("normal", 0, format, 0)],
        ),
    ];
    let read = with_buffers(fixture, records).read().unwrap();
    read.meshes[0].draws[0].normals.clone()
}

fn assert_directions(actual: &[[f32; 3]], expected: [[f32; 3]; 3]) {
    assert_eq!(actual.len(), 3, "{actual:?}");
    for (actual, expected) in actual.iter().zip(expected) {
        let off = (0..3).map(|axis| (actual[axis] - expected[axis]).abs());
        assert!(off.fold(0.0, f32::max) < 2e-3, "{actual:?} {expected:?}");
    }
}

#[test]
fn reads_normals_in_every_layout_cs2_stores() {
    let floats = |normal: [f32; 3]| normal.into_iter().flat_map(f32::to_le_bytes).collect();
    assert_directions(
        &normals(
            6,
            [[0.0, 3.0, 4.0], [0.0, 0.0, -2.0], [1.0, 0.0, 0.0]].map(floats),
        ),
        [[0.0, 0.6, 0.8], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]],
    );
    // Version 1: z's sign in the top bit of x, |x| and |y| in six bits after
    // the signs of x and y.
    let bytes = |x: u8, y: u8| vec![x, y, 0, 0];
    assert_directions(
        &normals(28, [bytes(192, 192), bytes(63, 192), bytes(255, 192)]),
        [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]],
    );
    // Version 2: octahedral x in bits 12-21 and y in 22-31.
    let frame = |x: u32, y: u32| ((y << 22) | (x << 12) | 0x7ff).to_le_bytes().to_vec();
    assert_directions(
        &normals(42, [frame(512, 512), frame(1023, 1023), frame(1023, 511)]),
        [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]],
    );
    let lengths = normals(
        42,
        std::array::from_fn(|v| frame(u32::try_from(v).unwrap() * 300, 700)),
    );
    for normal in lengths {
        let length = normal.iter().map(|part| part * part).sum::<f32>().sqrt();
        assert!((length - 1.0).abs() < 1e-5, "{normal:?}");
    }
}

#[test]
fn leaves_draws_whose_normals_are_unreadable_to_their_faces() {
    let floats = |normal: [f32; 3]| normal.into_iter().flat_map(f32::to_le_bytes).collect();
    let none: [[f32; 3]; 0] = [];
    let zero = [[0.0, 0.0, 1.0], [0.0; 3], [1.0, 0.0, 0.0]].map(floats);
    assert_eq!(normals(6, zero), none);
    let infinite = [[0.0, 0.0, 1.0], [f32::INFINITY, 0.0, 0.0], [1.0, 0.0, 0.0]].map(floats);
    assert_eq!(normals(6, infinite), none);
    // R16G16B16A16_FLOAT is no layout CS2 stores normals in.
    assert_eq!(normals(10, std::array::from_fn(|_| vec![0; 8])), none);
}

#[test]
fn rejects_draws_that_reach_outside_their_buffers() {
    for (name, value) in [
        // Index 2 is then outside the draw's two vertices.
        ("m_nVertexCount", 2),
        ("m_nBaseVertex", 3),
        ("m_nStartIndex", 4),
        ("m_nIndexCount", 2),
    ] {
        let call = with(draw_call("a.vmat"), name, int(value));
        assert!(model(vec![call]).read().is_err(), "{name}={value}");
    }
    let mut truncated = model(vec![draw_call("a.vmat")]);
    truncated.blocks.0[1] = Block::Raw(vec![0; 59]);
    assert!(truncated.read().is_err());
}

#[test]
fn rejects_buffers_whose_counts_are_not_backed_by_bytes() {
    // An empty element would let any count pass against an empty block, and the
    // draw would then allocate for that many vertices.
    let call = with(draw_call("a.vmat"), "m_nVertexCount", int(1 << 60));
    let fixture = model(vec![call]);
    let mut empty = with_buffers(
        fixture.clone(),
        vec![
            buffer(1, 1 << 60, 0, vec![input("POSITION", 0, 6, 0)]),
            buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
        ],
    );
    empty.blocks.0[1] = Block::Raw(Vec::new());
    assert!(empty.read().is_err());

    // A position must fit its element.
    let narrow = with_buffers(
        model(vec![draw_call("a.vmat")]),
        vec![
            buffer(1, 5, 12, vec![input("POSITION", 0, 6, 4)]),
            buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
        ],
    );
    assert!(narrow.read().is_err());
}

#[test]
fn bounds_the_triangles_that_one_model_may_decode() {
    // Each call alone is within the limit; together they are not.
    let half = int(i64::try_from(MAX_TRIANGLES / 2 + 1).unwrap() * 3);
    let call = with(draw_call("a.vmat"), "m_nIndexCount", half);
    assert!(matches!(
        model(vec![call.clone(), call]).read(),
        Err(SourceAssetError::LimitExceeded {
            kind: "map render triangle count",
            ..
        })
    ));
}

#[test]
fn keeps_the_most_detailed_meshes() {
    let mut fixture = model(vec![draw_call("a.vmat")]);
    fixture.data = object([("m_refLODGroupMasks", list([int(2)]))]);
    assert_eq!(fixture.read().unwrap().meshes.len(), 1);
    // Mesh 0 is only the coarser level once another mesh fills level 0.
    fixture.data = object([("m_refLODGroupMasks", list([int(2), int(1)]))]);
    assert!(fixture.read().unwrap().meshes.is_empty());
}

#[test]
fn reads_the_buffers_of_a_binary_block_like_described_ones() {
    let described = model(vec![draw_call("a.vmat")]);
    let raw = |index: usize| match &described.blocks.0[index] {
        Block::Raw(bytes) => bytes.clone(),
        Block::Tree(_) => panic!("raw block"),
    };
    let block = crate::test_support::mbuf(
        &[
            (5, 12, &[("POSITION", 0, 6, 0)], &raw(1)),
            (
                5,
                4,
                &[("texcoord", 3, 35, 0), ("TEXCOORD", 0, 37, 0)],
                &raw(2),
            ),
        ],
        &[(6, 2, &[], &raw(3))],
    );
    let mut binary = described.clone();
    binary.control = object([(
        "embedded_meshes",
        list([object([
            ("mesh_index", int(0)),
            ("data_block", int(0)),
            ("vbib_block", int(1)),
        ])]),
    )]);
    binary.blocks.0[1] = Block::Raw(block);
    let read = binary.read().unwrap();
    let expected = described.read().unwrap();
    let draws = |model: &Model| {
        let draw = &model.meshes[0].draws[0];
        (
            draw.positions.clone(),
            draw.uvs.clone(),
            draw.triangles.clone(),
        )
    };
    assert_eq!(draws(&read), draws(&expected));
    assert!(!read.meshes[0].skinned && !expected.meshes[0].skinned);
}

#[test]
fn reads_semantic_names_stored_as_padded_characters() {
    let mut characters = b"POSITION".to_vec();
    characters.resize(32, 0);
    let position = with(
        input("", 0, 6, 0),
        "m_pSemanticName",
        Kv3Value::Blob(characters),
    );
    let records = vec![
        buffer(1, 5, 12, vec![position]),
        buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
    ];
    let read = with_buffers(model(vec![draw_call("a.vmat")]), records)
        .read()
        .unwrap();
    assert_eq!(read.meshes[0].draws[0].positions, CORNERS);
}

#[test]
fn marks_meshes_whose_vertices_name_bones() {
    let mut fixture = model(vec![draw_call("a.vmat")]);
    fixture = with_buffers(
        fixture,
        vec![
            buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
            buffer(2, 5, 4, vec![input("BlendIndices", 0, 30, 0)]),
        ],
    );
    assert!(fixture.read().unwrap().meshes[0].skinned);
}
