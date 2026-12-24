use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use super::types::{
    MAX_PCM_WAV_CHUNK_COUNT, MAX_PCM_WAV_FILE_BYTES, MAX_SEQUENCE_DURATION_SECONDS,
    NativePcmWavInfo,
};
use crate::{PlatformError, PlatformResult};

#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct NativePcmWavSource {
    pub(super) file: fs::File,
    pub(super) path: PathBuf,
    pub(super) info: NativePcmWavInfo,
    pub(super) data_offset: u64,
}

/// Parses and validates a bounded RIFF/WAVE PCM file suitable for native AAC
/// encoding. Only 16-bit mono/stereo PCM at 44.1 or 48 kHz is accepted.
///
/// # Errors
///
/// Returns [`PlatformError::InvalidInput`] for non-absolute paths, malformed or
/// unsupported WAV structures, duplicate/missing mandatory chunks, truncated
/// chunk padding, unaligned PCM data, or media longer than the sequence limit.
pub fn inspect_native_pcm_wav(path: &Path) -> PlatformResult<NativePcmWavInfo> {
    Ok(open_native_pcm_wav(path)?.info)
}

pub(super) fn open_native_pcm_wav(path: &Path) -> PlatformResult<NativePcmWavSource> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(PlatformError::InvalidInput(
            "PCM WAV input must be an absolute file path".to_owned(),
        ));
    }
    let file = fs::File::open(path)
        .map_err(|error| crate::io_error("opening PCM WAV input", path, error))?;
    parse_native_pcm_wav(file, path)
}

fn parse_native_pcm_wav(mut file: fs::File, path: &Path) -> PlatformResult<NativePcmWavSource> {
    let file_bytes = file
        .metadata()
        .map_err(|error| crate::io_error("reading PCM WAV metadata", path, error))?
        .len();
    if !(12..=MAX_PCM_WAV_FILE_BYTES).contains(&file_bytes) {
        return Err(PlatformError::InvalidInput(format!(
            "PCM WAV file length must be between 12 and {MAX_PCM_WAV_FILE_BYTES} bytes"
        )));
    }
    let mut riff_header = [0_u8; 12];
    file.read_exact(&mut riff_header)
        .map_err(|error| crate::io_error("reading PCM WAV RIFF header", path, error))?;
    if &riff_header[0..4] != b"RIFF" || &riff_header[8..12] != b"WAVE" {
        return Err(PlatformError::InvalidInput(
            "PCM WAV must use a RIFF/WAVE header".to_owned(),
        ));
    }
    let riff_payload_bytes = u64::from(u32::from_le_bytes(
        riff_header[4..8]
            .try_into()
            .expect("four-byte RIFF size slice"),
    ));
    let riff_end = riff_payload_bytes
        .checked_add(8)
        .ok_or_else(|| PlatformError::InvalidInput("PCM WAV RIFF length overflowed".to_owned()))?;
    if riff_end != file_bytes {
        return Err(PlatformError::InvalidInput(format!(
            "PCM WAV RIFF length {riff_end} does not match file length {file_bytes}"
        )));
    }

    let mut cursor = 12_u64;
    let mut chunk_count = 0_u32;
    let mut format = None;
    let mut data = None;
    while cursor < riff_end {
        chunk_count += 1;
        if chunk_count > MAX_PCM_WAV_CHUNK_COUNT {
            return Err(PlatformError::InvalidInput(format!(
                "PCM WAV contains more than {MAX_PCM_WAV_CHUNK_COUNT} chunks"
            )));
        }
        if riff_end - cursor < 8 {
            return Err(PlatformError::InvalidInput(
                "PCM WAV ends inside a chunk header".to_owned(),
            ));
        }
        file.seek(SeekFrom::Start(cursor))
            .and_then(|_| {
                let mut header = [0_u8; 8];
                file.read_exact(&mut header).map(|()| header)
            })
            .map_err(|error| crate::io_error("reading PCM WAV chunk header", path, error))
            .and_then(|header| {
                let chunk_id: [u8; 4] = header[0..4]
                    .try_into()
                    .expect("four-byte WAV chunk id slice");
                let chunk_bytes = u64::from(u32::from_le_bytes(
                    header[4..8]
                        .try_into()
                        .expect("four-byte WAV chunk size slice"),
                ));
                let data_offset = cursor + 8;
                let data_end = data_offset.checked_add(chunk_bytes).ok_or_else(|| {
                    PlatformError::InvalidInput("PCM WAV chunk length overflowed".to_owned())
                })?;
                let padded_end = data_end.checked_add(chunk_bytes % 2).ok_or_else(|| {
                    PlatformError::InvalidInput("PCM WAV chunk padding overflowed".to_owned())
                })?;
                if padded_end > riff_end {
                    return Err(PlatformError::InvalidInput(
                        "PCM WAV chunk extends beyond the RIFF container".to_owned(),
                    ));
                }
                match &chunk_id {
                    b"fmt " => {
                        if format.is_some() {
                            return Err(PlatformError::InvalidInput(
                                "PCM WAV contains duplicate fmt chunks".to_owned(),
                            ));
                        }
                        if !matches!(chunk_bytes, 16 | 18) {
                            return Err(PlatformError::InvalidInput(
                                "PCM WAV fmt chunk must contain 16 or 18 bytes".to_owned(),
                            ));
                        }
                        let mut bytes = [0_u8; 16];
                        file.read_exact(&mut bytes).map_err(|error| {
                            crate::io_error("reading PCM WAV fmt chunk", path, error)
                        })?;
                        // WAVEFORMATEX appends cbSize to the standard PCM fields.
                        if chunk_bytes == 18 {
                            let mut cb_size = [0; 2];
                            file.read_exact(&mut cb_size).map_err(|error| {
                                crate::io_error("reading PCM WAV cbSize", path, error)
                            })?;
                            if u16::from_le_bytes(cb_size) != 0 {
                                return Err(PlatformError::InvalidInput(
                                    "PCM WAV fmt chunk must have zero cbSize".to_owned(),
                                ));
                            }
                        }
                        format = Some(parse_pcm_format(bytes)?);
                    }
                    b"data" => {
                        if data.is_some() {
                            return Err(PlatformError::InvalidInput(
                                "PCM WAV contains duplicate data chunks".to_owned(),
                            ));
                        }
                        data = Some((data_offset, chunk_bytes));
                    }
                    _ => {}
                }
                cursor = padded_end;
                Ok(header)
            })?;
    }
    let format = format.ok_or_else(|| {
        PlatformError::InvalidInput("PCM WAV is missing its fmt chunk".to_owned())
    })?;
    let (data_offset, data_bytes) = data.ok_or_else(|| {
        PlatformError::InvalidInput("PCM WAV is missing its data chunk".to_owned())
    })?;
    let block_alignment = u64::from(format.channel_count) * 2;
    if data_bytes == 0 || !data_bytes.is_multiple_of(block_alignment) {
        return Err(PlatformError::InvalidInput(
            "PCM WAV data must contain whole non-empty sample frames".to_owned(),
        ));
    }
    let sample_frame_count = data_bytes / block_alignment;
    let maximum_sample_frames = u64::from(format.sample_rate_hz) * MAX_SEQUENCE_DURATION_SECONDS;
    if sample_frame_count > maximum_sample_frames {
        return Err(PlatformError::InvalidInput(format!(
            "PCM WAV exceeds the {MAX_SEQUENCE_DURATION_SECONDS}-second limit"
        )));
    }
    Ok(NativePcmWavSource {
        file,
        path: path.to_path_buf(),
        info: NativePcmWavInfo {
            sample_rate_hz: format.sample_rate_hz,
            channel_count: format.channel_count,
            bits_per_sample: 16,
            sample_frame_count,
            data_bytes,
        },
        data_offset,
    })
}

#[derive(Debug, Clone, Copy)]
struct ParsedPcmFormat {
    sample_rate_hz: u32,
    channel_count: u16,
}

fn parse_pcm_format(bytes: [u8; 16]) -> PlatformResult<ParsedPcmFormat> {
    let encoding = u16::from_le_bytes([bytes[0], bytes[1]]);
    let channel_count = u16::from_le_bytes([bytes[2], bytes[3]]);
    let sample_rate_hz = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let byte_rate = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let block_alignment = u16::from_le_bytes([bytes[12], bytes[13]]);
    let bits_per_sample = u16::from_le_bytes([bytes[14], bytes[15]]);
    if encoding != 1
        || !matches!(channel_count, 1 | 2)
        || !matches!(sample_rate_hz, 44_100 | 48_000)
        || bits_per_sample != 16
    {
        return Err(PlatformError::InvalidInput(
            "PCM WAV must be 16-bit mono/stereo integer PCM at 44.1 or 48 kHz".to_owned(),
        ));
    }
    let expected_block_alignment = channel_count * 2;
    let expected_byte_rate = sample_rate_hz * u32::from(expected_block_alignment);
    if block_alignment != expected_block_alignment || byte_rate != expected_byte_rate {
        return Err(PlatformError::InvalidInput(
            "PCM WAV byte rate or block alignment is inconsistent".to_owned(),
        ));
    }
    Ok(ParsedPcmFormat {
        sample_rate_hz,
        channel_count,
    })
}
