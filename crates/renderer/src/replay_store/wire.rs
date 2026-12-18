use flate2::{Crc, Decompress, FlushDecompress, Status};
use serde::{Deserialize, de::DeserializeOwned};

use super::{ReplayStoreError, Result};

pub(super) const HEADER: &[u8; 8] = b"ARPL\x11\0\x01\0";
pub(super) const MAX_BYTES: usize = 128 * 1024 * 1024;
pub(super) const MAX_FRAMES: usize = 100_000;
pub(crate) const MAX_PLAYERS: usize = 64;
pub(super) const MAX_PLAYER_RECORDS: usize = 1_000_000;
pub(super) const MAX_EFFECT_RECORDS: usize = 1_000_000;
pub(super) const MAX_STRINGS: usize = 16_384;
pub(super) const MAX_LOOKS: usize = 16_384;
pub(super) const MAX_FIRES: usize = 100_000;
pub(super) const MAX_FIRES_PER_FRAME: usize = 512;
pub(super) const MAX_TRACES: usize = 1_000_000;
pub(super) const MAX_HE: usize = 65_536;
pub(super) const MAX_COMBAT_EVENTS: usize = 100_000;
pub(super) const MAX_PROPS: usize = 4_096;
pub(super) const MAX_PROP_STATES: usize = 1_000_000;
const MAX_TEXT: usize = 512;
const MAX_JSON: usize = 64 * 1024;

pub(super) fn require(valid: bool, field: &'static str) -> Result<()> {
    if valid {
        Ok(())
    } else {
        Err(ReplayStoreError::Invalid(field))
    }
}

pub(super) fn inflate(bytes: &[u8]) -> Result<Vec<u8>> {
    const CHUNK: usize = 256 * 1024;
    require(bytes.len() <= MAX_BYTES, "compressed replay size")?;
    let mut reader = Reader(bytes);
    require(reader.raw(HEADER.len())? == HEADER, "ARPL v17 header")?;
    let len = reader.count(MAX_BYTES, "inflated replay size")?;
    let checksum = reader.u32()?;
    let input = reader.0;
    let mut decoder = Decompress::new(true);
    let mut payload = Vec::with_capacity(len);
    let mut crc = Crc::new();
    let mut in_pos = 0usize;
    let mut crc_pos = 0usize;
    // Decompress directly into `payload`'s pre-allocated capacity in L2-friendly slices
    // and feed each freshly written slice into CRC32 while it is still hot in cache.
    loop {
        let before_in = decoder.total_in() as usize;
        let before_out = payload.len();
        let target_cap = (before_out + CHUNK).min(len.saturating_add(1));
        if payload.capacity() < target_cap {
            payload.reserve(target_cap - payload.len());
        }
        let prev_total_out = decoder.total_out();
        let status = decoder
            .decompress_vec(&input[in_pos..], &mut payload, FlushDecompress::None)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        let produced = (decoder.total_out() - prev_total_out) as usize;
        in_pos = decoder.total_in() as usize;
        if payload.len() > len {
            return Err(ReplayStoreError::Invalid("inflated replay length"));
        }
        if payload.len() > crc_pos {
            crc.update(&payload[crc_pos..]);
            crc_pos = payload.len();
        }
        match status {
            Status::StreamEnd => break,
            Status::Ok => {
                if in_pos == before_in && produced == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "truncated zlib stream",
                    )
                    .into());
                }
            }
            Status::BufError => {
                if in_pos >= input.len() && produced == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "truncated zlib stream",
                    )
                    .into());
                }
            }
        }
    }
    require(payload.len() == len, "inflated replay length")?;
    require(
        decoder.total_in() == input.len() as u64,
        "zlib trailing bytes",
    )?;
    require(crc.sum() == checksum, "ARPL CRC32")?;
    Ok(payload)
}

#[derive(Debug)]
pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn raw(&mut self, len: usize) -> Result<&'a [u8]> {
        let (value, rest) = self
            .0
            .split_at_checked(len)
            .ok_or(ReplayStoreError::Invalid("truncated replay"))?;
        self.0 = rest;
        Ok(value)
    }

    pub(super) fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (value, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(ReplayStoreError::Invalid("truncated replay"))?;
        self.0 = rest;
        Ok(*value)
    }

    pub(super) fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes::<1>()?[0])
    }
    pub(super) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }
    pub(super) fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_le_bytes(self.bytes()?))
    }
    pub(super) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    pub(super) fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.bytes()?))
    }

    pub(super) fn flag(&mut self) -> Result<bool> {
        let value = self.u8()?;
        require(value <= 1, "boolean flag")?;
        Ok(value == 1)
    }

    pub(super) fn handle(&mut self) -> Result<u32> {
        let [a, b, c] = self.bytes()?;
        let value = u32::from_le_bytes([a, b, c, 0]);
        require(value != 0xff_ffff && value & 0x3fff != 0, "entity handle")?;
        Ok(value)
    }

    pub(super) fn count(&mut self, limit: usize, field: &'static str) -> Result<usize> {
        let len = self.u32()? as usize;
        require(len <= limit, field)?;
        Ok(len)
    }

    pub(super) fn text(&mut self) -> Result<String> {
        let len = usize::from(self.u16()?);
        require(len <= MAX_TEXT, "string length")?;
        let value = std::str::from_utf8(self.raw(len)?)
            .map_err(|_| ReplayStoreError::Invalid("string UTF-8"))?;
        Ok(value.to_owned())
    }

    pub(super) fn json<T: DeserializeOwned>(&mut self) -> Result<T> {
        let len = self.count(MAX_JSON, "JSON record length")?;
        Ok(serde_json::from_slice(self.raw(len)?)?)
    }

    pub(super) fn delta(&mut self) -> Result<i32> {
        let mut encoded = 0;
        for shift in (0..=28).step_by(7) {
            let byte = self.u8()?;
            require(shift != 28 || byte <= 15, "coordinate delta overflow")?;
            encoded |= u32::from(byte & 127) << shift;
            if byte < 128 {
                require(shift == 0 || byte != 0, "noncanonical coordinate delta")?;
                return Ok((encoded >> 1) as i32 ^ -((encoded & 1) as i32));
            }
        }
        Err(ReplayStoreError::Invalid("coordinate delta"))
    }

    pub(super) fn position(&mut self, previous: &mut [i32; 3]) -> Result<[f32; 3]> {
        for axis in &mut *previous {
            let position = i64::from(*axis) + i64::from(self.delta()?);
            require(position.abs() <= 16_000_000, "position bounds")?;
            *axis = position as i32;
        }
        Ok(previous.map(|axis| axis as f32 / 16.0))
    }

    pub(super) fn angle(&mut self) -> Result<f32> {
        Ok(f32::from(self.i16()?) / 128.0)
    }

    pub(super) fn vector(&mut self, max: f32) -> Result<[f32; 3]> {
        let vector = [self.f32()?, self.f32()?, self.f32()?];
        require(vector.iter().all(|axis| axis.abs() <= max), "vector bounds")?;
        Ok(vector)
    }

    pub(super) fn optional<T>(
        &mut self,
        present: bool,
        read: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        present.then(|| read(self)).transpose()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CacheState {
    Hit,
    Generated,
    Bypassed,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CacheMetadata {
    #[serde(rename = "state")]
    _state: CacheState,
    #[serde(rename = "key", deserialize_with = "Deserialize::deserialize")]
    _key: Option<String>,
    bytes: u64,
    #[serde(rename = "generated_at", deserialize_with = "Deserialize::deserialize")]
    _generated_at: Option<String>,
    #[serde(rename = "repaired")]
    _repaired: bool,
    #[serde(rename = "reason", deserialize_with = "Deserialize::deserialize")]
    _reason: Option<String>,
}

impl CacheMetadata {
    pub(super) fn validate(&self) -> Result<()> {
        require(self.bytes < 1 << 53, "cache metadata size")
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FidelityMode {
    EntitySnapshots,
    Hybrid,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Fidelity {
    #[serde(rename = "mode")]
    _mode: FidelityMode,
    pub(super) frame_count: usize,
    pub(super) tick_rate: f64,
    pub(super) start_tick: u32,
    pub(super) end_tick: u32,
    positioned_event_count: usize,
}

impl Fidelity {
    pub(super) fn validate(&self) -> Result<()> {
        require(
            (8.0..=1024.0).contains(&self.tick_rate)
                && self.start_tick <= self.end_tick
                && self.frame_count <= MAX_FRAMES
                && (self.frame_count != 0 || (self.start_tick == 0 && self.end_tick == 0))
                && self.positioned_event_count <= MAX_EFFECT_RECORDS,
            "fidelity metadata",
        )
    }

    pub(super) fn check_table(&self, count: usize) -> Result<()> {
        require(
            self.frame_count != 0 || count == 0,
            "event table without frames",
        )
    }
}
