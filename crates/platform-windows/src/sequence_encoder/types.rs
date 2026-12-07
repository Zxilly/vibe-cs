use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Media Foundation timestamps are expressed in 100-nanosecond units.
pub const MEDIA_FOUNDATION_TICKS_PER_SECOND: u64 = 10_000_000;

pub(super) const MAX_SEQUENCE_FRAME_COUNT: u64 = 36_000_000;
pub(super) const MAX_SEQUENCE_DURATION_SECONDS: u64 = 12 * 60 * 60;
pub(super) const MAX_FRAME_RATE_DENOMINATOR: u32 = 1_000_000;
pub(super) const MAX_FRAME_RATE: u32 = 1_000;
pub(super) const MIN_AUDIO_SAMPLE_RATE_HZ: u32 = 8_000;
pub(super) const MAX_AUDIO_SAMPLE_RATE_HZ: u32 = 768_000;
pub(super) const AAC_LC_SAMPLE_FRAMES_PER_ACCESS_UNIT: u64 = 1_024;
pub(super) const MIN_NATIVE_MP4_DIMENSION: u32 = 48;
pub(super) const MAX_NATIVE_MP4_WIDTH: u32 = 4_096;
pub(super) const MAX_NATIVE_MP4_HEIGHT: u32 = 2_304;
pub(super) const MIN_NATIVE_MP4_BITRATE_BPS: u32 = 100_000;
pub(super) const MAX_NATIVE_MP4_BITRATE_BPS: u32 = 100_000_000;
pub(super) const MAX_PCM_WAV_CHUNK_COUNT: u32 = 256;
pub(super) const MAX_PCM_WAV_FILE_BYTES: u64 = u32::MAX as u64 + 8;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RationalFrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeSequenceAudioTiming {
    pub sample_rate_hz: u32,
    /// PCM sample frames, independent of channel count.
    pub sample_frame_count: u64,
}

/// Timing evidence extracted from one completed HLAE sequence and optional WAV.
///
/// This is a planning contract only. It does not imply that native MP4 encoding
/// has been attempted or verified.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeSequenceTimingRequest {
    pub frame_count: u64,
    pub frame_rate: RationalFrameRate,
    pub audio: Option<HlaeSequenceAudioTiming>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HlaeAudioLengthAdjustment {
    Exact,
    /// Append this many silent PCM sample frames.
    PadEnd {
        sample_frame_count: u64,
    },
    /// Discard this many PCM sample frames from the tail.
    TrimEnd {
        sample_frame_count: u64,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeSequenceAudioPlan {
    pub sample_rate_hz: u32,
    pub input_sample_frame_count: u64,
    pub output_sample_frame_count: u64,
    pub adjustment: HlaeAudioLengthAdjustment,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaFoundationSampleTiming {
    pub sample_index: u64,
    pub presentation_time_100ns: u64,
    pub duration_100ns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeSequenceTimingPlan {
    pub time_base_ticks_per_second: u64,
    pub frame_count: u64,
    pub frame_rate: RationalFrameRate,
    pub video_duration_100ns: u64,
    pub audio: Option<HlaeSequenceAudioPlan>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HlaeSequenceEncoderProbeStatus {
    Unsupported,
    MediaFoundationUnavailable,
    NoH264EncoderRegistered,
    EncoderCandidatesRegistered,
}

/// A conservative runtime inventory of Media Foundation encoder candidates.
///
/// Candidate registration is not an end-to-end encode guarantee. This probe
/// performs no file I/O, so its final field remains false; callers that need
/// proof must use the real writer and Source Reader inspection APIs below.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HlaeSequenceEncoderCapabilityReport {
    pub status: HlaeSequenceEncoderProbeStatus,
    pub media_foundation_started: bool,
    pub registered_h264_encoder_count: u32,
    pub registered_hardware_h264_encoder_count: u32,
    pub registered_aac_encoder_count: u32,
    pub end_to_end_mp4_encode_verified: bool,
    pub detail: String,
}

/// Configuration for the native Media Foundation MP4 writer.
///
/// Input frames are tightly packed, top-down BGRA bytes. The alpha byte is
/// ignored by the `MFVideoFormat_RGB32` input transform. [`NativeMp4VideoWriter::create`]
/// authors video-only output; [`NativeMp4VideoWriter::create_with_pcm_wav`]
/// adds a strict PCM-to-AAC stream.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMp4VideoConfig {
    pub width: u32,
    pub height: u32,
    pub frame_count: u64,
    pub frame_rate: RationalFrameRate,
    pub target_bitrate_bps: u32,
}

/// Evidence returned only after a complete MP4 has been finalized, flushed,
/// and atomically published at the requested destination.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMp4VideoSummary {
    pub output_path: PathBuf,
    pub output_bytes: u64,
    pub frame_count: u64,
    pub video_duration_100ns: u64,
    /// True only after an AAC stream was authored and passed Source Reader
    /// read-back verification together with the H.264 stream.
    pub audio_stream_included: bool,
}

/// Read-back evidence produced by Media Foundation's Source Reader.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMp4VideoInspection {
    pub video_subtype_is_h264: bool,
    pub audio_stream_is_aac: bool,
    pub width: u32,
    pub height: u32,
    pub frame_rate: RationalFrameRate,
    pub sample_count: u64,
    pub audio_sample_count: u64,
    pub first_presentation_time_100ns: i64,
    pub last_presentation_time_100ns: i64,
    pub video_duration_100ns: i64,
    pub audio_duration_100ns: i64,
    pub timestamps_are_monotonic: bool,
    pub audio_timestamps_are_monotonic: bool,
}

/// Strict metadata accepted from an HLAE `startMovieWav` file.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativePcmWavInfo {
    pub sample_rate_hz: u32,
    pub channel_count: u16,
    pub bits_per_sample: u16,
    pub sample_frame_count: u64,
    pub data_bytes: u64,
}
