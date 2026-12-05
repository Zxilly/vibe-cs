use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use crate::{VPK_INLINE_ARCHIVE_INDEX, VPK_SIGNATURE, VPK_VERSION_2};

#[derive(Debug, Clone, Copy)]
pub(crate) enum TestLocation {
    Inline,
    External(u16),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TestEntry<'a> {
    path: &'a str,
    preload: &'a [u8],
    body: &'a [u8],
    location: TestLocation,
}

impl<'a> TestEntry<'a> {
    pub(crate) const fn new(
        path: &'a str,
        preload: &'a [u8],
        body: &'a [u8],
        location: TestLocation,
    ) -> Self {
        Self {
            path,
            preload,
            body,
            location,
        }
    }
}

pub(crate) struct BuiltVpk {
    pub(crate) directory: Vec<u8>,
    pub(crate) archives: BTreeMap<u16, Vec<u8>>,
}

pub(crate) fn build_vpk(entries: &[TestEntry<'_>]) -> BuiltVpk {
    let mut inline = Vec::new();
    let mut archives: BTreeMap<u16, Vec<u8>> = BTreeMap::new();
    let mut groups: BTreeMap<String, BTreeMap<String, Vec<PreparedEntry<'_>>>> = BTreeMap::new();

    for entry in entries {
        let (directory, leaf) = entry.path.rsplit_once('/').unwrap_or((" ", entry.path));
        let (filename, extension) = leaf.rsplit_once('.').unwrap_or((leaf, " "));
        let (archive_index, offset) = match entry.location {
            TestLocation::Inline => {
                let offset = inline.len();
                inline.extend_from_slice(entry.body);
                (VPK_INLINE_ARCHIVE_INDEX, offset)
            }
            TestLocation::External(index) => {
                let archive = archives.entry(index).or_default();
                let offset = archive.len();
                archive.extend_from_slice(entry.body);
                (index, offset)
            }
        };
        let mut complete = Vec::with_capacity(entry.preload.len() + entry.body.len());
        complete.extend_from_slice(entry.preload);
        complete.extend_from_slice(entry.body);
        groups
            .entry(extension.to_owned())
            .or_default()
            .entry(directory.to_owned())
            .or_default()
            .push(PreparedEntry {
                filename,
                crc32: crc32fast::hash(&complete),
                preload: entry.preload,
                archive_index,
                offset: u32::try_from(offset).expect("test offset fits u32"),
                length: u32::try_from(entry.body.len()).expect("test body fits u32"),
            });
    }

    let mut tree = Vec::new();
    for (extension, directories) in groups {
        push_cstring(&mut tree, &extension);
        for (directory, entries) in directories {
            push_cstring(&mut tree, &directory);
            for entry in entries {
                push_cstring(&mut tree, entry.filename);
                tree.extend_from_slice(&entry.crc32.to_le_bytes());
                tree.extend_from_slice(
                    &u16::try_from(entry.preload.len())
                        .expect("test preload fits u16")
                        .to_le_bytes(),
                );
                tree.extend_from_slice(&entry.archive_index.to_le_bytes());
                tree.extend_from_slice(&entry.offset.to_le_bytes());
                tree.extend_from_slice(&entry.length.to_le_bytes());
                tree.extend_from_slice(&u16::MAX.to_le_bytes());
                tree.extend_from_slice(entry.preload);
            }
            tree.push(0);
        }
        tree.push(0);
    }
    tree.push(0);

    let mut directory = Vec::new();
    directory.extend_from_slice(&VPK_SIGNATURE.to_le_bytes());
    directory.extend_from_slice(&VPK_VERSION_2.to_le_bytes());
    directory.extend_from_slice(
        &u32::try_from(tree.len())
            .expect("test tree fits u32")
            .to_le_bytes(),
    );
    directory.extend_from_slice(
        &u32::try_from(inline.len())
            .expect("test inline data fits u32")
            .to_le_bytes(),
    );
    directory.extend_from_slice(&[0; 12]);
    directory.extend_from_slice(&tree);
    directory.extend_from_slice(&inline);
    BuiltVpk {
        directory,
        archives,
    }
}

pub(crate) fn write_vpk(path: &Path, entries: &[TestEntry<'_>]) {
    let built = build_vpk(entries);
    fs::write(path, built.directory).expect("write directory VPK");
    let parent = path.parent().expect("directory VPK has parent");
    let prefix = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix("_dir.vpk"))
        .expect("directory VPK test filename");
    for (index, bytes) in built.archives {
        let archive_path: PathBuf = parent.join(format!("{prefix}_{index:03}.vpk"));
        fs::write(archive_path, bytes).expect("write archive VPK");
    }
}

struct PreparedEntry<'a> {
    filename: &'a str,
    crc32: u32,
    preload: &'a [u8],
    archive_index: u16,
    offset: u32,
    length: u32,
}

fn push_cstring(bytes: &mut Vec<u8>, value: &str) {
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
}

/// A compiled texture of one level, for the light textures: `flags` say how the
/// `depth` images are arranged and `payload` holds them as stored.
pub(crate) fn light_texture(
    format: u8,
    [width, height, depth]: [u16; 3],
    flags: u16,
    payload: &[u8],
) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.extend_from_slice(&flags.to_le_bytes());
    data.extend_from_slice(&[0; 16]);
    for edge in [width, height, depth] {
        data.extend_from_slice(&edge.to_le_bytes());
    }
    // One level and no extra data.
    data.extend_from_slice(&[format, 1]);
    data.extend_from_slice(&[0; 12]);

    let block_offset = 28_u32;
    let length = u32::try_from(data.len()).expect("test texture header");
    let mut resource = (block_offset + length).to_le_bytes().to_vec();
    for half in [12_u16, 1] {
        resource.extend_from_slice(&half.to_le_bytes());
    }
    for word in [8_u32, 1] {
        resource.extend_from_slice(&word.to_le_bytes());
    }
    resource.extend_from_slice(b"DATA");
    for word in [8, length] {
        resource.extend_from_slice(&word.to_le_bytes());
    }
    resource.extend_from_slice(&data);
    resource.extend_from_slice(payload);
    resource
}

/// An array of `cubes` BC6H cubes of one 4x4 level, each block filled with
/// its cube's number, and the radiance coefficients `radiance`.
pub(crate) fn environment_maps(cubes: u16, radiance: &[f32]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.extend_from_slice(&(1_u16 << 4 | 1 << 6).to_le_bytes());
    data.extend_from_slice(&[0; 16]);
    for edge in [4, 4, cubes] {
        data.extend_from_slice(&edge.to_le_bytes());
    }
    data.extend_from_slice(&[19, 1, 0, 0, 0, 0]);
    // Cube and array flags above; one extra entry of radiance coefficients
    // (type 5) right after the header, its payload after it.
    for word in [8_u32, 1, 5, 8] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    let count = u32::try_from(radiance.len()).expect("coefficients");
    for word in [8 + 4 * count, 8, count] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    for value in radiance {
        data.extend_from_slice(&value.to_le_bytes());
    }
    let payload = (0..cubes)
        .flat_map(|cube| vec![u8::try_from(cube).expect("cube"); 6 * 16])
        .collect::<Vec<_>>();
    let length = u32::try_from(data.len()).expect("header");
    let mut resource = (28 + length).to_le_bytes().to_vec();
    for half in [12_u16, 1] {
        resource.extend_from_slice(&half.to_le_bytes());
    }
    for word in [8_u32, 1] {
        resource.extend_from_slice(&word.to_le_bytes());
    }
    resource.extend_from_slice(b"DATA");
    for word in [8, length] {
        resource.extend_from_slice(&word.to_le_bytes());
    }
    resource.extend_from_slice(&data);
    resource.extend_from_slice(&payload);
    resource
}

/// One buffer of a binary mesh block: element count, element size with its
/// flags, `(semantic, index, format, offset)` inputs and the stored bytes.
pub(crate) type MbufEntry<'a> = (u32, u32, &'a [(&'a str, u32, u32, u32)], &'a [u8]);

/// A binary `MBUF` block holding these vertex and index buffers.
pub(crate) fn mbuf(vertex: &[MbufEntry<'_>], index: &[MbufEntry<'_>]) -> Vec<u8> {
    const HEADER: usize = 16;
    const ENTRY: usize = 24;
    let length = |value: usize| u32::try_from(value).expect("test block fits u32");
    let tables = HEADER + (vertex.len() + index.len()) * ENTRY;
    let mut block = Vec::new();
    // The index table counts from the second pair of words.
    for value in [
        HEADER,
        vertex.len(),
        HEADER + vertex.len() * ENTRY - 8,
        index.len(),
    ] {
        block.extend_from_slice(&length(value).to_le_bytes());
    }
    let mut tail = Vec::new();
    for &(count, size, inputs, bytes) in vertex.iter().chain(index) {
        let entry = block.len();
        let layout = tables + tail.len();
        for &(semantic, semantic_index, format, offset) in inputs {
            let mut name = [0; 32];
            name[..semantic.len()].copy_from_slice(semantic.as_bytes());
            tail.extend_from_slice(&name);
            for value in [semantic_index, format, offset, 0, 0, 0] {
                tail.extend_from_slice(&value.to_le_bytes());
            }
        }
        let data = tables + tail.len();
        tail.extend_from_slice(bytes);
        for value in [
            count,
            size,
            length(layout - (entry + 8)),
            length(inputs.len()),
            length(data - (entry + 16)),
            length(bytes.len()),
        ] {
            block.extend_from_slice(&value.to_le_bytes());
        }
    }
    block.extend(tail);
    block
}

/// A BC6H block of one colour: mode bits `00011` (one region of 10-bit
/// endpoints, mode 11 as D3D numbers them), both endpoints equal, every index
/// zero. An endpoint of 495 decodes to about 1.0.
pub(crate) fn bc6h_block(rgb: [u16; 3]) -> [u8; 16] {
    let mut bits = 0x03_u128;
    for (i, value) in (0_u32..).zip(rgb.into_iter().chain(rgb)) {
        bits |= u128::from(value) << (5 + 10 * i);
    }
    bits.to_le_bytes()
}

/// A BC4 block of one value.
pub(crate) fn bc4_block(value: u8) -> [u8; 8] {
    [value, value, 0, 0, 0, 0, 0, 0]
}

/// A BC7 block of one value in every channel but `channel`, which holds
/// `value`: mode 6, both endpoints equal, every index zero. Odd values only, as
/// the shared low bit is one.
pub(crate) fn bc7_block(channel: usize, value: u8) -> [u8; 16] {
    let mut bits = 1_u128 << 6;
    for i in 0..4_u32 {
        let stored = if i as usize == channel { value } else { 1 };
        for end in 0..2 {
            bits |= u128::from(stored >> 1) << (7 + 14 * i + 7 * end);
        }
    }
    bits |= 0b11 << 63;
    bits.to_le_bytes()
}

/// Builders of KV3 trees.
pub(crate) mod kv3 {
    use crate::Kv3Value;

    pub(crate) fn object<'a>(fields: impl IntoIterator<Item = (&'a str, Kv3Value)>) -> Kv3Value {
        Kv3Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    pub(crate) fn list(values: impl IntoIterator<Item = Kv3Value>) -> Kv3Value {
        Kv3Value::Array(values.into_iter().collect())
    }

    pub(crate) fn int(value: i64) -> Kv3Value {
        Kv3Value::Integer(value)
    }

    pub(crate) fn string(value: &str) -> Kv3Value {
        Kv3Value::String(value.to_owned())
    }

    pub(crate) fn floats<const N: usize>(values: [f32; N]) -> Kv3Value {
        list(
            values
                .into_iter()
                .map(|value| Kv3Value::Float(value.into())),
        )
    }

    /// Replace one member of an object.
    pub(crate) fn with(mut value: Kv3Value, name: &str, member: Kv3Value) -> Kv3Value {
        let Kv3Value::Object(fields) = &mut value else {
            panic!("object fixture");
        };
        fields.insert(name.to_owned(), member);
        value
    }
}
