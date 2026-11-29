//! Bounded binary KV3 reader for compiled Source 2 resource blocks.
//!
//! Format reference: `ValveResourceFormat` `BinaryKV3.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../licenses/ValveResourceFormat-MIT.txt.
//!
//! Versions 3, 4 and 5 are read because shipped CS2 content holds all three:
//! models, worlds and physics are version 5, while a few Mirage materials were
//! last compiled as 3 or 4. Other versions and text KV3 are rejected.
use std::collections::BTreeMap;

use crate::{Resource, Result, SourceAssetError};

// Inferno's current PHYS blob alone is 141,610,742 bytes. The total remains
// bounded before decompression; smaller maps allocate only their declared size.
const MAX_BYTES: usize = 256 * 1024 * 1024;
const MAX_VALUES: usize = 4_000_000;
const MAGIC: u32 = 0x4b56_3300;
const TRAILER: u32 = 0xffee_dd00;
const LZ4_FRAME: usize = 16 * 1024;
const LZ4_WINDOW: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Kv3Value {
    Null,
    Bool(bool),
    Integer(i64),
    Unsigned(u64),
    Float(f64),
    String(String),
    Blob(Vec<u8>),
    Array(Vec<Self>),
    Object(BTreeMap<String, Self>),
}

fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidKv3(message.into())
}

/// Typed access to decoded data. Compiled resources store one field with
/// whichever numeric width fits its value, so the numeric accessors convert
/// between widths and fail only when a value does not fit.
impl Kv3Value {
    /// The named member, or `None` when this is not an object or lacks the key.
    pub fn get(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Object(object) => object.get(name),
            _ => None,
        }
    }

    /// A member the caller requires.
    pub fn field(&self, name: &str) -> Result<&Self> {
        self.object()?
            .get(name)
            .ok_or_else(|| invalid(format!("missing field {name}")))
    }

    pub fn object(&self) -> Result<&BTreeMap<String, Self>> {
        match self {
            Self::Object(object) => Ok(object),
            other => Err(other.mismatch("object")),
        }
    }

    pub fn array(&self) -> Result<&[Self]> {
        match self {
            Self::Array(array) => Ok(array),
            other => Err(other.mismatch("array")),
        }
    }

    pub fn string(&self) -> Result<&str> {
        match self {
            Self::String(value) => Ok(value),
            other => Err(other.mismatch("string")),
        }
    }

    pub fn blob(&self) -> Result<&[u8]> {
        match self {
            Self::Blob(value) => Ok(value),
            other => Err(other.mismatch("binary blob")),
        }
    }

    pub fn boolean(&self) -> Result<bool> {
        match self {
            Self::Bool(value) => Ok(*value),
            other => Err(other.mismatch("boolean")),
        }
    }

    pub fn integer(&self) -> Result<i64> {
        match self {
            Self::Integer(value) => Ok(*value),
            Self::Unsigned(value) => {
                i64::try_from(*value).map_err(|_| invalid("integer exceeds the signed range"))
            }
            other => Err(other.mismatch("integer")),
        }
    }

    pub fn unsigned(&self) -> Result<u64> {
        match self {
            Self::Unsigned(value) => Ok(*value),
            Self::Integer(value) => {
                u64::try_from(*value).map_err(|_| invalid("unexpected negative integer"))
            }
            other => Err(other.mismatch("integer")),
        }
    }

    /// A non-negative integer used to address a table or block.
    pub fn index(&self) -> Result<usize> {
        usize::try_from(self.unsigned()?).map_err(|_| invalid("index is not representable"))
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "integers stored in float fields are small authored constants"
    )]
    pub fn float(&self) -> Result<f64> {
        match self {
            Self::Float(value) => Ok(*value),
            Self::Integer(value) => Ok(*value as f64),
            Self::Unsigned(value) => Ok(*value as f64),
            other => Err(other.mismatch("number")),
        }
    }

    /// A fixed-length numeric array such as a position, colour or matrix row.
    /// Range and finiteness rules belong to the caller.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "compiled vectors are authored in single precision"
    )]
    pub fn vector<const N: usize>(&self) -> Result<[f32; N]> {
        let values = self.array()?;
        if values.len() != N {
            return Err(invalid(format!(
                "expected {N} components, got {}",
                values.len()
            )));
        }
        let mut vector = [0.0; N];
        for (component, value) in vector.iter_mut().zip(values) {
            *component = value.float()? as f32;
        }
        Ok(vector)
    }

    fn mismatch(&self, expected: &str) -> SourceAssetError {
        let actual = match self {
            Self::Null => "null",
            Self::Bool(_) => "boolean",
            Self::Integer(_) | Self::Unsigned(_) => "integer",
            Self::Float(_) => "float",
            Self::String(_) => "string",
            Self::Blob(_) => "binary blob",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        };
        invalid(format!("expected {expected}, got {actual}"))
    }
}

#[derive(Default)]
struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(size)
            .ok_or_else(|| invalid("offset overflow"))?;
        let value = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| invalid("truncated data"))?;
        self.position = end;
        Ok(value)
    }
    fn rest(&mut self) -> &'a [u8] {
        let value = &self.bytes[self.position..];
        self.position = self.bytes.len();
        value
    }
    fn number<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?
            .try_into()
            .map_err(|_| invalid("invalid number"))
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.number()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.number()?))
    }
    fn count(&mut self) -> Result<usize> {
        let count = self.u32()? as usize;
        if count > MAX_BYTES {
            return Err(invalid(format!(
                "count {count} at byte {} exceeds allocation limit {MAX_BYTES}",
                self.position - 4
            )));
        }
        Ok(count)
    }
    fn counts<const N: usize>(&mut self) -> Result<[usize; N]> {
        let mut counts = [0; N];
        for count in &mut counts {
            *count = self.count()?;
        }
        Ok(counts)
    }
    fn trailer(&mut self) -> Result<()> {
        if self.u32()? != TRAILER {
            return Err(invalid("invalid KV3 trailer"));
        }
        Ok(())
    }
    fn align(&mut self, alignment: usize) -> Result<()> {
        let padding = (alignment - self.position % alignment) % alignment;
        self.take(padding)?;
        Ok(())
    }
    fn empty(&self) -> bool {
        self.position == self.bytes.len()
    }
}

#[derive(Default)]
struct Lanes<'a> {
    one: Reader<'a>,
    two: Reader<'a>,
    four: Reader<'a>,
    eight: Reader<'a>,
}

impl<'a> Lanes<'a> {
    fn read(reader: &mut Reader<'a>, counts: [usize; 4]) -> Result<Self> {
        let mut lanes: [Reader<'a>; 4] = Default::default();
        for ((lane, count), width) in lanes.iter_mut().zip(counts).zip([1, 2, 4, 8]) {
            if count > 0 {
                reader.align(width)?;
            }
            *lane = Reader::new(
                reader.take(
                    count
                        .checked_mul(width)
                        .ok_or_else(|| invalid("lane size overflow"))?,
                )?,
            );
        }
        let [one, two, four, eight] = lanes;
        Ok(Self {
            one,
            two,
            four,
            eight,
        })
    }
    fn empty(&self) -> bool {
        self.one.empty() && self.two.empty() && self.four.empty() && self.eight.empty()
    }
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

struct Context<'a> {
    main: Lanes<'a>,
    /// Version 5 elements of auxiliary arrays live in the first buffer's lanes.
    auxiliary: Option<Lanes<'a>>,
    types: Reader<'a>,
    /// Version 5 stores object member counts apart from the four-byte lane.
    objects: Option<Reader<'a>>,
    blob_lengths: Reader<'a>,
    blobs: Reader<'a>,
    strings: Vec<String>,
    remaining: usize,
    string_bytes_remaining: usize,
}

impl<'a> Context<'a> {
    fn kind(&mut self) -> Result<u8> {
        let kind = self.types.byte()?;
        // Each high bit announces one extra byte: a value flag, then a byte no
        // known writer sets. Neither changes the stored value.
        for bit in [0x80, 0x40] {
            if kind & bit != 0 {
                self.types.byte()?;
            }
        }
        Ok(kind & 0x3f)
    }

    /// Only primitive elements move to the auxiliary lanes. Strings, lengths
    /// and anything nested in a container are read from the main lanes.
    fn lane(&mut self, auxiliary: bool) -> &mut Lanes<'a> {
        match &mut self.auxiliary {
            Some(lanes) if auxiliary => lanes,
            _ => &mut self.main,
        }
    }

    fn string(&mut self) -> Result<String> {
        let index = self.main.four.u32()?;
        if index == u32::MAX {
            return Ok(String::new());
        }
        let value = self
            .strings
            .get(index as usize)
            .ok_or_else(|| invalid("KV3 string index outside table"))?;
        self.string_bytes_remaining = self
            .string_bytes_remaining
            .checked_sub(value.len())
            .ok_or_else(|| invalid("expanded KV3 strings exceed allocation budget"))?;
        Ok(value.clone())
    }

    fn value(&mut self, kind: u8, depth: usize, auxiliary: bool) -> Result<Kv3Value> {
        if depth > 64 || self.remaining == 0 {
            return Err(invalid("KV3 nesting or value limit exceeded"));
        }
        self.remaining -= 1;
        Ok(match kind {
            1 => Kv3Value::Null,
            2 => Kv3Value::Bool(self.lane(auxiliary).one.byte()? != 0),
            3 => Kv3Value::Integer(i64::from_le_bytes(self.lane(auxiliary).eight.number()?)),
            4 => Kv3Value::Unsigned(u64::from_le_bytes(self.lane(auxiliary).eight.number()?)),
            5 => Kv3Value::Float(f64::from_le_bytes(self.lane(auxiliary).eight.number()?)),
            6 => Kv3Value::String(self.string()?),
            7 => {
                let length = self.blob_lengths.count()?;
                Kv3Value::Blob(self.blobs.take(length)?.to_vec())
            }
            8 | 10 | 24 | 25 => {
                let count = if kind >= 24 {
                    usize::from(self.main.one.byte()?)
                } else {
                    self.main.four.count()?
                };
                if count > self.remaining {
                    return Err(invalid(format!(
                        "KV3 array type {kind} count {count} exceeds remaining value budget {}",
                        self.remaining
                    )));
                }
                let subtype = if kind == 8 { None } else { Some(self.kind()?) };
                let mut array = Vec::new();
                for _ in 0..count {
                    let child = if let Some(subtype) = subtype {
                        subtype
                    } else {
                        self.kind()?
                    };
                    array.push(self.value(child, depth + 1, kind == 25)?);
                }
                Kv3Value::Array(array)
            }
            9 => {
                let count = match &mut self.objects {
                    Some(objects) => objects.count()?,
                    None => self.main.four.count()?,
                };
                if count > self.remaining {
                    return Err(invalid("KV3 object exceeds value budget"));
                }
                let mut object = BTreeMap::new();
                for _ in 0..count {
                    let child = self.kind()?;
                    let name = self.string()?;
                    let value = self.value(child, depth + 1, false)?;
                    if object.insert(name, value).is_some() {
                        return Err(invalid("duplicate KV3 object key"));
                    }
                }
                Kv3Value::Object(object)
            }
            11 => Kv3Value::Integer(i64::from(i32::from_le_bytes(
                self.lane(auxiliary).four.number()?,
            ))),
            12 => Kv3Value::Unsigned(u64::from(self.lane(auxiliary).four.u32()?)),
            13 | 14 => Kv3Value::Bool(kind == 13),
            15 | 16 => Kv3Value::Integer(i64::from(kind - 15)),
            17 | 18 => Kv3Value::Float(f64::from(kind - 17)),
            19 => Kv3Value::Float(f64::from(f32::from_le_bytes(
                self.lane(auxiliary).four.number()?,
            ))),
            20 => Kv3Value::Integer(i64::from(i16::from_le_bytes(
                self.lane(auxiliary).two.number()?,
            ))),
            21 => Kv3Value::Unsigned(u64::from(self.lane(auxiliary).two.u16()?)),
            22 => Kv3Value::Integer(i64::from(i8::from_le_bytes(
                self.lane(auxiliary).one.number()?,
            ))),
            23 => Kv3Value::Unsigned(u64::from(self.lane(auxiliary).one.byte()?)),
            26 | 27 => Kv3Value::Unsigned(u64::from(kind - 26)),
            _ => return Err(invalid(format!("unsupported KV3 node type {kind}"))),
        })
    }
}

#[cfg(test)]
mod tests {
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
}
