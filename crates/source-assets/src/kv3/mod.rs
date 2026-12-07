//! Bounded binary KV3 reader for compiled Source 2 resource blocks.
//!
//! Format reference: `ValveResourceFormat` `BinaryKV3.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../licenses/ValveResourceFormat-MIT.txt.
//!
//! Versions 3, 4 and 5 are read because shipped CS2 content holds all three:
//! models, worlds and physics are version 5, while a few Mirage materials were
//! last compiled as 3 or 4. Other versions and text KV3 are rejected.
mod reader;
#[cfg(test)]
mod tests;
mod value;

use crate::{Resource, Result, SourceAssetError};

use reader::{Context, Lanes, Reader};
pub use value::Kv3Value;

// Inferno's current PHYS blob alone is 141,610,742 bytes. The total remains
// bounded before decompression; smaller maps allocate only their declared size.
pub(super) const MAX_BYTES: usize = 256 * 1024 * 1024;
const MAX_VALUES: usize = 4_000_000;
const MAGIC: u32 = 0x4b56_3300;
pub(super) const TRAILER: u32 = 0xffee_dd00;
const LZ4_FRAME: usize = 16 * 1024;
const LZ4_WINDOW: usize = 64 * 1024;

pub(super) fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidKv3(message.into())
}

/// Decode the `PHYS` block of a compiled world physics model.
pub fn decode_physics_kv3(resource: &[u8]) -> Result<Kv3Value> {
    if resource.len() > MAX_BYTES {
        return Err(invalid("resource exceeds physics input limit"));
    }
    let parsed = Resource::parse(resource)?;
    if parsed.declared_size() != resource.len() {
        return Err(invalid("resource length does not match header"));
    }
    decode_kv3(parsed.required(*b"PHYS")?.data)
}

fn decompress(input: &mut Reader<'_>, method: u32, packed: usize, size: usize) -> Result<Vec<u8>> {
    if size > MAX_BYTES {
        return Err(invalid("decompressed buffer exceeds limit"));
    }
    let bytes = input.take(if method == 0 { size } else { packed })?;
    let out = match method {
        0 => bytes.to_vec(),
        1 => {
            lz4_flex::block::decompress(bytes, size).map_err(|error| invalid(error.to_string()))?
        }
        2 => zstd::bulk::decompress(bytes, size).map_err(|error| invalid(error.to_string()))?,
        _ => return Err(invalid("unsupported KV3 compression")),
    };
    if out.len() != size {
        return Err(invalid("decompressed buffer size mismatch"));
    }
    Ok(out)
}

/// LZ4 blobs are cut into frames that never span two blobs, but each frame may
/// refer back into anything decoded before it. The caller has already checked
/// that `lengths` add up to a bounded total.
fn decompress_blob_frames(
    input: &mut Reader<'_>,
    lengths: &[u8],
    frame_table: &[u8],
) -> Result<Vec<u8>> {
    let mut lengths = Reader::new(lengths);
    let mut frames = Reader::new(frame_table);
    let mut blobs = Vec::new();
    while !lengths.empty() {
        let end = blobs.len() + lengths.count()?;
        while blobs.len() < end {
            let packed = usize::from(frames.u16()?);
            let dictionary_start = blobs.len().saturating_sub(LZ4_WINDOW);
            let frame = lz4_flex::block::decompress_with_dict(
                input.take(packed)?,
                LZ4_FRAME.min(end - blobs.len()),
                &blobs[dictionary_start..],
            )
            .map_err(|error| invalid(error.to_string()))?;
            if frame.is_empty() {
                return Err(invalid("empty LZ4 blob frame"));
            }
            blobs.extend_from_slice(&frame);
        }
    }
    if !frames.empty() {
        return Err(invalid("unused LZ4 blob frames"));
    }
    Ok(blobs)
}

struct Header {
    version: u32,
    method: u32,
    /// Lane element counts of the first (before version 5, the only) buffer.
    counts: [usize; 4],
    type_count: usize,
    packed_total: usize,
    blob_count: usize,
    blob_size: usize,
    /// Decompressed and compressed sizes of each buffer.
    buffers: [(usize, usize); 2],
    second_counts: [usize; 4],
    object_count: usize,
}

impl Header {
    fn read(input: &mut Reader<'_>) -> Result<Self> {
        let magic = input.u32()?;
        let version = magic & 0xff;
        if magic & 0xffff_ff00 != MAGIC || !(3..=5).contains(&version) {
            return Err(invalid(format!(
                "only binary KV3 versions 3 to 5 are supported, got magic {magic:08x}"
            )));
        }
        input.take(16)?; // format GUID
        let method = input.u32()?;
        let dictionary = input.u16()?;
        let frame_size = usize::from(input.u16()?);
        let expected_frame = if method == 1 { LZ4_FRAME } else { 0 };
        if dictionary != 0 || method > 2 || frame_size != expected_frame {
            return Err(invalid("unsupported KV3 compression parameters"));
        }
        let [one, four, eight, type_count] = input.counts()?;
        input.take(4)?; // object and array counter hints
        let [total_size, packed_total, blob_count, blob_size] = input.counts()?;
        // Version 4 added the two-byte lane and a frame table size. The size is
        // ignored: shipped materials leave it zero although frames follow, and
        // the table is always what remains of its buffer.
        let [two, _] = if version >= 4 {
            input.counts()?
        } else {
            [0, 0]
        };
        let mut header = Self {
            version,
            method,
            counts: [one, two, four, eight],
            type_count,
            packed_total,
            blob_count,
            blob_size,
            buffers: [(total_size, packed_total), (0, 0)],
            second_counts: [0; 4],
            object_count: 0,
        };
        if version == 5 {
            let [size1, packed1, size2, packed2] = input.counts()?;
            header.buffers = [(size1, packed1), (size2, packed2)];
            header.second_counts = input.counts()?;
            input.take(4)?; // node count hint
            header.object_count = input.count()?;
            input.take(8)?; // array and element count hints
        }
        if header.buffers[0].0 + header.buffers[1].0 != total_size
            || total_size + blob_size > MAX_BYTES
            || blob_count > MAX_VALUES
            || (blob_count == 0 && blob_size != 0)
        {
            return Err(invalid(
                "KV3 total decompressed size exceeds limit or disagrees with buffers",
            ));
        }
        Ok(header)
    }

    /// Before version 5, zstd data carries the blobs in a second frame covered
    /// by the buffer's compressed size, so one decompression yields both.
    fn blobs_follow_buffer(&self) -> bool {
        self.version < 5 && self.method == 2
    }
}

/// The table of strings shared by every key and string value.
fn read_strings(count: usize, bytes: &mut Reader<'_>) -> Result<Vec<String>> {
    if count > MAX_VALUES {
        return Err(invalid("too many KV3 strings"));
    }
    let mut strings = Vec::new();
    for _ in 0..count {
        let length = bytes.bytes[bytes.position..]
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| invalid("unterminated KV3 string"))?;
        strings.push(
            std::str::from_utf8(bytes.take(length)?)
                .map_err(|_| invalid("invalid KV3 UTF-8"))?
                .to_owned(),
        );
        bytes.take(1)?;
    }
    Ok(strings)
}

/// Decode one binary KV3 resource block, such as `DATA`, `MDAT` or `PHYS`.
pub(crate) fn decode_kv3(block: &[u8]) -> Result<Kv3Value> {
    let mut input = Reader::new(block);
    let header = Header::read(&mut input)?;
    let [(size1, packed1), (size2, packed2)] = header.buffers;
    let first_size = if header.blobs_follow_buffer() {
        size1 + header.blob_size
    } else {
        size1
    };
    let mut buffer1 = decompress(&mut input, header.method, packed1, first_size)?;
    let following_blobs = buffer1.split_off(size1);
    // Earlier versions have no second stream at all, not even an empty one.
    let buffer2 = if header.version == 5 {
        decompress(&mut input, header.method, packed2, size2)?
    } else {
        Vec::new()
    };

    let mut first = Reader::new(&buffer1);
    let mut first_lanes = Lanes::read(&mut first, header.counts)?;
    let string_count = first_lanes.four.count()?;

    // Version 5 splits values over two buffers. Earlier versions keep lanes,
    // strings, types and the blob table in one.
    let mut second = Reader::new(&buffer2);
    let (main, auxiliary, objects, types, strings, table) = if header.version == 5 {
        let strings = read_strings(string_count, &mut first_lanes.one)?;
        if !first.empty() {
            return Err(invalid("unexpected bytes in first KV3 buffer"));
        }
        let objects = Reader::new(second.take(header.object_count * 4)?);
        let lanes = Lanes::read(&mut second, header.second_counts)?;
        let types = Reader::new(second.take(header.type_count)?);
        (
            lanes,
            Some(first_lanes),
            Some(objects),
            types,
            strings,
            &mut second,
        )
    } else {
        if header.counts[3] == 0 {
            first.align(8)?;
        }
        // The type count of these versions also covers the string bytes.
        let start = first.position;
        let strings = read_strings(string_count, &mut first)?;
        let type_count = header
            .type_count
            .checked_sub(first.position - start)
            .ok_or_else(|| invalid("KV3 strings overrun the type table"))?;
        let types = Reader::new(first.take(type_count)?);
        (first_lanes, None, None, types, strings, &mut first)
    };

    let blob_lengths = table.take(header.blob_count * 4)?;
    table.trailer()?;
    let mut blobs = Vec::new();
    if header.blob_count > 0 {
        let mut lengths = Reader::new(blob_lengths);
        let mut declared = 0_usize;
        while !lengths.empty() {
            declared = declared.saturating_add(lengths.count()?);
        }
        if declared != header.blob_size {
            return Err(invalid("blob lengths disagree with the declared blob size"));
        }
        blobs = match header.method {
            1 => decompress_blob_frames(&mut input, blob_lengths, table.rest())?,
            _ if header.blobs_follow_buffer() => following_blobs,
            method => {
                let packed = if method == 0 {
                    0
                } else {
                    header
                        .packed_total
                        .checked_sub(packed1 + packed2)
                        .ok_or_else(|| invalid("invalid compressed total"))?
                };
                decompress(&mut input, method, packed, header.blob_size)?
            }
        };
        input.trailer()?;
    }
    if !table.empty() || !input.empty() {
        return Err(invalid("trailing KV3 bytes"));
    }

    let mut context = Context {
        main,
        auxiliary,
        types,
        objects,
        blob_lengths: Reader::new(blob_lengths),
        blobs: Reader::new(&blobs),
        strings,
        remaining: MAX_VALUES,
        string_bytes_remaining: MAX_BYTES,
    };
    let kind = context.kind()?;
    let value = context.value(kind, 0, false)?;
    if !context.main.empty()
        || context
            .auxiliary
            .as_ref()
            .is_some_and(|lanes| !lanes.empty())
        || context.objects.as_ref().is_some_and(|lane| !lane.empty())
        || !context.types.empty()
        || !context.blob_lengths.empty()
        || !context.blobs.empty()
    {
        return Err(invalid("unconsumed KV3 values"));
    }
    Ok(value)
}
