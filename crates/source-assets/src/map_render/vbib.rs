//! The binary `MBUF` block that older models keep their mesh buffers in, read
//! into the same records as the buffers a newer model describes in KV3.
//!
//! Layout follows `ValveResourceFormat` `VBIB.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Four words give the place and length of the vertex and the index table. An
//! entry of either is 24 bytes: element count, element size with flags, the
//! place and length of its input layout, and the place and length of its bytes.
//! Places count from the field that holds them, except the tables': the vertex
//! table counts from the block, the index table from its own two words.
use super::{
    invalid,
    model::{Input, Packing, Stored},
};
use crate::Result;

const ENTRY_LENGTH: usize = 24;
const ATTRIBUTE_LENGTH: usize = 56;
const NAME_LENGTH: usize = 32;
// Far above what any mesh of the shipped models has.
const MAX_BUFFERS: usize = 256;
const MAX_ATTRIBUTES: usize = 64;
const STRIDE_MASK: u32 = 0x03ff_ffff;
/// Set when the bytes are not a meshopt stream.
const NOT_MESHOPT: u32 = 0x0400_0000;
const ZSTD: u32 = 0x0800_0000;

/// The vertex and the index buffers of one mesh.
pub(super) fn read(block: &[u8]) -> Result<(Vec<Stored<'_>>, Vec<Stored<'_>>)> {
    let vertex = table(block, place(block, 0, 0)?, word(block, 4)?)?;
    let index = table(block, place(block, 8, 8)?, word(block, 12)?)?;
    Ok((vertex, index))
}

fn slice(block: &[u8], start: usize, length: usize) -> Result<&[u8]> {
    start
        .checked_add(length)
        .and_then(|end| block.get(start..end))
        .ok_or_else(|| invalid("binary mesh buffer block is too short"))
}

fn word(block: &[u8], at: usize) -> Result<u32> {
    let bytes = slice(block, at, 4)?;
    Ok(u32::from_le_bytes(bytes.try_into().expect("four bytes")))
}

/// The place stored at `at`, which counts from `base`.
fn place(block: &[u8], at: usize, base: usize) -> Result<usize> {
    (word(block, at)? as usize)
        .checked_add(base)
        .ok_or_else(|| invalid("binary mesh buffer offset"))
}

fn table(block: &[u8], start: usize, count: u32) -> Result<Vec<Stored<'_>>> {
    let count = count as usize;
    if count > MAX_BUFFERS {
        return Err(invalid(format!("{count} binary mesh buffers")));
    }
    // The whole table lies in the block, so no entry's fields can overflow.
    slice(block, start, count * ENTRY_LENGTH)?;
    (0..count)
        .map(|ordinal| entry(block, start + ordinal * ENTRY_LENGTH))
        .collect()
}

fn entry(block: &[u8], at: usize) -> Result<Stored<'_>> {
    let count = word(block, at)? as usize;
    let size = word(block, at + 4)?;
    let stride = (size & STRIDE_MASK) as usize;
    let layout = place(block, at + 8, at + 8)?;
    let attributes = word(block, at + 12)? as usize;
    if attributes > MAX_ATTRIBUTES {
        return Err(invalid(format!("{attributes} mesh buffer attributes")));
    }
    let inputs = slice(block, layout, attributes * ATTRIBUTE_LENGTH)?
        .as_chunks::<ATTRIBUTE_LENGTH>()
        .0
        .iter()
        .map(|record| input(record))
        .collect::<Result<_>>()?;
    let data = place(block, at + 16, at + 16)?;
    let bytes = slice(block, data, word(block, at + 20)? as usize)?;
    // Bytes that already have the full size are raw, whatever the flags say.
    let packing = if count
        .checked_mul(stride)
        .is_some_and(|length| bytes.len() >= length)
    {
        Packing::Raw
    } else if size & ZSTD != 0 {
        Packing::Unsupported("ZSTD")
    } else if size & NOT_MESHOPT != 0 {
        Packing::Unsupported("short raw bytes")
    } else {
        Packing::Meshopt
    };
    Ok(Stored {
        count,
        stride,
        inputs,
        packing,
        bytes,
    })
}

/// A name, the semantic index, the DXGI format and the offset in the element.
/// What follows them concerns instancing.
fn input(record: &[u8]) -> Result<Input> {
    let name = &record[..NAME_LENGTH];
    let length = name
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(NAME_LENGTH);
    Ok(Input {
        semantic: String::from_utf8_lossy(&name[..length]).into_owned(),
        index: u64::from(word(record, NAME_LENGTH)?),
        format: u64::from(word(record, NAME_LENGTH + 4)?),
        offset: word(record, NAME_LENGTH + 8)? as usize,
    })
}

#[cfg(test)]
mod tests;
