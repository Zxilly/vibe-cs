use std::collections::BTreeMap;

use crate::Result;

use super::{Kv3Value, MAX_BYTES, TRAILER, invalid};

#[derive(Default)]
pub(super) struct Reader<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) position: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }
    pub(super) fn take(&mut self, size: usize) -> Result<&'a [u8]> {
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
    pub(super) fn rest(&mut self) -> &'a [u8] {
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
    pub(super) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.number()?))
    }
    pub(super) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.number()?))
    }
    pub(super) fn count(&mut self) -> Result<usize> {
        let count = self.u32()? as usize;
        if count > MAX_BYTES {
            return Err(invalid(format!(
                "count {count} at byte {} exceeds allocation limit {MAX_BYTES}",
                self.position - 4
            )));
        }
        Ok(count)
    }
    pub(super) fn counts<const N: usize>(&mut self) -> Result<[usize; N]> {
        let mut counts = [0; N];
        for count in &mut counts {
            *count = self.count()?;
        }
        Ok(counts)
    }
    pub(super) fn trailer(&mut self) -> Result<()> {
        if self.u32()? != TRAILER {
            return Err(invalid("invalid KV3 trailer"));
        }
        Ok(())
    }
    pub(super) fn align(&mut self, alignment: usize) -> Result<()> {
        let padding = (alignment - self.position % alignment) % alignment;
        self.take(padding)?;
        Ok(())
    }
    pub(super) fn empty(&self) -> bool {
        self.position == self.bytes.len()
    }
}

#[derive(Default)]
pub(super) struct Lanes<'a> {
    pub(super) one: Reader<'a>,
    pub(super) two: Reader<'a>,
    pub(super) four: Reader<'a>,
    pub(super) eight: Reader<'a>,
}

impl<'a> Lanes<'a> {
    pub(super) fn read(reader: &mut Reader<'a>, counts: [usize; 4]) -> Result<Self> {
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
    pub(super) fn empty(&self) -> bool {
        self.one.empty() && self.two.empty() && self.four.empty() && self.eight.empty()
    }
}

pub(super) struct Context<'a> {
    pub(super) main: Lanes<'a>,
    /// Version 5 elements of auxiliary arrays live in the first buffer's lanes.
    pub(super) auxiliary: Option<Lanes<'a>>,
    pub(super) types: Reader<'a>,
    /// Version 5 stores object member counts apart from the four-byte lane.
    pub(super) objects: Option<Reader<'a>>,
    pub(super) blob_lengths: Reader<'a>,
    pub(super) blobs: Reader<'a>,
    pub(super) strings: Vec<String>,
    pub(super) remaining: usize,
    pub(super) string_bytes_remaining: usize,
}

impl<'a> Context<'a> {
    pub(super) fn kind(&mut self) -> Result<u8> {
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

    pub(super) fn value(&mut self, kind: u8, depth: usize, auxiliary: bool) -> Result<Kv3Value> {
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
