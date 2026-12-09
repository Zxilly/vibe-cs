use crate::smoke_density::{Seed, SmokeDensity};

struct JournalFrame {
    sequence: u16,
    stop_seeding: bool,
    seeds: Option<Vec<Seed>>,
    masks: Vec<(u16, u64)>,
}

pub(crate) struct SmokeJournal {
    input: Vec<u8>,
    density: SmokeDensity,
    next_sequence: usize,
}

impl SmokeJournal {
    pub(crate) fn new(origin: [f32; 3]) -> Self {
        Self {
            input: Vec::new(),
            density: SmokeDensity::new(origin),
            next_sequence: 0,
        }
    }

    /// Offsets normally append. A parallel parser chunk can start from a full
    /// snapshot, in which case the already validated prefix is shared.
    pub(crate) fn update(
        &mut self,
        offset: usize,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>, &'static str> {
        let delta = if offset == self.input.len() {
            bytes
        } else if offset == 0 && bytes.starts_with(&self.input) {
            &bytes[self.input.len()..]
        } else if offset == 0 && self.input.starts_with(bytes) {
            return Ok(None);
        } else {
            return Err("discontinuous smoke journal byte offset");
        };
        if delta.is_empty() {
            return Ok(None);
        }
        let frames = read_frames(delta, self.next_sequence)?;
        let count = frames.len();
        for frame in frames {
            self.density.step(
                frame.sequence,
                frame.stop_seeding,
                frame.seeds.as_deref(),
                &frame.masks,
            )?;
        }
        self.input.extend_from_slice(delta);
        self.next_sequence += count;
        Ok(Some(self.density.encode_cells()))
    }
}

fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Result<&'a [u8], &'static str> {
    let (taken, rest) = bytes
        .split_at_checked(count)
        .ok_or("truncated smoke journal")?;
    *bytes = rest;
    Ok(taken)
}

fn word(bytes: &mut &[u8]) -> Result<u16, &'static str> {
    Ok(u16::from_le_bytes(take(bytes, 2)?.try_into().unwrap()))
}

/// Decoded 8-byte `m_VoxelFrameData` seed record: `[x, y, z, state0, age_f32_le]`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SmokeSeedRecord {
    x: u8,
    y: u8,
    z: u8,
    state0: u8,
    age: f32,
}

impl SmokeSeedRecord {
    fn decode(raw: [u8; 8]) -> Result<Self, &'static str> {
        let record = Self {
            x: raw[0],
            y: raw[1],
            z: raw[2],
            state0: raw[3],
            age: f32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]),
        };
        if [record.x, record.y, record.z]
            .into_iter()
            .any(|axis| axis >= 32)
            || !record.age.is_finite()
        {
            return Err("invalid smoke seed");
        }
        Ok(record)
    }
}

fn read_frames(mut bytes: &[u8], first_sequence: usize) -> Result<Vec<JournalFrame>, &'static str> {
    let mut frames = Vec::new();
    while !bytes.is_empty() {
        let sequence = word(&mut bytes)?;
        if usize::from(sequence) != first_sequence + frames.len() {
            return Err("noncontiguous smoke sequence");
        }
        let length = usize::from(word(&mut bytes)?);
        let mut payload = take(&mut bytes, length)?;
        let header = take(&mut payload, 2)?;
        let flags = header[1];
        if flags & !3 != 0 {
            return Err("unsupported smoke frame flags");
        }
        let seeds = if flags & 1 != 0 {
            let count = usize::from(take(&mut payload, 1)?[0]);
            let mut seeds = Vec::with_capacity(count);
            for &raw in take(&mut payload, count * 8)?.as_chunks::<8>().0 {
                let record = SmokeSeedRecord::decode(raw)?;
                seeds.push(Seed {
                    position: [record.x, record.y, record.z],
                    age: record.age,
                });
            }
            Some(seeds)
        } else {
            None
        };
        let mut masks = Vec::new();
        if flags & 2 != 0 {
            let count = usize::from(word(&mut payload)?);
            for raw in take(&mut payload, count * 10)?.as_chunks::<10>().0 {
                let tile = u16::from_le_bytes(raw[..2].try_into().unwrap());
                if tile >= 512 {
                    return Err("smoke tile outside grid");
                }
                masks.push((tile, u64::from_le_bytes(raw[2..].try_into().unwrap())));
            }
        }
        if payload != [0] {
            return Err("unsupported smoke auxiliary records");
        }
        frames.push(JournalFrame {
            sequence,
            stop_seeding: header[0] != 0,
            seeds,
            masks,
        });
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_checkpoint_and_cold_start_share_the_same_cells() {
        let first = [0, 0, 12, 0, 0, 1, 1, 16, 16, 16, 5, 0, 0, 0, 0, 0];
        let second = [1, 0, 3, 0, 1, 0, 0];
        let full = [first.as_slice(), &second].concat();
        let mut journal = SmokeJournal::new([0.; 3]);
        let a = journal.update(0, &first).unwrap().unwrap();
        assert!(a.len() >= 5);
        assert!(journal.update(0, &first).unwrap().is_none());
        assert!(journal.update(first.len() + 1, &second).is_err());
        assert!(journal.update(first.len(), &[1, 0, 15, 0]).is_err());
        let b = journal.update(first.len(), &second).unwrap().unwrap();
        assert_eq!(
            SmokeJournal::new([0.; 3]).update(0, &full).unwrap(),
            Some(b)
        );
        assert!(journal.update(0, &full).unwrap().is_none());
    }

    #[test]
    fn smoke_seed_record_decodes_age_from_bytes_4_to_8_ignoring_state0() {
        let age = 0.75_f32;
        let age_b = age.to_le_bytes();
        let raw = [12, 18, 5, 0xFF, age_b[0], age_b[1], age_b[2], age_b[3]];
        let rec = SmokeSeedRecord::decode(raw).expect("valid seed");
        assert_eq!((rec.x, rec.y, rec.z, rec.state0), (12, 18, 5, 0xFF));
        assert!((rec.age - 0.75).abs() < 1e-6);
    }
}
