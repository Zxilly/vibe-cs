use vibe_cs_domain::ReplaySmokeRun;

use crate::smoke_density::{Seed, SmokeDensity};

const DENSITY_AT_FULL_OPACITY: f32 = 8.0;
const DENSITY_LEVELS: f32 = 15.0;

struct JournalFrame {
    sequence: u16,
    stop_seeding: bool,
    seeds: Option<Vec<Seed>>,
    masks: Vec<(u16, u64)>,
}

impl JournalFrame {
    fn should_publish(&self, was_stopped: bool) -> bool {
        let interval = if self.sequence < 24 {
            4
        } else if self.stop_seeding {
            6
        } else {
            12
        };
        self.sequence.is_multiple_of(interval)
            || was_stopped != self.stop_seeding
            || self.seeds.is_some()
            || !self.masks.is_empty()
    }
}

#[derive(Default)]
pub(crate) struct SmokeJournal<'a> {
    input: &'a [u32],
    origin_bits: [u32; 3],
    density: Option<SmokeDensity>,
    next_sequence: usize,
    stopped: bool,
}

impl<'a> SmokeJournal<'a> {
    pub(crate) fn update(
        &mut self,
        input: &'a [u32],
        origin: [f32; 3],
    ) -> Result<Option<Vec<ReplaySmokeRun>>, &'static str> {
        let origin_bits = origin.map(f32::to_bits);
        let append = self.density.is_some()
            && self.origin_bits == origin_bits
            && input.starts_with(self.input);
        let (start, expected) = if append {
            (self.input.len(), self.next_sequence)
        } else {
            (0, 0)
        };
        let suffix = &input[start..];
        if suffix.is_empty() {
            return Ok(None);
        }

        let bytes = suffix
            .iter()
            .copied()
            .map(u8::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "invalid smoke journal byte")?;
        // Validate the entire suffix before advancing an existing simulation. A
        // corrupt partial snapshot must not change the last accepted frame.
        let frames = read_frames(&bytes, expected)?;
        let mut stopped = append && self.stopped;
        // Every record advances the solver. Publish by journal sequence so a
        // whole replay and a round starting mid-smoke select the same density.
        let mut publish = None;
        for frame in &frames {
            if frame.should_publish(stopped) {
                publish = Some(frame.sequence);
            }
            stopped = frame.stop_seeding;
        }
        if !append {
            self.density = Some(SmokeDensity::new(origin));
            self.origin_bits = origin_bits;
        }
        let density = self
            .density
            .as_mut()
            .expect("validated journal has a simulation");
        let mut result = None;
        for frame in &frames {
            density.step(
                frame.sequence,
                frame.stop_seeding,
                frame.seeds.as_deref(),
                &frame.masks,
            )?;
            if Some(frame.sequence) == publish {
                result = Some(encode_runs(density));
            }
        }
        self.input = input;
        self.next_sequence = expected + frames.len();
        self.stopped = stopped;
        Ok(result)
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
            for raw in take(&mut payload, count * 8)?.as_chunks::<8>().0 {
                let position: [u8; 3] = raw[..3].try_into().unwrap();
                let age = f32::from_le_bytes(raw[4..8].try_into().unwrap());
                if position.into_iter().any(|axis| axis >= 32) || !age.is_finite() {
                    return Err("invalid smoke seed");
                }
                seeds.push(Seed { position, age });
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

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn encode_density(density: f32) -> u8 {
    // Use sixteen levels to merge nearby runs, with a reserved nonzero floor
    // so small positive values still have the correct spatial support.
    let level = (density * (DENSITY_LEVELS / DENSITY_AT_FULL_OPACITY))
        .round()
        .min(DENSITY_LEVELS) as u8;
    (level * 17).max(1)
}

fn encode_runs(density: &SmokeDensity) -> Vec<ReplaySmokeRun> {
    let mut runs: Vec<ReplaySmokeRun> = Vec::new();
    for (index, value) in density.iter_row_major().enumerate() {
        if value <= 0.0 {
            continue;
        }
        let strength = encode_density(value);
        let start = u16::try_from(index).expect("smoke grid index fits u16");
        if let Some((previous_start, length, previous_strength)) = runs.last_mut()
            && *previous_start + *length == start
            && *previous_strength == strength
        {
            *length += 1;
        } else {
            runs.push((start, 1, strength));
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(bytes: &[u8]) -> Vec<u32> {
        bytes.iter().copied().map(u32::from).collect()
    }

    #[test]
    fn heartbeat_replay_matches_a_fresh_journal_and_can_seek_back() {
        let origin = [100.125, -200.25, -20.5];
        let keyframe = words(&[0, 0, 12, 0, 0, 1, 1, 16, 16, 16, 5, 0, 0, 0, 0, 0]);
        let mut incremental = SmokeJournal::default();
        let first = incremental.update(&keyframe, origin).unwrap().unwrap();
        let mut journal = keyframe.clone();
        for seq in 1..=3 {
            journal.extend(words(&[seq, 0, 3, 0, 0, 0, 0]));
        }
        let initial_heartbeats = journal.clone();
        assert!(
            incremental
                .update(&initial_heartbeats, origin)
                .unwrap()
                .is_none()
        );
        journal.extend(words(&[4, 0, 3, 0, 0, 0, 0]));
        let next = incremental.update(&journal, origin).unwrap().unwrap();
        assert_ne!(first, next);
        assert!(incremental.update(&journal, origin).unwrap().is_none());

        let from_start = SmokeJournal::default()
            .update(&journal, origin)
            .unwrap()
            .unwrap();
        assert_eq!(next, from_start);
        assert_eq!(
            incremental.update(&keyframe, origin).unwrap().unwrap(),
            first
        );
    }

    #[test]
    fn invalid_suffix_leaves_last_snapshot_unchanged() {
        let origin = [0.0; 3];
        let keyframe = words(&[0, 0, 12, 0, 0, 1, 1, 16, 16, 16, 5, 0, 0, 0, 0, 0]);
        let heartbeat = words(&[1, 0, 3, 0, 1, 0, 0]);
        let valid = [keyframe.as_slice(), heartbeat.as_slice()].concat();
        let invalid = [valid.as_slice(), &[2, 0, 15, 0, 0, 2]].concat();
        let mut journal = SmokeJournal::default();
        journal.update(&keyframe, origin).unwrap();
        assert!(journal.update(&invalid, origin).is_err());

        let expected = SmokeJournal::default().update(&valid, origin).unwrap();
        assert_eq!(journal.update(&valid, origin).unwrap(), expected);
    }
}
