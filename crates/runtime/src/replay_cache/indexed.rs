use std::io::{self, Read, Seek, SeekFrom, Write};

use serde::{Deserialize, Serialize};
use vibe_cs_demo::worker_protocol::{read_message, write_message};
use vibe_cs_domain::{REPLAY_MAX_FRAMES, ReplayFrame};

use super::{MAXIMUM_CACHE_FILE_BYTES, document::CacheDocument};

const CHUNK_FRAMES: usize = 256;
const MAX_CHUNK_BYTES: u64 = 32 * 1024 * 1024;
// Chunks are decoded one at a time. Their local inventory and smoke tables
// repeat across chunk boundaries, unlike the single worker response. Keep
// the cumulative decode budget separate from the compressed disk limit.
const MAX_DECODED_CHUNKS: u64 = 2 * vibe_cs_demo::worker_protocol::RESPONSE_BYTES;
const MAX_FOOTER_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Chunk {
    first: u64,
    last: u64,
    bytes: u64,
    raw: u64,
}

fn charge_chunk(total: u64, raw: u64) -> Option<u64> {
    let sum = total.checked_add(raw)?;
    (raw <= MAX_CHUNK_BYTES && sum <= MAX_DECODED_CHUNKS).then_some(sum)
}

#[derive(Serialize)]
struct Samples<'a>(
    #[serde(serialize_with = "vibe_cs_domain::compact_replay_frames::serialize")]
    &'a [ReplayFrame],
);

#[derive(Deserialize)]
struct Decoded(
    #[serde(deserialize_with = "vibe_cs_domain::compact_replay_frames::deserialize")]
    Vec<ReplayFrame>,
);

// Each compressed block owns its inventory and smoke dictionaries. The footer
// locates them without seeking through (or decoding) the rest of the match.
pub(super) fn write_indexed(mut out: impl Write, document: &mut CacheDocument) -> io::Result<()> {
    let mut total = 0;
    let mut raw_total = 0;
    let mut raw = Vec::new();
    document.chunks.clear();
    for frames in document.frames.chunks(CHUNK_FRAMES) {
        raw.clear();
        write_message(&mut raw, MAX_CHUNK_BYTES, &Samples(frames))?;
        raw_total = charge_chunk(raw_total, raw.len() as u64)
            .ok_or_else(|| io::Error::other("replay cache exceeds decoded chunk budget"))?;
        let compressed = lz4_flex::block::compress(&raw);
        let bytes = compressed.len() as u64;
        total += bytes;
        if total > MAXIMUM_CACHE_FILE_BYTES {
            return Err(io::Error::other("replay cache entry exceeds size limit"));
        }
        out.write_all(&compressed)?;
        document.chunks.push(Chunk {
            first: frames[0].tick,
            last: frames[frames.len() - 1].tick,
            bytes,
            raw: raw.len() as u64,
        });
    }
    raw.clear();
    write_message(&mut raw, MAX_FOOTER_BYTES, document)?;
    let size = raw.len() as u64;
    if total + size + 8 > MAXIMUM_CACHE_FILE_BYTES {
        return Err(io::Error::other("replay cache entry exceeds size limit"));
    }
    out.write_all(&raw)?;
    out.write_all(&size.to_le_bytes())
}

pub(super) fn read_indexed(
    mut file: impl Read + Seek,
    size: u64,
    window: Option<(u64, u64)>,
) -> Option<CacheDocument> {
    if !(8..=MAXIMUM_CACHE_FILE_BYTES).contains(&size) {
        return None;
    }
    file.seek(SeekFrom::End(-8)).ok()?;
    let mut trailer = [0; 8];
    file.read_exact(&mut trailer).ok()?;
    let length = u64::from_le_bytes(trailer);
    if length > MAX_FOOTER_BYTES {
        return None;
    }
    let footer = (size - 8).checked_sub(length)?;
    file.seek(SeekFrom::Start(footer)).ok()?;
    let mut document: CacheDocument = read_message((&mut file).take(length), length).ok()?;
    let chunks = &document.chunks;
    if document.frame_count > REPLAY_MAX_FRAMES
        || chunks.is_empty()
        || chunks.len() != document.frame_count.div_ceil(CHUNK_FRAMES)
        || chunks.first()?.first != document.fidelity.start_tick
        || chunks.last()?.last != document.fidelity.end_tick
        || chunks.windows(2).any(|pair| pair[0].last >= pair[1].first)
    {
        return None;
    }
    let (start, end) = window.unwrap_or((0, u64::MAX));
    // Include a neighbour only when the selected block has no bracketing sample.
    let from = chunks
        .partition_point(|chunk| chunk.first < start)
        .saturating_sub(1);
    let to = (chunks.partition_point(|chunk| chunk.last <= end) + 1).min(chunks.len());
    let mut offset = 0_u64;
    let mut raw_total = 0_u64;
    for (index, chunk) in chunks.iter().enumerate() {
        raw_total = charge_chunk(raw_total, chunk.raw)?;
        let next = offset.checked_add(chunk.bytes)?;
        if chunk.first > chunk.last || next > footer || chunk.bytes > MAX_CHUNK_BYTES * 2 {
            return None;
        }
        if (from..to).contains(&index) {
            file.seek(SeekFrom::Start(offset)).ok()?;
            let mut buffer = vec![0; usize::try_from(chunk.bytes).ok()?];
            file.read_exact(&mut buffer).ok()?;
            let data =
                lz4_flex::block::decompress(&buffer, usize::try_from(chunk.raw).ok()?).ok()?;
            if data.len() as u64 != chunk.raw {
                return None;
            }
            let Decoded(frames) = read_message(&data[..], chunk.raw).ok()?;
            if frames.len() != (document.frame_count - index * CHUNK_FRAMES).min(CHUNK_FRAMES)
                || frames.first()?.tick != chunk.first
                || frames.last()?.tick != chunk.last
            {
                return None;
            }
            document.frames.extend(frames);
        }
        offset = next;
    }
    (offset == footer).then_some(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_dictionaries_can_exceed_the_disk_limit_but_decode_is_bounded() {
        // Actual 42,187-frame Inferno replay. 140 MB compressed across
        // 165 chunks, 569 MB with all local dictionaries expanded.
        let total = (0..165)
            .try_fold(0, |sum, _| charge_chunk(sum, 3_446_243))
            .unwrap();
        assert!(total > MAXIMUM_CACHE_FILE_BYTES);
        assert_eq!(charge_chunk(0, MAX_CHUNK_BYTES + 1), None);
        assert_eq!(charge_chunk(MAX_DECODED_CHUNKS, 1), None);
        assert_eq!(charge_chunk(u64::MAX, 1), None);
    }

    #[test]
    #[ignore = "requires VIBE_INDEXED_REPLAY with a real chunked match"]
    fn real_match_reopens_and_serves_the_last_chunk() {
        use super::super::validation::{fidelity_is_valid, frames_are_valid};
        let path = std::env::var_os("VIBE_INDEXED_REPLAY").unwrap();
        let bytes = std::fs::read(path).unwrap();
        let read =
            |window| read_indexed(io::Cursor::new(&bytes), bytes.len() as u64, window).unwrap();
        let replay = read(None);
        assert!(frames_are_valid(&replay.frames));
        assert!(fidelity_is_valid(&replay.fidelity, &replay.frames));
        let tick = replay.fidelity.end_tick;
        let tail = read(Some((tick, tick)));
        assert_eq!(tail.frames.last(), replay.frames.last());
        assert!(tail.frames.len() <= CHUNK_FRAMES * 2);
    }
}
