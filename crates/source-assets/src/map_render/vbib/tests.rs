//! Binary mesh blocks built in code: no game bytes are involved.
use super::*;
use crate::test_support::mbuf;

// An upstream meshoptimizer version 0 index stream of twelve indices (see
// `meshopt.rs`).
const INDEX_V0: &[u8] = &[
    0xe0, 0xf0, 0x10, 0xfe, 0xff, 0xf0, 0x0c, 0xff, 0x02, 0x02, 0x02, 0x00, 0x76, 0x87, 0x56, 0x67,
    0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
];

#[test]
fn reads_both_tables_with_their_layouts_and_bytes() {
    let block = mbuf(
        &[(
            2,
            12,
            &[("POSITION", 0, 6, 0), ("BLENDINDICES", 1, 30, 8)],
            &[7; 24],
        )],
        &[(12, 2, &[], INDEX_V0)],
    );
    let (vertex, index) = read(&block).unwrap();
    assert_eq!((vertex.len(), index.len()), (1, 1));
    let buffer = &vertex[0];
    assert_eq!((buffer.count, buffer.stride), (2, 12));
    assert_eq!(buffer.packing, Packing::Raw);
    assert_eq!(buffer.bytes, [7; 24]);
    let inputs = buffer
        .inputs
        .iter()
        .map(|input| {
            (
                input.semantic.as_str(),
                input.index,
                input.format,
                input.offset,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(inputs, [("POSITION", 0, 6, 0), ("BLENDINDICES", 1, 30, 8)]);
    // These 27 bytes are longer than twelve indices of two bytes need.
    assert_eq!((index[0].count, index[0].stride), (12, 2));
    assert_eq!(index[0].packing, Packing::Raw);
}

#[test]
fn takes_the_packing_from_the_length_before_the_flags() {
    let packing = |flags: u32, bytes: &[u8]| {
        let block = mbuf(&[], &[(32, 2 | flags, &[], bytes)]);
        let (_, index) = read(&block).unwrap();
        assert_eq!(index[0].stride, 2);
        index[0].packing
    };
    // Some shipped buffers say compressed and are stored raw.
    assert_eq!(packing(0, &[0; 64]), Packing::Raw);
    assert_eq!(packing(0, INDEX_V0), Packing::Meshopt);
    assert_eq!(packing(0x0800_0000, INDEX_V0), Packing::Unsupported("ZSTD"));
    assert_eq!(
        packing(0x0400_0000, INDEX_V0),
        Packing::Unsupported("short raw bytes")
    );
    // The upper bits are creation flags of the GPU buffer.
    assert_eq!(packing(0x3000_0000, &[0; 64]), Packing::Raw);
}

#[test]
fn rejects_tables_and_places_outside_the_block() {
    let block = mbuf(
        &[(2, 4, &[("POSITION", 0, 6, 0)], &[0; 8])],
        &[(3, 2, &[], &[0; 6])],
    );
    assert!(read(&block).is_ok());
    for length in 0..block.len() {
        assert!(read(&block[..length]).is_err(), "prefix {length}");
    }
    // Every word of the header and the entries, made hostile.
    for word in 0..(16 + 2 * 24) / 4 {
        let mut hostile = block.clone();
        hostile[word * 4..][..4].copy_from_slice(&u32::MAX.to_le_bytes());
        // Element counts and sizes are only checked when a buffer is decoded.
        let unchecked = matches!(word, 4 | 5 | 10 | 11);
        assert_eq!(read(&hostile).is_ok(), unchecked, "word {word}");
    }
}
