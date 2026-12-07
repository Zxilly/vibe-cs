use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(windows)]
use super::{
    mf_inspect_windows, mf_writer_windows, probe_windows,
    timing::{
        audio_read_back_duration_tolerance_100ns, frame_rates_equivalent, sample_boundary_100ns,
    },
    types::HlaeSequenceTimingPlan,
};
use super::{
    paths::{native_mp4_temporary_path, validate_native_mp4_config, validate_new_mp4_paths},
    timing::plan_audio,
    types::{
        HlaeSequenceAudioPlan, HlaeSequenceAudioTiming, HlaeSequenceEncoderCapabilityReport,
        MediaFoundationSampleTiming, NativeMp4VideoConfig, NativeMp4VideoInspection,
        NativeMp4VideoSummary,
    },
    wav::{NativePcmWavSource, open_native_pcm_wav},
};
use crate::{PlatformError, PlatformResult};

/// Incremental, bounded BGRA-to-H.264 MP4 writer backed by Media Foundation.
///
/// Frames are streamed one at a time. The final path never becomes visible
/// until the exact configured frame count has been finalized and flushed. If
/// the writer is cancelled, errors, or is dropped, its unpublished temporary
/// file is removed. Callers may select that exact path for crash recovery.
pub struct NativeMp4VideoWriter {
    output_path: PathBuf,
    pub(super) temporary_path: PathBuf,
    config: NativeMp4VideoConfig,
    #[cfg(windows)]
    timing_plan: HlaeSequenceTimingPlan,
    #[cfg(windows)]
    expected_frame_bytes: usize,
    frames_written: u64,
    published: bool,
    #[cfg(windows)]
    state: Option<mf_writer_windows::WriterState>,
    pub(super) audio: Option<NativeMp4AudioSource>,
}

#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct NativeMp4AudioSource {
    pub(super) wav: NativePcmWavSource,
    pub(super) timing: HlaeSequenceAudioPlan,
}

impl std::fmt::Debug for NativeMp4VideoWriter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeMp4VideoWriter")
            .field("output_path", &self.output_path)
            .field("temporary_path", &self.temporary_path)
            .field("config", &self.config)
            .field("frames_written", &self.frames_written)
            .field("has_audio", &self.audio.is_some())
            .field("published", &self.published)
            .finish_non_exhaustive()
    }
}

impl NativeMp4VideoWriter {
    /// Creates a video-only MP4 writer for a new absolute destination.
    ///
    /// # Errors
    ///
    /// Returns [`PlatformError::InvalidInput`] for unsafe output paths or
    /// unsupported bounded media settings, [`PlatformError::RecoveryPending`]
    /// when the destination already exists, [`PlatformError::Unsupported`] on
    /// non-Windows systems, or [`PlatformError::Windows`] when Media Foundation
    /// cannot create an H.264 pipeline.
    pub fn create(output_path: &Path, config: NativeMp4VideoConfig) -> PlatformResult<Self> {
        let temporary_path = native_mp4_temporary_path(output_path)?;
        Self::create_internal(output_path, &temporary_path, config, None)
    }

    /// Creates a video-only writer at one caller-selected unpublished path.
    ///
    /// The explicit path lets the caller persist the exact partial artifact in
    /// a crash-recovery lease before Media Foundation creates it. Both paths
    /// must be direct children of the same existing canonical, non-reparse
    /// directory, and the partial path must end in `.partial.mp4`.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::create`], and rejects an unsafe,
    /// existing, or differently rooted temporary path before opening a sink.
    pub fn create_at_temporary_path(
        output_path: &Path,
        temporary_path: &Path,
        config: NativeMp4VideoConfig,
    ) -> PlatformResult<Self> {
        Self::create_internal(output_path, temporary_path, config, None)
    }

    /// Creates an H.264/AAC MP4 writer using one strict HLAE PCM WAV input.
    /// The WAV is kept open from validation through finalization, preventing a
    /// path replacement from changing the encoded content mid-operation.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::create`], plus
    /// [`PlatformError::InvalidInput`] for malformed or unsupported WAV input.
    pub fn create_with_pcm_wav(
        output_path: &Path,
        config: NativeMp4VideoConfig,
        wav_path: &Path,
    ) -> PlatformResult<Self> {
        let temporary_path = native_mp4_temporary_path(output_path)?;
        Self::create_with_pcm_wav_at_temporary_path(output_path, &temporary_path, config, wav_path)
    }

    /// Creates an H.264/AAC writer at one caller-selected unpublished path.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::create_at_temporary_path`], plus
    /// [`PlatformError::InvalidInput`] for malformed or unsupported WAV input.
    pub fn create_with_pcm_wav_at_temporary_path(
        output_path: &Path,
        temporary_path: &Path,
        config: NativeMp4VideoConfig,
        wav_path: &Path,
    ) -> PlatformResult<Self> {
        let wav = open_native_pcm_wav(wav_path)?;
        let audio = Some(NativeMp4AudioSource {
            timing: plan_audio(
                config.frame_count,
                config.frame_rate,
                HlaeSequenceAudioTiming {
                    sample_rate_hz: wav.info.sample_rate_hz,
                    sample_frame_count: wav.info.sample_frame_count,
                },
            )?,
            wav,
        });
        Self::create_internal(output_path, temporary_path, config, audio)
    }

    fn create_internal(
        output_path: &Path,
        temporary_path: &Path,
        config: NativeMp4VideoConfig,
        audio: Option<NativeMp4AudioSource>,
    ) -> PlatformResult<Self> {
        let (timing_plan, expected_frame_bytes) = validate_native_mp4_config(config)?;
        let (output_path, temporary_path) = validate_new_mp4_paths(output_path, temporary_path)?;

        #[cfg(windows)]
        {
            let state = match mf_writer_windows::WriterState::create(
                &temporary_path,
                config,
                audio.as_ref().map(|audio| audio.wav.info),
            ) {
                Ok(state) => state,
                Err(error) => {
                    let _ = fs::remove_file(&temporary_path);
                    return Err(error);
                }
            };
            Ok(Self {
                output_path,
                temporary_path,
                config,
                timing_plan,
                expected_frame_bytes,
                frames_written: 0,
                published: false,
                state: Some(state),
                audio,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (
                output_path,
                temporary_path,
                timing_plan,
                expected_frame_bytes,
                audio,
            );
            Err(PlatformError::Unsupported)
        }
    }

    /// Writes one tightly packed top-down BGRA frame.
    ///
    /// # Errors
    ///
    /// Returns an error when cancellation is requested, the frame byte length
    /// differs from `width * height * 4`, too many frames are supplied, or the
    /// Media Foundation writer rejects the sample.
    pub fn write_bgra_frame(
        &mut self,
        frame: &[u8],
        cancellation: &crate::ProcessCancellation,
    ) -> PlatformResult<MediaFoundationSampleTiming> {
        #[cfg(not(windows))]
        {
            let _ = (frame, cancellation);
            Err(PlatformError::Unsupported)
        }
        #[cfg(windows)]
        {
            if cancellation.is_cancelled() {
                return Err(PlatformError::Cancelled { process_id: None });
            }
            if self.frames_written >= self.config.frame_count {
                return Err(PlatformError::InvalidInput(format!(
                    "received more than the configured {} video frames",
                    self.config.frame_count
                )));
            }
            if frame.len() != self.expected_frame_bytes {
                return Err(PlatformError::InvalidInput(format!(
                    "BGRA frame contains {} bytes; expected {}",
                    frame.len(),
                    self.expected_frame_bytes
                )));
            }
            let timing = self.timing_plan.frame_timing(self.frames_written)?;
            self.state
                .as_ref()
                .ok_or_else(|| PlatformError::Windows("MP4 writer is no longer active".to_owned()))?
                .write_bgra_frame(frame, timing)?;
            self.frames_written += 1;
            Ok(timing)
        }
    }

    /// Finalizes and atomically publishes the new MP4 destination.
    ///
    /// # Errors
    ///
    /// Returns an error when cancellation is requested, fewer than the exact
    /// configured number of frames were written, finalization or flushing
    /// fails, or another file wins the destination publication race.
    pub fn finish(
        self,
        cancellation: &crate::ProcessCancellation,
    ) -> PlatformResult<NativeMp4VideoSummary> {
        if cancellation.is_cancelled() {
            return Err(PlatformError::Cancelled { process_id: None });
        }
        if self.frames_written != self.config.frame_count {
            return Err(PlatformError::InvalidInput(format!(
                "cannot finalize MP4 after {} frames; expected {}",
                self.frames_written, self.config.frame_count
            )));
        }

        #[cfg(windows)]
        {
            let mut writer = self;
            let state = writer.state.take().ok_or_else(|| {
                PlatformError::Windows("MP4 writer is no longer active".to_owned())
            })?;
            if let Some(audio) = writer.audio.as_mut() {
                state.write_pcm_audio(audio, cancellation)?;
            }
            state.finalize()?;
            let temporary_file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&writer.temporary_path)
                .map_err(|error| {
                    crate::io_error("opening finalized MP4", &writer.temporary_path, error)
                })?;
            temporary_file.sync_all().map_err(|error| {
                crate::io_error("flushing finalized MP4", &writer.temporary_path, error)
            })?;
            let output_bytes = temporary_file
                .metadata()
                .map_err(|error| {
                    crate::io_error(
                        "reading finalized MP4 metadata",
                        &writer.temporary_path,
                        error,
                    )
                })?
                .len();
            drop(temporary_file);
            let inspection = inspect_native_h264_mp4(&writer.temporary_path)?;
            let inspected_duration = u64::try_from(inspection.video_duration_100ns).ok();
            let expected_audio = writer.audio.as_ref().map(|audio| audio.timing);
            // MP4 sample durations are integer 100ns values; Media Foundation
            // can round each fractional-rate frame independently on read-back.
            let maximum_video_rounding_error = writer.frames_written;
            if !inspection.video_subtype_is_h264
                || inspection.width != writer.config.width
                || inspection.height != writer.config.height
                || !frame_rates_equivalent(inspection.frame_rate, writer.config.frame_rate)
                || inspection.sample_count != writer.frames_written
                || inspection.audio_stream_is_aac != expected_audio.is_some()
                || expected_audio.is_some_and(|audio| {
                    let expected_duration = sample_boundary_100ns(
                        audio.output_sample_frame_count,
                        audio.sample_rate_hz,
                    )
                    .ok();
                    inspection.audio_sample_count == 0
                        || !inspection.audio_timestamps_are_monotonic
                        || expected_duration.is_none_or(|duration| {
                            u64::try_from(inspection.audio_duration_100ns).map_or(true, |actual| {
                                audio_read_back_duration_tolerance_100ns(
                                    audio.sample_rate_hz,
                                    writer.config.frame_rate,
                                    inspection.audio_sample_count,
                                )
                                .is_none_or(|tolerance| actual.abs_diff(duration) > tolerance)
                            })
                        })
                })
                || inspected_duration.is_none_or(|duration| {
                    duration.abs_diff(writer.timing_plan.video_duration_100ns)
                        > maximum_video_rounding_error
                })
                || !inspection.timestamps_are_monotonic
            {
                return Err(PlatformError::Windows(format!(
                    "finalized MP4 failed read-back validation: H.264={}, AAC={}, size={}x{}, rate={}/{}, samples={}/{}, audioSamples={}, duration={}/{}, audioDuration={}, monotonic={}/{},",
                    inspection.video_subtype_is_h264,
                    inspection.audio_stream_is_aac,
                    inspection.width,
                    inspection.height,
                    inspection.frame_rate.numerator,
                    inspection.frame_rate.denominator,
                    inspection.sample_count,
                    writer.frames_written,
                    inspection.audio_sample_count,
                    inspection.video_duration_100ns,
                    writer.timing_plan.video_duration_100ns,
                    inspection.audio_duration_100ns,
                    inspection.timestamps_are_monotonic,
                    inspection.audio_timestamps_are_monotonic,
                )));
            }
            mf_writer_windows::publish_new(&writer.temporary_path, &writer.output_path)?;
            writer.published = true;
            Ok(NativeMp4VideoSummary {
                output_path: writer.output_path.clone(),
                output_bytes,
                frame_count: writer.frames_written,
                video_duration_100ns: writer.timing_plan.video_duration_100ns,
                audio_stream_included: writer.audio.is_some(),
            })
        }
        #[cfg(not(windows))]
        {
            Err(PlatformError::Unsupported)
        }
    }
}

impl Drop for NativeMp4VideoWriter {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.state.take());
        if !self.published {
            let _ = fs::remove_file(&self.temporary_path);
        }
    }
}

/// Opens a finalized MP4 through Media Foundation and inspects its compressed
/// video stream without decoding frame payloads.
///
/// # Errors
///
/// Returns an error for unsafe paths, unavailable Media Foundation runtime,
/// missing video streams, read failures, empty samples, or excessive sample
/// counts. On non-Windows targets this returns [`PlatformError::Unsupported`].
pub fn inspect_native_h264_mp4(path: &Path) -> PlatformResult<NativeMp4VideoInspection> {
    if !path.is_absolute() || !path.is_file() {
        return Err(PlatformError::InvalidInput(
            "native MP4 inspection requires an existing absolute file".to_owned(),
        ));
    }
    #[cfg(windows)]
    {
        mf_inspect_windows::inspect(path)
    }
    #[cfg(not(windows))]
    {
        Err(PlatformError::Unsupported)
    }
}

/// Probes registered Media Foundation H.264/AAC transform candidates.
///
/// This performs no file I/O and deliberately does not report a successful
/// MP4 encode. On non-Windows targets the report status is `Unsupported`.
pub fn probe_hlae_sequence_encoder_capabilities() -> HlaeSequenceEncoderCapabilityReport {
    #[cfg(windows)]
    {
        probe_windows::probe()
    }
    #[cfg(not(windows))]
    {
        HlaeSequenceEncoderCapabilityReport {
            status: super::types::HlaeSequenceEncoderProbeStatus::Unsupported,
            media_foundation_started: false,
            registered_h264_encoder_count: 0,
            registered_hardware_h264_encoder_count: 0,
            registered_aac_encoder_count: 0,
            end_to_end_mp4_encode_verified: false,
            detail: "Windows Media Foundation is unavailable on this operating system".to_owned(),
        }
    }
}
