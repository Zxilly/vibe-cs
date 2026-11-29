//! meshoptimizer vertex and triangle-index streams, as stored in the `MVTX` and
//! `MIDX` blocks of compiled Source 2 models.
//!
//! Decoding is delegated to `meshoptimizer-rs` (MIT), a pure-Rust port built
//! without its default `simd` feature, which removes its only `unsafe` code.
//! This module adds what that crate leaves to its caller: only codec versions 0
//! and 1, which CS2 ships, are accepted, and the decoded size is bounded before
//! anything is allocated. A buffer whose metadata says it is not compressed is
//! already raw and must not be passed here.
//!
//! The upstream test vectors below are covered by
//! ../licenses/meshoptimizer-MIT.txt.
use meshoptimizer_rs::{Workspace, codec};

use crate::{Result, SourceAssetError};

// The first byte of a stream: its kind and, in the low half, its version.
// Older models keep version 0.
const VERTEX_HEADERS: [u8; 2] = [0xa0, 0xa1];
const INDEX_HEADERS: [u8; 2] = [0xe0, 0xe1];

// Zero-filled vertex planes expand far beyond their encoded length, so the
// stream size alone does not bound the output. The largest buffer in the
// de_mirage map models is under 2 MiB.
const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;

fn invalid(message: String) -> SourceAssetError {
    SourceAssetError::InvalidResource { offset: 0, message }
}

fn admit(encoded: &[u8], headers: [u8; 2], count: usize, size: usize) -> Result<()> {
    if !encoded.first().is_some_and(|first| headers.contains(first)) {
        return Err(invalid(format!(
            "not a version 0 or 1 meshopt stream of the expected kind (first byte {:02x?})",
            encoded.first()
        )));
    }
    let bytes = count.saturating_mul(size);
    if bytes > MAX_DECODED_BYTES {
        return Err(SourceAssetError::LimitExceeded {
            kind: "decoded mesh buffer",
            actual: bytes as u64,
            limit: MAX_DECODED_BYTES as u64,
        });
    }
    Ok(())
}

fn corrupt(error: meshoptimizer_rs::Error) -> SourceAssetError {
    invalid(format!("invalid meshopt stream: {error}"))
}

/// Decodes `vertex_count` records of `vertex_size` bytes each. The size must be
/// a multiple of 4 no larger than 256. The result is
/// `vertex_count * vertex_size` bytes in the buffer's own input layout.
pub(crate) fn decode_meshopt_vertex_buffer(
    encoded: &[u8],
    vertex_count: usize,
    vertex_size: usize,
) -> Result<Vec<u8>> {
    admit(encoded, VERTEX_HEADERS, vertex_count, vertex_size)?;
    codec::decode_vertex_buffer(
        vertex_count,
        vertex_size,
        encoded,
        &mut Workspace::default(),
    )
    .map_err(corrupt)
}

/// Decodes a triangle list of `index_count` little-endian indices that are
/// `index_size` (2 or 4) bytes wide. Index values are not range checked: the
/// caller compares them with its vertex count.
pub(crate) fn decode_meshopt_index_buffer(
    encoded: &[u8],
    index_count: usize,
    index_size: usize,
) -> Result<Vec<u8>> {
    admit(encoded, INDEX_HEADERS, index_count, index_size)?;
    codec::decode_index_buffer(index_count, index_size, encoded, &mut Workspace::default())
        .map_err(corrupt)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference vectors from meshoptimizer `demo/tests.cpp`, tag v1.0
    // (73583c335e541c139821d0de2bf5f12960a04941), MIT. They were not produced by
    // the decoder under test or by its companion encoder.
    const VERTEX_V1: &[u8] = &[
        0xa1, 0xee, 0xaa, 0xee, 0x00, 0x4b, 0x4b, 0x4b, 0x00, 0x00, 0x4b, 0x00, 0x00, 0x7d, 0x7d,
        0x7d, 0x00, 0x00, 0x7d, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x62, 0x00, 0x62,
    ];
    // Exercises every feature of the format; the stock encoder never emits it.
    const VERTEX_V1_CUSTOM: &[u8] = &[
        0xa1, 0xd4, 0x94, 0xd4, 0x01, 0x0e, 0x00, 0x58, 0x57, 0x58, 0x02, 0x02, 0x12, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x58, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x0e, 0x00, 0x7d, 0x7d, 0x7d, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x7d, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x62,
    ];
    const VERTEX_V0: &[u8] = &[
        0xa0, 0x01, 0x3f, 0x00, 0x00, 0x00, 0x58, 0x57, 0x58, 0x01, 0x26, 0x00, 0x00, 0x00, 0x01,
        0x0c, 0x00, 0x00, 0x00, 0x58, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
        0x3f, 0x00, 0x00, 0x00, 0x17, 0x18, 0x17, 0x01, 0x26, 0x00, 0x00, 0x00, 0x01, 0x0c, 0x00,
        0x00, 0x00, 0x17, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    // Sixteen 4-byte vertices each: one with sparse groups, one with all four
    // group widths.
    const VERTEX_V0_MORE: &[u8] = &[
        0xa0, 0x00, 0x01, 0x2a, 0xaa, 0xaa, 0xaa, 0x02, 0x04, 0x44, 0x44, 0x44, 0x44, 0x44, 0x44,
        0x44, 0x03, 0x00, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
        0x10, 0x10, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    const VERTEX_V0_MODE_2: &[u8] = &[
        0xa0, 0x02, 0x08, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x02, 0x0a, 0xaa, 0xaa, 0xaa,
        0xaa, 0xaa, 0xaa, 0xaa, 0x02, 0x0c, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, 0x02, 0x0e,
        0xee, 0xee, 0xee, 0xee, 0xee, 0xee, 0xee, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    const INDEX_V0: &[u8] = &[
        0xe0, 0xf0, 0x10, 0xfe, 0xff, 0xf0, 0x0c, 0xff, 0x02, 0x02, 0x02, 0x00, 0x76, 0x87, 0x56,
        0x67, 0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
    ];
    // Three u16 position, two u8 normal, two u16 texture coordinate values.
    const VERTICES: [([u16; 3], [u8; 2], [u16; 2]); 4] = [
        ([0, 0, 0], [0, 0], [0, 0]),
        ([300, 0, 0], [0, 0], [500, 0]),
        ([0, 300, 0], [0, 0], [0, 500]),
        ([300, 300, 0], [0, 0], [500, 500]),
    ];
    const INDEX_V1_TRICKY: &[u8] = &[
        0xe1, 0xf0, 0x10, 0xfe, 0x1f, 0x3d, 0x00, 0x0a, 0x00, 0x76, 0x87, 0x56, 0x67, 0x78, 0xa9,
        0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
    ];
    const INDICES_TRICKY: &[u32] = &[0, 1, 2, 2, 1, 3, 0, 1, 2, 2, 1, 5, 2, 1, 4];
    const INDEX_V1_MORE: &[u8] = &[
        0xe1, 0xf0, 0x10, 0xfe, 0xff, 0xf0, 0x0c, 0xff, 0x02, 0x02, 0x02, 0x00, 0x76, 0x87, 0x56,
        0x67, 0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
    ];
    const INDICES_MORE: &[u32] = &[0, 1, 2, 2, 1, 3, 4, 6, 5, 7, 8, 9];
    const INDEX_V1_THREE_EDGES: &[u8] = &[
        0xe1, 0xf0, 0x20, 0x30, 0x40, 0x00, 0x76, 0x87, 0x56, 0x67, 0x78, 0xa9, 0x86, 0x65, 0x89,
        0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
    ];
    const INDICES_THREE_EDGES: &[u32] = &[0, 1, 2, 1, 0, 3, 2, 1, 4, 0, 2, 5];

    type Decode = fn(&[u8], usize, usize) -> Result<Vec<u8>>;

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

    mod real_map {
        use super::*;
        use crate::{Kv3Value, Resource, decode_kv3};

        const POSITION_FORMAT_RGB32_FLOAT: u64 = 6;

        fn index(value: &Kv3Value, name: &str) -> usize {
            value.field(name).and_then(Kv3Value::index).expect(name)
        }

        fn array<'a>(value: &'a Kv3Value, name: &str) -> &'a [Kv3Value] {
            value.field(name).and_then(Kv3Value::array).expect(name)
        }

        fn flag(value: &Kv3Value, name: &str) -> bool {
            value.field(name).and_then(Kv3Value::boolean).expect(name)
        }

        fn bounds(value: &Kv3Value) -> [[f32; 3]; 2] {
            ["m_vMinBounds", "m_vMaxBounds"].map(|name| {
                value
                    .field(name)
                    .and_then(Kv3Value::vector::<3>)
                    .expect(name)
            })
        }

        const EMPTY: [[f32; 3]; 2] = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];

        fn grow(total: &mut [[f32; 3]; 2], point: [f32; 3]) {
            for (axis, value) in point.into_iter().enumerate() {
                total[0][axis] = total[0][axis].min(value);
                total[1][axis] = total[1][axis].max(value);
            }
        }

        /// Largest per-axis gap between computed and stored bounds, after
        /// requiring the geometry to lie inside them.
        fn compare(computed: [[f32; 3]; 2], stored: [[f32; 3]; 2], what: &str) -> f32 {
            let mut gap = 0.0_f32;
            for axis in 0..3 {
                assert!(
                    computed[0][axis] >= stored[0][axis] - 0.01
                        && computed[1][axis] <= stored[1][axis] + 0.01,
                    "{what}: {computed:?} outside {stored:?}"
                );
                gap = gap
                    .max((computed[0][axis] - stored[0][axis]).abs())
                    .max((computed[1][axis] - stored[1][axis]).abs());
            }
            gap
        }

        struct Buffer {
            bytes: Vec<u8>,
            count: usize,
            size: usize,
            position: Option<usize>,
            compressed: bool,
        }

        #[derive(Debug, Default)]
        struct Totals {
            models: usize,
            meshes: usize,
            vertex_blocks: usize,
            raw_vertex_blocks: usize,
            index_blocks: usize,
            raw_index_blocks: usize,
            encoded_bytes: usize,
            decoded_bytes: usize,
            largest_decoded: usize,
            vertices: usize,
            draw_calls: usize,
            draw_calls_with_bounds: usize,
            scene_objects: usize,
            indices_checked: usize,
            largest_draw_bounds_gap: f32,
            largest_object_bounds_gap: f32,
        }

        fn read_buffer(
            record: &Kv3Value,
            block: &[u8],
            vertex: bool,
            totals: &mut Totals,
        ) -> Buffer {
            let count = index(record, "m_nElementCount");
            let size = index(record, "m_nElementSizeInBytes");
            // Neither wrapping is used by this map; fail loudly if that changes.
            assert!(!flag(record, "m_bCompressedZSTD"));
            assert!(!flag(record, "m_bMeshoptIndexSequence"));
            let compressed = flag(record, "m_bMeshoptCompressed");
            let bytes = if compressed {
                let decode: Decode = if vertex {
                    decode_meshopt_vertex_buffer
                } else {
                    decode_meshopt_index_buffer
                };
                let decoded = decode(block, count, size).unwrap();
                totals.encoded_bytes += block.len();
                totals.decoded_bytes += decoded.len();
                totals.largest_decoded = totals.largest_decoded.max(decoded.len());
                decoded
            } else {
                block.to_vec()
            };
            assert_eq!(bytes.len(), count * size);
            *match (vertex, compressed) {
                (true, true) => &mut totals.vertex_blocks,
                (true, false) => &mut totals.raw_vertex_blocks,
                (false, true) => &mut totals.index_blocks,
                (false, false) => &mut totals.raw_index_blocks,
            } += 1;
            let mut position = None;
            if vertex {
                for input in array(record, "m_inputLayoutFields") {
                    let semantic = input.field("m_pSemanticName").and_then(Kv3Value::string);
                    if semantic.expect("semantic name") == "POSITION" {
                        let format = input.field("m_Format").and_then(Kv3Value::unsigned);
                        assert_eq!(format.expect("format"), POSITION_FORMAT_RGB32_FLOAT);
                        position = Some(index(input, "m_nOffset"));
                    }
                }
            }
            Buffer {
                bytes,
                count,
                size,
                position,
                compressed,
            }
        }

        fn point(buffer: &Buffer, vertex: usize) -> [f32; 3] {
            let at = vertex * buffer.size + buffer.position.unwrap();
            std::array::from_fn(|axis| {
                let start = at + axis * 4;
                f32::from_le_bytes(buffer.bytes[start..start + 4].try_into().unwrap())
            })
        }

        fn check_model(bytes: &[u8], name: &str, totals: &mut Totals) {
            let resource = Resource::parse(bytes).unwrap();
            let Some(control) = resource.unique(*b"CTRL").unwrap() else {
                return;
            };
            let control = decode_kv3(control.data).unwrap();
            if control.get("embedded_meshes").is_none() {
                return;
            }
            totals.models += 1;
            for mesh in array(&control, "embedded_meshes") {
                totals.meshes += 1;
                let mut buffers = |key: &str, vertex: bool| -> Vec<Buffer> {
                    array(mesh, key)
                        .iter()
                        .map(|record| {
                            let block = resource.block(index(record, "m_nBlockIndex")).unwrap();
                            read_buffer(record, block, vertex, totals)
                        })
                        .collect()
                };
                let vertex_buffers = buffers("m_vertexBuffers", true);
                let index_buffers = buffers("m_indexBuffers", false);
                for buffer in vertex_buffers.iter().filter(|b| b.position.is_some()) {
                    totals.vertices += buffer.count;
                    for vertex in 0..buffer.count {
                        assert!(
                            point(buffer, vertex).iter().all(|value| value.is_finite()),
                            "{name}: non-finite position"
                        );
                    }
                }
                let mut covered: Vec<Vec<bool>> = index_buffers
                    .iter()
                    .map(|buffer| vec![false; buffer.count])
                    .collect();
                let data = resource.block(index(mesh, "m_nDataBlock")).unwrap();
                let data = decode_kv3(data).unwrap();
                for object in array(&data, "m_sceneObjects") {
                    totals.scene_objects += 1;
                    let draw_bounds = object
                        .get("m_drawBounds")
                        .map_or(&[][..], |value| value.array().expect("draw bounds"));
                    let mut object_total = EMPTY;
                    for (call_index, call) in array(object, "m_drawCalls").iter().enumerate() {
                        totals.draw_calls += 1;
                        let vertices = array(call, "m_vertexBuffers")
                            .iter()
                            .map(|binding| {
                                assert_eq!(index(binding, "m_nBindOffsetBytes"), 0);
                                &vertex_buffers[index(binding, "m_hBuffer")]
                            })
                            .find(|buffer| buffer.position.is_some())
                            .unwrap_or_else(|| panic!("{name}: draw call without POSITION"));
                        let binding = call.field("m_indexBuffer").expect("index binding");
                        assert_eq!(index(binding, "m_nBindOffsetBytes"), 0);
                        let handle = index(binding, "m_hBuffer");
                        let indices = &index_buffers[handle];
                        let start = index(call, "m_nStartIndex");
                        let count = index(call, "m_nIndexCount");
                        let base = index(call, "m_nBaseVertex");
                        let vertex_count = index(call, "m_nVertexCount");
                        assert!(base + vertex_count <= vertices.count, "{name}");
                        let mut total = EMPTY;
                        for element in start..start + count {
                            let at = element * indices.size;
                            let mut wide = [0; 4];
                            wide[..indices.size]
                                .copy_from_slice(&indices.bytes[at..at + indices.size]);
                            let vertex = u32::from_le_bytes(wide) as usize;
                            assert!(
                                vertex < vertex_count,
                                "{name}: index {vertex} of {vertex_count} vertices (compressed {})",
                                indices.compressed
                            );
                            grow(&mut total, point(vertices, base + vertex));
                        }
                        covered[handle][start..start + count].fill(true);
                        totals.indices_checked += count;
                        grow(&mut object_total, total[0]);
                        grow(&mut object_total, total[1]);
                        if let Some(stored) = draw_bounds.get(call_index) {
                            totals.draw_calls_with_bounds += 1;
                            totals.largest_draw_bounds_gap = totals
                                .largest_draw_bounds_gap
                                .max(compare(total, bounds(stored), name));
                        }
                    }
                    totals.largest_object_bounds_gap = totals
                        .largest_object_bounds_gap
                        .max(compare(object_total, bounds(object), name));
                }
                assert!(
                    covered.iter().flatten().all(|&used| used),
                    "{name}: decoded indices no draw call reads"
                );
            }
        }

        #[test]
        #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
        fn decodes_every_mesh_buffer_of_the_mirage_models() {
            let root = std::path::PathBuf::from(
                std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"),
            );
            let archive =
                crate::VpkArchive::open(root.join("game/csgo/maps/de_mirage.vpk")).unwrap();
            let models: Vec<String> = archive
                .entries()
                .map(|entry| entry.path().to_owned())
                .filter(|path| path.ends_with(".vmdl_c"))
                .collect();
            let mut totals = Totals::default();
            for path in &models {
                check_model(&archive.read(path).unwrap(), path, &mut totals);
            }
            println!("{} .vmdl_c entries; {totals:#?}", models.len());
            assert!(totals.vertex_blocks > 500 && totals.index_blocks > 300);
            assert!(totals.draw_calls_with_bounds > 1000);
        }
    }
}
