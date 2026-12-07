use super::types::{
    AAC_LC_SAMPLE_FRAMES_PER_ACCESS_UNIT, HlaeAudioLengthAdjustment, HlaeSequenceAudioPlan,
    HlaeSequenceAudioTiming, HlaeSequenceTimingPlan, HlaeSequenceTimingRequest,
    MAX_AUDIO_SAMPLE_RATE_HZ, MAX_FRAME_RATE, MAX_FRAME_RATE_DENOMINATOR,
    MAX_SEQUENCE_DURATION_SECONDS, MAX_SEQUENCE_FRAME_COUNT, MEDIA_FOUNDATION_TICKS_PER_SECOND,
    MIN_AUDIO_SAMPLE_RATE_HZ, MediaFoundationSampleTiming, RationalFrameRate,
};
use crate::{PlatformError, PlatformResult};

impl HlaeSequenceTimingPlan {
    /// Returns the exact Media Foundation PTS and duration for one source frame.
    ///
    /// # Errors
    ///
    /// Returns [`PlatformError::InvalidInput`] when `sample_index` is outside
    /// this plan's frame range or the timestamp cannot be represented.
    pub fn frame_timing(&self, sample_index: u64) -> PlatformResult<MediaFoundationSampleTiming> {
        if self.time_base_ticks_per_second != MEDIA_FOUNDATION_TICKS_PER_SECOND {
            return Err(PlatformError::InvalidInput(
                "Media Foundation timing-plan time base is invalid".to_owned(),
            ));
        }
        validate_video_timing(self.frame_count, self.frame_rate)?;
        if sample_index >= self.frame_count {
            return Err(PlatformError::InvalidInput(format!(
                "frame index {sample_index} is outside a {}-frame sequence",
                self.frame_count
            )));
        }
        let presentation_time_100ns = frame_boundary_100ns(sample_index, self.frame_rate)?;
        let next_boundary = frame_boundary_100ns(sample_index + 1, self.frame_rate)?;
        let duration_100ns = next_boundary
            .checked_sub(presentation_time_100ns)
            .ok_or_else(|| {
                PlatformError::InvalidInput("video frame timestamp order is invalid".to_owned())
            })?;
        Ok(MediaFoundationSampleTiming {
            sample_index,
            presentation_time_100ns,
            duration_100ns,
        })
    }
}

/// Plans drift-free Media Foundation timestamps and end-only WAV alignment.
///
/// # Errors
///
/// Returns [`PlatformError::InvalidInput`] for an empty or unbounded sequence,
/// an invalid frame rate, invalid audio timing, or an unrepresentable timestamp.
pub fn plan_hlae_sequence_timing(
    request: HlaeSequenceTimingRequest,
) -> PlatformResult<HlaeSequenceTimingPlan> {
    validate_timing_request(request)?;
    let video_duration_100ns = frame_boundary_100ns(request.frame_count, request.frame_rate)?;
    let audio = request
        .audio
        .map(|audio| plan_audio(request.frame_count, request.frame_rate, audio))
        .transpose()?;
    Ok(HlaeSequenceTimingPlan {
        time_base_ticks_per_second: MEDIA_FOUNDATION_TICKS_PER_SECOND,
        frame_count: request.frame_count,
        frame_rate: request.frame_rate,
        video_duration_100ns,
        audio,
    })
}

pub(super) fn frame_rates_equivalent(left: RationalFrameRate, right: RationalFrameRate) -> bool {
    let left_scaled = u128::from(left.numerator) * u128::from(right.denominator);
    let right_scaled = u128::from(right.numerator) * u128::from(left.denominator);
    let tolerance = left_scaled.max(right_scaled).div_ceil(1_000);
    left_scaled.abs_diff(right_scaled) <= tolerance
}

/// Media Foundation's AAC-LC encoder can expose one padded access unit at the
/// tail of a finalized stream. Source Reader also rounds each compressed sample
/// duration independently to the 100ns time base. Keep validation strict to one
/// AAC access unit plus that bounded per-sample rounding, while preserving the
/// historical one-video-frame allowance at lower frame rates.
pub(super) fn audio_read_back_duration_tolerance_100ns(
    sample_rate_hz: u32,
    frame_rate: RationalFrameRate,
    encoded_sample_count: u64,
) -> Option<u64> {
    let video_frame = frame_boundary_100ns(1, frame_rate).ok()?;
    let aac_access_unit =
        sample_boundary_100ns(AAC_LC_SAMPLE_FRAMES_PER_ACCESS_UNIT, sample_rate_hz).ok()?;
    Some(video_frame.max(aac_access_unit.saturating_add(encoded_sample_count)))
}

fn validate_timing_request(request: HlaeSequenceTimingRequest) -> PlatformResult<()> {
    validate_video_timing(request.frame_count, request.frame_rate)?;
    if let Some(audio) = request.audio {
        if !(MIN_AUDIO_SAMPLE_RATE_HZ..=MAX_AUDIO_SAMPLE_RATE_HZ).contains(&audio.sample_rate_hz) {
            return Err(PlatformError::InvalidInput(format!(
                "audio sample rate must be between {MIN_AUDIO_SAMPLE_RATE_HZ} and {MAX_AUDIO_SAMPLE_RATE_HZ} Hz"
            )));
        }
        let maximum_samples = u64::from(audio.sample_rate_hz) * MAX_SEQUENCE_DURATION_SECONDS;
        if audio.sample_frame_count > maximum_samples {
            return Err(PlatformError::InvalidInput(format!(
                "audio sample-frame count exceeds the {MAX_SEQUENCE_DURATION_SECONDS}-second limit"
            )));
        }
    }
    Ok(())
}

fn validate_video_timing(frame_count: u64, frame_rate: RationalFrameRate) -> PlatformResult<()> {
    if frame_count == 0 || frame_count > MAX_SEQUENCE_FRAME_COUNT {
        return Err(PlatformError::InvalidInput(format!(
            "frame count must be between 1 and {MAX_SEQUENCE_FRAME_COUNT}"
        )));
    }
    if frame_rate.numerator == 0
        || frame_rate.denominator == 0
        || frame_rate.denominator > MAX_FRAME_RATE_DENOMINATOR
        || u64::from(frame_rate.numerator) < u64::from(frame_rate.denominator)
        || u64::from(frame_rate.numerator)
            > u64::from(frame_rate.denominator) * u64::from(MAX_FRAME_RATE)
    {
        return Err(PlatformError::InvalidInput(format!(
            "frame rate must be between 1 and {MAX_FRAME_RATE} frames per second"
        )));
    }
    if u128::from(frame_count) * u128::from(frame_rate.denominator)
        > u128::from(frame_rate.numerator) * u128::from(MAX_SEQUENCE_DURATION_SECONDS)
    {
        return Err(PlatformError::InvalidInput(format!(
            "sequence duration must not exceed {MAX_SEQUENCE_DURATION_SECONDS} seconds"
        )));
    }
    Ok(())
}

fn frame_boundary_100ns(frame_index: u64, frame_rate: RationalFrameRate) -> PlatformResult<u64> {
    rounded_ratio_to_u64(
        u128::from(frame_index)
            * u128::from(frame_rate.denominator)
            * u128::from(MEDIA_FOUNDATION_TICKS_PER_SECOND),
        u128::from(frame_rate.numerator),
        "video timestamp",
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn sample_boundary_100ns(
    sample_frame_index: u64,
    sample_rate_hz: u32,
) -> PlatformResult<u64> {
    rounded_ratio_to_u64(
        u128::from(sample_frame_index) * u128::from(MEDIA_FOUNDATION_TICKS_PER_SECOND),
        u128::from(sample_rate_hz),
        "audio timestamp",
    )
}

pub(super) fn plan_audio(
    frame_count: u64,
    frame_rate: RationalFrameRate,
    audio: HlaeSequenceAudioTiming,
) -> PlatformResult<HlaeSequenceAudioPlan> {
    let output_sample_frame_count = rounded_ratio_to_u64(
        u128::from(frame_count)
            * u128::from(frame_rate.denominator)
            * u128::from(audio.sample_rate_hz),
        u128::from(frame_rate.numerator),
        "aligned audio sample count",
    )?;
    let adjustment = match audio.sample_frame_count.cmp(&output_sample_frame_count) {
        std::cmp::Ordering::Equal => HlaeAudioLengthAdjustment::Exact,
        std::cmp::Ordering::Less => HlaeAudioLengthAdjustment::PadEnd {
            sample_frame_count: output_sample_frame_count - audio.sample_frame_count,
        },
        std::cmp::Ordering::Greater => HlaeAudioLengthAdjustment::TrimEnd {
            sample_frame_count: audio.sample_frame_count - output_sample_frame_count,
        },
    };
    Ok(HlaeSequenceAudioPlan {
        sample_rate_hz: audio.sample_rate_hz,
        input_sample_frame_count: audio.sample_frame_count,
        output_sample_frame_count,
        adjustment,
    })
}

fn rounded_ratio_to_u64(
    numerator: u128,
    denominator: u128,
    value_name: &str,
) -> PlatformResult<u64> {
    let rounded = numerator
        .checked_add(denominator / 2)
        .ok_or_else(|| PlatformError::InvalidInput(format!("{value_name} overflowed")))?
        / denominator;
    u64::try_from(rounded)
        .map_err(|_| PlatformError::InvalidInput(format!("{value_name} exceeds u64")))
}
