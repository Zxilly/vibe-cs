mod real_map;

use super::*;

// Reference vectors from meshoptimizer `demo/tests.cpp`, tag v1.0
// (73583c335e541c139821d0de2bf5f12960a04941), MIT. They were not produced by
// the decoder under test or by its companion encoder.
const VERTEX_V1: &[u8] = &[
    0xa1, 0xee, 0xaa, 0xee, 0x00, 0x4b, 0x4b, 0x4b, 0x00, 0x00, 0x4b, 0x00, 0x00, 0x7d, 0x7d, 0x7d,
    0x00, 0x00, 0x7d, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x62, 0x00, 0x62,
];
// Exercises every feature of the format; the stock encoder never emits it.
const VERTEX_V1_CUSTOM: &[u8] = &[
    0xa1, 0xd4, 0x94, 0xd4, 0x01, 0x0e, 0x00, 0x58, 0x57, 0x58, 0x02, 0x02, 0x12, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x58, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x0e, 0x00, 0x7d, 0x7d, 0x7d, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7d, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x62,
];
const VERTEX_V0: &[u8] = &[
    0xa0, 0x01, 0x3f, 0x00, 0x00, 0x00, 0x58, 0x57, 0x58, 0x01, 0x26, 0x00, 0x00, 0x00, 0x01, 0x0c,
    0x00, 0x00, 0x00, 0x58, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x3f, 0x00,
    0x00, 0x00, 0x17, 0x18, 0x17, 0x01, 0x26, 0x00, 0x00, 0x00, 0x01, 0x0c, 0x00, 0x00, 0x00, 0x17,
    0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00,
];
// Sixteen 4-byte vertices each: one with sparse groups, one with all four
// group widths.
const VERTEX_V0_MORE: &[u8] = &[
    0xa0, 0x00, 0x01, 0x2a, 0xaa, 0xaa, 0xaa, 0x02, 0x04, 0x44, 0x44, 0x44, 0x44, 0x44, 0x44, 0x44,
    0x03, 0x00, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00,
];
const VERTEX_V0_MODE_2: &[u8] = &[
    0xa0, 0x02, 0x08, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x02, 0x0a, 0xaa, 0xaa, 0xaa, 0xaa,
    0xaa, 0xaa, 0xaa, 0x02, 0x0c, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0x02, 0x0e, 0xee, 0xee,
    0xee, 0xee, 0xee, 0xee, 0xee, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00,
];
const INDEX_V0: &[u8] = &[
    0xe0, 0xf0, 0x10, 0xfe, 0xff, 0xf0, 0x0c, 0xff, 0x02, 0x02, 0x02, 0x00, 0x76, 0x87, 0x56, 0x67,
    0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
];
// Three u16 position, two u8 normal, two u16 texture coordinate values.
const VERTICES: [([u16; 3], [u8; 2], [u16; 2]); 4] = [
    ([0, 0, 0], [0, 0], [0, 0]),
    ([300, 0, 0], [0, 0], [500, 0]),
    ([0, 300, 0], [0, 0], [0, 500]),
    ([300, 300, 0], [0, 0], [500, 500]),
];
const INDEX_V1_TRICKY: &[u8] = &[
    0xe1, 0xf0, 0x10, 0xfe, 0x1f, 0x3d, 0x00, 0x0a, 0x00, 0x76, 0x87, 0x56, 0x67, 0x78, 0xa9, 0x86,
    0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
];
const INDICES_TRICKY: &[u32] = &[0, 1, 2, 2, 1, 3, 0, 1, 2, 2, 1, 5, 2, 1, 4];
const INDEX_V1_MORE: &[u8] = &[
    0xe1, 0xf0, 0x10, 0xfe, 0xff, 0xf0, 0x0c, 0xff, 0x02, 0x02, 0x02, 0x00, 0x76, 0x87, 0x56, 0x67,
    0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
];
const INDICES_MORE: &[u32] = &[0, 1, 2, 2, 1, 3, 4, 6, 5, 7, 8, 9];
const INDEX_V1_THREE_EDGES: &[u8] = &[
    0xe1, 0xf0, 0x20, 0x30, 0x40, 0x00, 0x76, 0x87, 0x56, 0x67, 0x78, 0xa9, 0x86, 0x65, 0x89, 0x68,
    0x98, 0x01, 0x69, 0x00, 0x00,
];
const INDICES_THREE_EDGES: &[u32] = &[0, 1, 2, 1, 0, 3, 2, 1, 4, 0, 2, 5];

pub(super) type Decode = fn(&[u8], usize, usize) -> Result<Vec<u8>>;

fn rejected_header(result: Result<Vec<u8>>) -> bool {
    matches!(result, Err(SourceAssetError::InvalidResource { message, .. })
        if message.contains("first byte"))
}

// (decoder, stream, element count, element size)
const STREAMS: [(Decode, &[u8], usize, usize); 5] = [
    (decode_meshopt_vertex_buffer, VERTEX_V1, 4, 12),
    (decode_meshopt_vertex_buffer, VERTEX_V1_CUSTOM, 4, 12),
    (decode_meshopt_index_buffer, INDEX_V1_TRICKY, 15, 2),
    (decode_meshopt_index_buffer, INDEX_V1_MORE, 12, 2),
    (decode_meshopt_index_buffer, INDEX_V1_THREE_EDGES, 12, 4),
];

#[test]
fn decodes_upstream_version_1_vertex_vectors() {
    let expected: Vec<u8> = VERTICES
        .iter()
        .flat_map(|(position, normal, uv)| {
            let mut record = Vec::new();
            record.extend(position.iter().flat_map(|value| value.to_le_bytes()));
            record.extend(normal);
            record.extend(uv.iter().flat_map(|value| value.to_le_bytes()));
            record
        })
        .collect();
    for stream in [VERTEX_V1, VERTEX_V1_CUSTOM] {
        assert_eq!(
            decode_meshopt_vertex_buffer(stream, 4, 12).unwrap(),
            expected
        );
    }
}

#[test]
fn decodes_upstream_version_0_vectors() {
    let decoded = decode_meshopt_vertex_buffer(VERTEX_V0, 4, 12).unwrap();
    assert_eq!(
        decoded,
        decode_meshopt_vertex_buffer(VERTEX_V1, 4, 12).unwrap()
    );
    // Byte `column` of vertex `row` is `row * (column + factor)`.
    for (stream, expected) in [
        (VERTEX_V0_MORE, [0, 1, 2, 8]),
        (VERTEX_V0_MODE_2, [4, 5, 6, 7]),
    ] {
        let expected: Vec<u8> = (0..16_u8)
            .flat_map(|row| expected.map(|step| row * step))
            .collect();
        assert_eq!(
            decode_meshopt_vertex_buffer(stream, 16, 4).unwrap(),
            expected
        );
    }
    for size in [2, 4] {
        let expected: Vec<u8> = INDICES_MORE
            .iter()
            .flat_map(|index| index.to_le_bytes().into_iter().take(size))
            .collect();
        assert_eq!(
            decode_meshopt_index_buffer(INDEX_V0, 12, size).unwrap(),
            expected
        );
    }
}

#[test]
fn decodes_upstream_version_1_index_vectors_at_both_widths() {
    for (stream, expected) in [
        (INDEX_V1_TRICKY, INDICES_TRICKY),
        (INDEX_V1_MORE, INDICES_MORE),
        (INDEX_V1_THREE_EDGES, INDICES_THREE_EDGES),
    ] {
        let narrow: Vec<u8> = expected
            .iter()
            .flat_map(|&index| u16::try_from(index).unwrap().to_le_bytes())
            .collect();
        let wide: Vec<u8> = expected
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect();
        assert_eq!(
            decode_meshopt_index_buffer(stream, expected.len(), 2).unwrap(),
            narrow
        );
        assert_eq!(
            decode_meshopt_index_buffer(stream, expected.len(), 4).unwrap(),
            wide
        );
    }
}

#[test]
fn rejects_other_versions_and_stream_kinds() {
    // Later versions, the index sequence codec, and swapped kinds.
    for header in [0xa2, 0xe0, 0xe1] {
        let mut stream = VERTEX_V1.to_vec();
        stream[0] = header;
        assert!(rejected_header(decode_meshopt_vertex_buffer(
            &stream, 4, 12
        )));
    }
    for header in [0xe2, 0xd1, 0xa0, 0xa1] {
        let mut stream = INDEX_V1_TRICKY.to_vec();
        stream[0] = header;
        assert!(rejected_header(decode_meshopt_index_buffer(&stream, 15, 2)));
    }
    assert!(rejected_header(decode_meshopt_vertex_buffer(&[], 4, 12)));
}

#[test]
fn rejects_impossible_layouts_and_unbounded_sizes() {
    for size in [0, 3, 10, 260] {
        assert!(
            decode_meshopt_vertex_buffer(VERTEX_V1, 4, size).is_err(),
            "{size}"
        );
    }
    for (count, size) in [(14, 2), (15, 0), (15, 3), (15, 8), (18, 2), (12, 2)] {
        assert!(
            decode_meshopt_index_buffer(INDEX_V1_TRICKY, count, size).is_err(),
            "{count} x {size}"
        );
    }
    for (decode, stream, _, size) in STREAMS {
        for count in [MAX_DECODED_BYTES, usize::MAX] {
            assert!(matches!(
                decode(stream, count, size),
                Err(SourceAssetError::LimitExceeded {
                    kind: "decoded mesh buffer",
                    ..
                })
            ));
        }
    }
}

#[test]
fn rejects_truncated_and_padded_streams() {
    for (decode, stream, count, size) in STREAMS {
        for length in 0..stream.len() {
            assert!(
                decode(&stream[..length], count, size).is_err(),
                "prefix {length}"
            );
        }
        let mut padded = stream.to_vec();
        padded.push(0);
        assert!(decode(&padded, count, size).is_err());
    }
}

#[test]
fn survives_every_single_byte_corruption() {
    // The codecs carry no checksum, so a corrupt stream may still decode;
    // it must never panic or change the output length.
    for (decode, stream, count, size) in STREAMS {
        let mut corrupt = stream.to_vec();
        for at in 0..stream.len() {
            for value in 0..=u8::MAX {
                corrupt[at] = value;
                if let Ok(decoded) = decode(&corrupt, count, size) {
                    assert_eq!(decoded.len(), count * size);
                }
            }
            corrupt[at] = stream[at];
        }
    }
}
