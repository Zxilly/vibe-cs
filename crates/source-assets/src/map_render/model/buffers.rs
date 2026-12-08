//! Mesh buffer descriptors and lazy raw/meshopt decoding.
use std::collections::{HashMap, hash_map::Entry};

use crate::{
    Kv3Value, Result,
    meshopt::{decode_meshopt_index_buffer, decode_meshopt_vertex_buffer},
};

use super::{
    ModelBlocks, flag, semantic,
    super::{invalid, items},
};

// The largest decoded buffer in the shipped maps is a few MiB.
const MAX_BUFFER_BYTES: usize = 64 * 1024 * 1024;

/// One mesh buffer as it is stored.
#[derive(Debug)]
pub(in crate::map_render) struct Stored<'a> {
    pub(in crate::map_render) count: usize,
    pub(in crate::map_render) stride: usize,
    /// What each element holds; empty for index buffers.
    pub(in crate::map_render) inputs: Vec<Input>,
    pub(in crate::map_render) packing: Packing,
    pub(in crate::map_render) bytes: &'a [u8],
}

#[derive(Debug)]
pub(in crate::map_render) struct Input {
    pub(in crate::map_render) semantic: String,
    pub(in crate::map_render) index: u64,
    pub(in crate::map_render) format: u64,
    pub(in crate::map_render) offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::map_render) enum Packing {
    Raw,
    Meshopt,
    /// ZSTD around either raw elements or a meshopt stream; the inflated
    /// length tells which.
    Zstd,
    /// A wrapping that no shipped map uses, so that it is not guessed at.
    Unsupported(&'static str),
}

/// The buffers that a list of KV3 records describes.
pub(super) fn described<'a>(
    mesh: &Kv3Value,
    list: &str,
    blocks: &'a impl ModelBlocks,
) -> Result<Vec<Stored<'a>>> {
    mesh.field(list)?
        .array()?
        .iter()
        .map(|record| {
            let mut packing = if flag(record, "m_bMeshoptCompressed")? {
                Packing::Meshopt
            } else {
                Packing::Raw
            };
            if flag(record, "m_bCompressedZSTD")? {
                packing = Packing::Zstd;
            }
            if flag(record, "m_bMeshoptIndexSequence")? {
                packing = Packing::Unsupported("m_bMeshoptIndexSequence");
            }
            let inputs = items(record, "m_inputLayoutFields")?
                .iter()
                .map(|field| {
                    Ok(Input {
                        semantic: semantic(field)?.to_owned(),
                        index: field.field("m_nSemanticIndex")?.unsigned()?,
                        format: field.field("m_Format")?.unsigned()?,
                        offset: field.field("m_nOffset")?.index()?,
                    })
                })
                .collect::<Result<_>>()?;
            Ok(Stored {
                count: record.field("m_nElementCount")?.index()?,
                stride: record.field("m_nElementSizeInBytes")?.index()?,
                inputs,
                packing,
                bytes: blocks.bytes(record.field("m_nBlockIndex")?.index()?)?,
            })
        })
        .collect()
}

/// A decoded mesh buffer.
pub(super) struct Buffer<'a> {
    pub(super) bytes: std::borrow::Cow<'a, [u8]>,
    pub(super) count: usize,
    pub(super) stride: usize,
}

impl<'a> Buffer<'a> {
    pub(super) fn read(stored: &Stored<'a>, vertices: bool) -> Result<Self> {
        let &Stored {
            count,
            stride,
            packing,
            bytes: block,
            ..
        } = stored;
        // The byte length bounds the element count only when elements have one.
        if stride == 0 {
            return Err(invalid("mesh buffer with empty elements"));
        }
        let length = count
            .checked_mul(stride)
            .filter(|&length| length <= MAX_BUFFER_BYTES)
            .ok_or_else(|| invalid(format!("mesh buffer of {count} x {stride} bytes")))?;
        let meshopt = |bytes: &[u8]| {
            let decode = if vertices {
                decode_meshopt_vertex_buffer
            } else {
                decode_meshopt_index_buffer
            };
            decode(bytes, count, stride)
        };
        let bytes = match packing {
            Packing::Meshopt => std::borrow::Cow::Owned(meshopt(block)?),
            Packing::Zstd => {
                let inflated = zstd::bulk::decompress(block, MAX_BUFFER_BYTES)
                    .map_err(|error| invalid(format!("ZSTD mesh buffer: {error}")))?;
                if inflated.len() == length {
                    std::borrow::Cow::Owned(inflated)
                } else {
                    std::borrow::Cow::Owned(meshopt(&inflated)?)
                }
            }
            Packing::Raw if block.len() == length => std::borrow::Cow::Borrowed(block),
            Packing::Raw => {
                return Err(invalid(format!(
                    "raw mesh buffer holds {} bytes, expected {length}",
                    block.len()
                )));
            }
            Packing::Unsupported(wrapping) => {
                return Err(invalid(format!("unsupported mesh buffer: {wrapping}")));
            }
        };
        Ok(Self {
            bytes,
            count,
            stride,
        })
    }

    pub(super) fn element<const N: usize>(&self, element: usize, offset: usize) -> Result<[u8; N]> {
        if element >= self.count || offset.checked_add(N).is_none_or(|end| end > self.stride) {
            return Err(invalid("vertex attribute outside its buffer"));
        }
        let start = element * self.stride + offset;
        Ok(self.bytes[start..start + N]
            .try_into()
            .expect("range has N bytes"))
    }
}

pub(super) fn load<'map, 'data>(
    cache: &'map mut HashMap<usize, Buffer<'data>>,
    records: &[Stored<'data>],
    handle: usize,
    vertices: bool,
) -> Result<&'map Buffer<'data>> {
    Ok(match cache.entry(handle) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            let record = records
                .get(handle)
                .ok_or_else(|| invalid("draw call names a missing buffer"))?;
            entry.insert(Buffer::read(record, vertices)?)
        }
    })
}

/// The handle of a draw call's buffer binding.
pub(super) fn binding(value: &Kv3Value) -> Result<usize> {
    if value
        .get("m_nBindOffsetBytes")
        .map_or(Ok(0), Kv3Value::unsigned)?
        != 0
    {
        return Err(invalid("buffer bind offsets are not supported"));
    }
    value.field("m_hBuffer")?.index()
}

#[cfg(test)]
mod zstd_tests {
    use super::{Buffer, Packing, Stored};
    use crate::meshopt::decode_meshopt_index_buffer;

    // An upstream meshoptimizer version 0 stream of twelve indices.
    const INDEX_V0: &[u8] = &[
        0xe0, 0xf0, 0x10, 0xfe, 0xff, 0xf0, 0x0c, 0xff, 0x02, 0x02, 0x02, 0x00, 0x76, 0x87, 0x56,
        0x67, 0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
    ];

    fn wrapped(count: usize, stride: usize, bytes: &[u8]) -> Stored<'_> {
        Stored {
            count,
            stride,
            inputs: Vec::new(),
            packing: Packing::Zstd,
            bytes,
        }
    }

    #[test]
    fn inflates_zstd_raw_and_meshopt_buffers() {
        let raw = (0..64_u8).collect::<Vec<_>>();
        let packed = zstd::bulk::compress(&raw, 3).expect("compress raw");
        let buffer = Buffer::read(&wrapped(16, 4, &packed), true).expect("raw ZSTD buffer");
        assert_eq!(&*buffer.bytes, raw.as_slice());

        let packed = zstd::bulk::compress(INDEX_V0, 3).expect("compress meshopt");
        let buffer = Buffer::read(&wrapped(12, 2, &packed), false).expect("meshopt ZSTD buffer");
        let expected = decode_meshopt_index_buffer(INDEX_V0, 12, 2).expect("meshopt");
        assert_eq!(&*buffer.bytes, expected.as_slice());

        assert!(Buffer::read(&wrapped(12, 2, INDEX_V0), false).is_err());
    }
}
