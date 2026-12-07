#[cfg(windows)]
mod mf_inspect_windows;
#[cfg(windows)]
mod mf_writer_windows;
mod paths;
#[cfg(windows)]
mod probe_windows;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod tests_windows_smoke;
#[cfg(test)]
mod tests_writer_validation;
mod timing;
mod types;
mod wav;
mod writer;

pub use timing::plan_hlae_sequence_timing;
pub use types::{
    HlaeAudioLengthAdjustment, HlaeSequenceAudioPlan, HlaeSequenceAudioTiming,
    HlaeSequenceEncoderCapabilityReport, HlaeSequenceEncoderProbeStatus, HlaeSequenceTimingPlan,
    HlaeSequenceTimingRequest, MEDIA_FOUNDATION_TICKS_PER_SECOND, MediaFoundationSampleTiming,
    NativeMp4VideoConfig, NativeMp4VideoInspection, NativeMp4VideoSummary, NativePcmWavInfo,
    RationalFrameRate,
};
pub use wav::inspect_native_pcm_wav;
pub use writer::{
    NativeMp4VideoWriter, inspect_native_h264_mp4, probe_hlae_sequence_encoder_capabilities,
};
