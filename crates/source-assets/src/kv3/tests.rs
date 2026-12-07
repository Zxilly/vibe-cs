use super::*;

fn words(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_le_bytes).collect()
}

fn size(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len()).unwrap()
}

fn object(fields: impl IntoIterator<Item = (&'static str, Kv3Value)>) -> Kv3Value {
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

// A PHYS object with one named binary blob. The format is assembled here
// independently of the decoder, including both compressed buffers.
fn fixture(method: u32, payload: &[u8]) -> Vec<u8> {
    let mut first = b"mesh\0".to_vec();
    first.resize(8, 0);
    first.extend_from_slice(&1_u32.to_le_bytes());
    let mut second = 1_u32.to_le_bytes().to_vec();
    second.extend_from_slice(&0_u32.to_le_bytes());
    second.extend_from_slice(&[9, 7]);
    second.extend_from_slice(&size(payload).to_le_bytes());
    second.extend_from_slice(&TRAILER.to_le_bytes());
    let pack = |bytes: &[u8]| match method {
        0 => bytes.to_vec(),
        1 => lz4_flex::block::compress(bytes),
        2 => zstd::bulk::compress(bytes, 1).unwrap(),
        _ => unreachable!(),
    };
    let blob = pack(payload);
    if method == 1 {
        second.extend_from_slice(&u16::try_from(blob.len()).unwrap().to_le_bytes());
    }
    let packed_first = pack(&first);
    let packed_second = pack(&second);
    let packed = |size: usize| {
        if method == 0 {
            0
        } else {
            u32::try_from(size).unwrap()
        }
    };
    let mut header = vec![0x4b56_3305];
    header.extend([0; 4]); // GUID
    header.extend([
        method,
        if method == 1 { 16384 << 16 } else { 0 },
        5,
        1,
        0,
        2,
        1,
        u32::try_from(first.len() + second.len()).unwrap(),
        packed(packed_first.len() + packed_second.len() + blob.len()),
        1,
        size(payload),
        0,
        if method == 1 { 2 } else { 0 },
        size(&first),
        packed(packed_first.len()),
        size(&second),
        packed(packed_second.len()),
        0,
        0,
        1,
        0,
        0,
        1,
        0,
        0,
    ]);
    let mut bytes = words(header);
    bytes.extend(packed_first);
    bytes.extend(packed_second);
    bytes.extend(blob);
    bytes.extend(TRAILER.to_le_bytes());
    bytes
}

fn resource(physics: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(28 + physics.len())
        .unwrap()
        .to_le_bytes()
        .to_vec();
    bytes.extend_from_slice(&[12, 0, 1, 0]);
    bytes.extend_from_slice(&8_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u32.to_le_bytes());
    bytes.extend_from_slice(b"PHYS");
    bytes.extend_from_slice(&8_u32.to_le_bytes());
    bytes.extend_from_slice(&size(physics).to_le_bytes());
    bytes.extend_from_slice(physics);
    bytes
}

// A version 3 or 4 block `{first: blob, second: blob}`, which keeps lanes,
// strings, types and the blob table in a single buffer.
fn single_buffer_fixture(version: u32, method: u32, blobs: [&[u8]; 2]) -> Vec<u8> {
    let mut buffer = words([2, 2, 0, 1]); // string count, members, key ids
    buffer.extend(b"first\0second\0");
    buffer.extend([9, 7, 7]);
    buffer.extend(words(blobs.map(size)));
    buffer.extend(TRAILER.to_le_bytes());
    let joined = blobs.concat();
    let mut blob_stream = Vec::new();
    match method {
        0 => blob_stream.clone_from(&joined),
        1 => {
            let mut done = 0_usize;
            for blob in blobs {
                for frame in blob.chunks(LZ4_FRAME) {
                    let window = &joined[done.saturating_sub(LZ4_WINDOW)..done];
                    let packed = lz4_flex::block::compress_with_dict(frame, window);
                    buffer.extend(u16::try_from(packed.len()).unwrap().to_le_bytes());
                    blob_stream.extend(packed);
                    done += frame.len();
                }
            }
        }
        _ => {}
    }
    let packed = match method {
        0 => buffer.clone(),
        1 => lz4_flex::block::compress(&buffer),
        _ => {
            let mut frames = zstd::bulk::compress(&buffer, 1).unwrap();
            frames.extend(zstd::bulk::compress(&joined, 1).unwrap());
            frames
        }
    };
    let mut bytes = words([MAGIC | version, 0, 0, 0, 0, method]);
    bytes.extend(words([if method == 1 { 16384 << 16 } else { 0 }]));
    bytes.extend(words([0, 4, 0, 13 + 3, 0]));
    bytes.extend(words([
        size(&buffer),
        if method == 0 { 0 } else { size(&packed) },
        2,
        size(&joined),
    ]));
    if version == 4 {
        // As shipped: no two-byte values and a zero frame table size.
        bytes.extend(words([0, 0]));
    }
    bytes.extend(packed);
    bytes.extend(blob_stream);
    bytes.extend(TRAILER.to_le_bytes());
    bytes
}

#[test]
fn decodes_physics_blobs_for_all_supported_compression_methods() {
    let payload = b"real geometry is stored in binary blobs";
    for method in 0..=2 {
        let value = decode_physics_kv3(&resource(&fixture(method, payload))).unwrap();
        assert_eq!(value, object([("mesh", Kv3Value::Blob(payload.to_vec()))]));
    }
}

#[test]
fn decodes_single_buffer_versions_with_multi_frame_blobs() {
    // Longer than one LZ4 frame, and the second blob repeats the first so
    // its frame refers back across the blob boundary.
    let long = (0..20_000_u32)
        .map(|value| u8::try_from(value % 251).unwrap())
        .collect::<Vec<_>>();
    let short = long[19_000..].to_vec();
    for version in [3, 4] {
        for method in 0..=2 {
            let bytes = single_buffer_fixture(version, method, [&long, &short]);
            assert_eq!(
                decode_kv3(&bytes).unwrap(),
                object([
                    ("first", Kv3Value::Blob(long.clone())),
                    ("second", Kv3Value::Blob(short.clone())),
                ]),
                "version {version}, method {method}"
            );
            for length in 0..bytes.len().min(200) {
                assert!(decode_kv3(&bytes[..length]).is_err(), "prefix {length}");
            }
            assert!(decode_kv3(&bytes[..bytes.len() - 1]).is_err());
        }
    }
}

#[test]
fn reads_small_scalar_types_flags_and_auxiliary_arrays() {
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "x"];
    let strings = names
        .iter()
        .flat_map(|name| [name.as_bytes(), b"\0"].concat())
        .collect::<Vec<_>>();
    // First buffer: string bytes, auxiliary i16 elements, string count.
    let mut first = strings.clone();
    first.resize(first.len().next_multiple_of(2), 0);
    first.extend([3_i16, -4].into_iter().flat_map(i16::to_le_bytes));
    first.resize(first.len().next_multiple_of(4), 0);
    first.extend(words([u32::try_from(names.len()).unwrap()]));
    // Second buffer: one object, main bytes, then key ids and values.
    let one = [0xfe, 200, 2, 5, 1];
    let four = words([0, 1, 2, 3, 4, 5, 6, 77, 7, 8]);
    let types = [9, 22, 23, 27, 26, 25, 20, 2, 0xcb, 1, 0, 25, 6];
    let mut second = words([8]);
    second.extend(one);
    second.resize(second.len().next_multiple_of(4), 0);
    second.extend(&four);
    second.extend(types);
    second.extend(TRAILER.to_le_bytes());
    let mut bytes = words([MAGIC | 5, 0, 0, 0, 0, 0, 0]);
    bytes.extend(words([
        size(&strings),
        1,
        0,
        u32::try_from(types.len()).unwrap(),
        0,
        size(&first) + size(&second),
        0,
        0,
        0,
        2, // two-byte values in the first buffer
        0,
        size(&first),
        0,
        size(&second),
        0,
        u32::try_from(one.len()).unwrap(),
        0,
        size(&four) / 4,
        0,
        0,
        1,
        0,
        0,
    ]));
    bytes.extend(first);
    bytes.extend(second);
    assert_eq!(
        decode_kv3(&bytes).unwrap(),
        object([
            ("a", Kv3Value::Integer(-2)),
            ("b", Kv3Value::Unsigned(200)),
            ("c", Kv3Value::Unsigned(1)),
            ("d", Kv3Value::Unsigned(0)),
            (
                "e",
                Kv3Value::Array(vec![Kv3Value::Integer(3), Kv3Value::Integer(-4)])
            ),
            ("f", Kv3Value::Bool(true)),
            ("g", Kv3Value::Integer(77)),
            ("h", Kv3Value::Array(vec![Kv3Value::String("x".to_owned())])),
        ])
    );
}

#[test]
fn accessors_convert_numbers_and_report_mismatches() {
    let value = object([
        ("negative", Kv3Value::Integer(-1)),
        ("large", Kv3Value::Unsigned(u64::MAX)),
        (
            "point",
            Kv3Value::Array(vec![
                Kv3Value::Float(1.5),
                Kv3Value::Integer(2),
                Kv3Value::Unsigned(3),
            ]),
        ),
    ]);
    let negative = value.field("negative").unwrap();
    assert_eq!(negative.integer().unwrap(), -1);
    assert!(negative.unsigned().is_err());
    assert!(negative.index().is_err());
    assert!(value.field("large").unwrap().integer().is_err());
    let point = value.field("point").unwrap();
    assert_eq!(
        point.vector::<3>().unwrap().map(f32::to_bits),
        [1.5_f32, 2.0, 3.0].map(f32::to_bits)
    );
    assert!(point.vector::<4>().is_err());
    assert!(point.string().is_err());
    assert!(point.get("x").is_none());
    assert!(matches!(
        value.field("missing"),
        Err(SourceAssetError::InvalidKv3(_))
    ));
}

#[test]
fn rejects_every_truncated_prefix_without_panicking() {
    for method in 0..=2 {
        let bytes = fixture(method, b"geometry");
        for length in 0..bytes.len() {
            assert!(
                decode_kv3(&bytes[..length]).is_err(),
                "method {method}, prefix {length}"
            );
        }
    }
}

#[test]
fn rejects_unknown_versions_allocation_bombs_and_corrupt_trailers() {
    let valid = fixture(2, b"geometry");
    for (offset, value) in [
        (0, 0x4b56_3302),
        (0, 0x4b56_3306),
        (20, 99),
        (48, u32::MAX),
        (64, u32::MAX),
        (72, u32::MAX),
    ] {
        let mut bytes = valid.clone();
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(decode_kv3(&bytes).is_err(), "header offset {offset}");
    }
    let mut bytes = valid;
    *bytes.last_mut().unwrap() = 0;
    assert!(decode_kv3(&bytes).is_err());
}

#[test]
fn rejects_blocks_overlapping_resource_directory() {
    let mut bytes = resource(&fixture(0, b"geometry"));
    bytes[20..24].copy_from_slice(&0_u32.to_le_bytes());
    assert!(decode_physics_kv3(&bytes).is_err());
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn decodes_real_mirage_physics() {
    let root = std::path::PathBuf::from(
        std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"),
    );
    let archive = crate::VpkArchive::open(root.join("game/csgo/maps/de_mirage.vpk")).unwrap();
    let bytes = archive.read("maps/de_mirage/world_physics.vmdl_c").unwrap();
    let value = decode_physics_kv3(&bytes).unwrap();
    for name in ["m_parts", "m_collisionAttributes"] {
        assert_ne!(value.field(name).unwrap().array().unwrap(), [], "{name}");
    }
}
