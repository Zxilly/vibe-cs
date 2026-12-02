use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use ts_rs::TS;

const CELLS: usize = 32 * 32 * 32;
const MAX_PACKED_BYTES: usize = CELLS * 5;
/// Two u16 values are reserved in the ARPL field reference.
pub const REPLAY_MAX_SMOKE_KEYFRAMES: usize = u16::MAX as usize - 2;

/// One native 10 Hz smoke simulation step, at its observed demo tick.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReplaySmokeKeyframe {
    pub tick: u64,
    /// Server clock from the packet's `CNETMsg_Tick`, used by the noise material.
    pub server_tick: u32,
    /// Ordered spans: tagged u16 start, u16 count, then one nonzero byte per cell.
    /// Start bit 15 denotes smoke extended into a collision cell for filtering.
    #[serde(serialize_with = "write_cells", deserialize_with = "read_cells")]
    #[ts(type = "Uint8Array | number[]")]
    pub cells: Vec<u8>,
}

fn write_cells<S: Serializer>(cells: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_bytes(cells)
}

fn read_cells<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    struct Bytes;

    impl<'de> de::Visitor<'de> for Bytes {
        type Value = Vec<u8>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("bounded packed smoke cells")
        }

        fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<Vec<u8>, E> {
            if value.len() > MAX_PACKED_BYTES {
                return Err(E::invalid_length(value.len(), &self));
            }
            Ok(value.to_vec())
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut sequence: A) -> Result<Vec<u8>, A::Error> {
            let size = sequence.size_hint().unwrap_or_default();
            if size > MAX_PACKED_BYTES {
                return Err(de::Error::invalid_length(size, &self));
            }
            let mut bytes = Vec::with_capacity(size);
            while let Some(byte) = sequence.next_element()? {
                if bytes.len() == MAX_PACKED_BYTES {
                    return Err(de::Error::invalid_length(MAX_PACKED_BYTES + 1, &self));
                }
                bytes.push(byte);
            }
            Ok(bytes)
        }
    }
    deserializer.deserialize_bytes(Bytes)
}

/// Validate a shared field once at the serialization boundary and count its memory.
///
/// # Errors
/// Returns an error for unordered times, overlapping spans, or out-of-grid cells.
pub fn smoke_field_size(frames: &[ReplaySmokeKeyframe]) -> Result<usize, &'static str> {
    if frames.len() > REPLAY_MAX_SMOKE_KEYFRAMES
        || frames.windows(2).any(|pair| pair[0].tick >= pair[1].tick)
    {
        return Err("invalid smoke field timeline");
    }
    let mut bytes = size_of_val(frames);
    for frame in frames {
        let mut data = frame.cells.as_slice();
        let mut last = 0;
        while let Some((header, rest)) = data.split_first_chunk::<4>() {
            let start = usize::from(u16::from_le_bytes([header[0], header[1]]) & 0x7fff);
            let count = usize::from(u16::from_le_bytes([header[2], header[3]]));
            let Some((values, remaining)) = rest.split_at_checked(count) else {
                return Err("truncated smoke field span");
            };
            if start < last || count == 0 || start + count > CELLS || values.contains(&0) {
                return Err("invalid smoke field span");
            }
            last = start + count;
            data = remaining;
        }
        if !data.is_empty() {
            return Err("truncated smoke field span header");
        }
        bytes = bytes
            .checked_add(frame.cells.len())
            .ok_or("smoke field size overflow")?;
    }
    Ok(bytes)
}
