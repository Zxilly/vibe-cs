#[cfg(windows)]
use std::path::Path;

#[cfg(windows)]
use super::mf_inspect_windows;
use super::{
    timing::{audio_read_back_duration_tolerance_100ns, frame_rates_equivalent},
    *,
};
use crate::PlatformError;

#[test]
fn accepts_media_foundation_rational_normalization_within_one_per_mille() {
    assert!(frame_rates_equivalent(
        RationalFrameRate {
            numerator: 373,
            denominator: 10
        },
        RationalFrameRate {
            numerator: 2_500_000,
            denominator: 67_051
        },
    ));
    assert!(!frame_rates_equivalent(
        RationalFrameRate {
            numerator: 60,
            denominator: 1
        },
        RationalFrameRate {
            numerator: 30,
            denominator: 1
        },
    ));
}

#[cfg(windows)]
#[test]
fn source_reader_uses_a_local_drive_path_for_a_canonical_verbatim_file() {
    let wide = mf_inspect_windows::source_reader_wide_path(Path::new(
        r"\\?\C:\Users\测试用户\AppData\Local\Temp\clip.partial.mp4",
    ))
    .expect("verbatim local path");
    let decoded = String::from_utf16(&wide[..wide.len() - 1]).expect("UTF-16 path");

    assert_eq!(
        decoded,
        r"C:\Users\测试用户\AppData\Local\Temp\clip.partial.mp4"
    );
}

#[test]
fn integer_frame_rate_produces_drift_free_media_foundation_timestamps() {
    let plan = plan_hlae_sequence_timing(HlaeSequenceTimingRequest {
        frame_count: 120,
        frame_rate: RationalFrameRate {
            numerator: 60,
            denominator: 1,
        },
        audio: Some(HlaeSequenceAudioTiming {
            sample_rate_hz: 48_000,
            sample_frame_count: 96_000,
        }),
    })
    .expect("valid sequence timing");

    assert_eq!(plan.video_duration_100ns, 20_000_000);
    assert_eq!(plan.frame_timing(0).unwrap().presentation_time_100ns, 0);
    assert_eq!(
        plan.frame_timing(119).unwrap().presentation_time_100ns,
        19_833_333
    );
    assert_eq!(plan.frame_timing(119).unwrap().duration_100ns, 166_667);
    assert_eq!(
        plan.audio.unwrap().adjustment,
        HlaeAudioLengthAdjustment::Exact
    );
}

#[test]
fn aac_read_back_tolerance_accepts_one_tail_access_unit_at_sixty_fps() {
    let frame_rate = RationalFrameRate {
        numerator: 60,
        denominator: 1,
    };
    let tolerance = audio_read_back_duration_tolerance_100ns(48_000, frame_rate, 723)
        .expect("valid AAC tolerance");
    let expected_duration = 167_666_667_u64;
    let observed_duration = 167_880_271_u64;

    assert_eq!(tolerance, 214_056);
    assert!(observed_duration.abs_diff(expected_duration) <= tolerance);
    assert!(
        expected_duration
            .saturating_add(tolerance)
            .saturating_add(1)
            .abs_diff(expected_duration)
            > tolerance
    );
}

#[test]
fn aac_read_back_tolerance_keeps_one_video_frame_at_thirty_fps() {
    let tolerance = audio_read_back_duration_tolerance_100ns(
        48_000,
        RationalFrameRate {
            numerator: 30,
            denominator: 1,
        },
        20,
    )
    .expect("valid AAC tolerance");

    assert_eq!(tolerance, 333_333);
}

#[test]
fn fractional_frame_rate_uses_rational_boundaries_and_pads_short_audio() {
    let plan = plan_hlae_sequence_timing(HlaeSequenceTimingRequest {
        frame_count: 300,
        frame_rate: RationalFrameRate {
            numerator: 30_000,
            denominator: 1_001,
        },
        audio: Some(HlaeSequenceAudioTiming {
            sample_rate_hz: 48_000,
            sample_frame_count: 480_000,
        }),
    })
    .expect("valid NTSC-rate sequence timing");

    assert_eq!(plan.video_duration_100ns, 100_100_000);
    let last = plan.frame_timing(299).unwrap();
    assert_eq!(last.presentation_time_100ns, 99_766_333);
    assert_eq!(last.duration_100ns, 333_667);
    assert_eq!(
        plan.audio.unwrap().adjustment,
        HlaeAudioLengthAdjustment::PadEnd {
            sample_frame_count: 480
        }
    );
}

#[test]
fn overlong_audio_is_trimmed_only_at_the_sequence_end() {
    let plan = plan_hlae_sequence_timing(HlaeSequenceTimingRequest {
        frame_count: 120,
        frame_rate: RationalFrameRate {
            numerator: 60,
            denominator: 1,
        },
        audio: Some(HlaeSequenceAudioTiming {
            sample_rate_hz: 48_000,
            sample_frame_count: 96_010,
        }),
    })
    .expect("valid sequence timing");

    let audio = plan.audio.unwrap();
    assert_eq!(audio.output_sample_frame_count, 96_000);
    assert_eq!(
        audio.adjustment,
        HlaeAudioLengthAdjustment::TrimEnd {
            sample_frame_count: 10
        }
    );
    assert_eq!(
        serde_json::to_value(audio.adjustment).unwrap(),
        serde_json::json!({ "kind": "trimEnd", "sampleFrameCount": 10 })
    );
}

#[test]
fn deserialized_timing_plan_cannot_bypass_frame_rate_validation() {
    let mut plan = plan_hlae_sequence_timing(HlaeSequenceTimingRequest {
        frame_count: 1,
        frame_rate: RationalFrameRate {
            numerator: 60,
            denominator: 1,
        },
        audio: None,
    })
    .unwrap();
    plan.frame_rate.numerator = 0;

    assert!(matches!(
        plan.frame_timing(0),
        Err(PlatformError::InvalidInput(_))
    ));
}

#[test]
fn capability_probe_does_not_claim_an_unverified_mp4_encode() {
    let report = probe_hlae_sequence_encoder_capabilities();

    assert!(!report.end_to_end_mp4_encode_verified);
    assert_eq!(
        serde_json::to_value(&report).unwrap()["endToEndMp4EncodeVerified"],
        false
    );
}

#[test]
fn sequence_encoder_json_has_one_current_shape_and_rejects_retired_fields() {
    let request = HlaeSequenceTimingRequest {
        frame_count: 60,
        frame_rate: RationalFrameRate {
            numerator: 60,
            denominator: 1,
        },
        audio: None,
    };
    let plan = plan_hlae_sequence_timing(request).expect("current timing plan");
    let config = NativeMp4VideoConfig {
        width: 320,
        height: 240,
        frame_count: 60,
        frame_rate: request.frame_rate,
        target_bitrate_bps: 500_000,
    };
    let report = probe_hlae_sequence_encoder_capabilities();

    assert_rejects_unknown_json(&request);
    assert_rejects_unknown_json(&plan);
    assert_rejects_unknown_json(&config);
    assert_rejects_unknown_json(&report);
}

fn assert_rejects_unknown_json<T>(value: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let current = serde_json::to_value(value).expect("current JSON");
    let mut invalid = current;
    invalid
        .as_object_mut()
        .expect("object")
        .insert("unexpected".to_owned(), serde_json::json!(true));
    assert!(serde_json::from_value::<T>(invalid).is_err());
}

#[test]
fn native_pcm_wav_inspection_accepts_bounded_stereo_pcm16() {
    let directory = tempfile::tempdir().unwrap();
    let wav = directory.path().join("movie.wav");
    std::fs::write(&wav, pcm16_wav_bytes(48_000, 2, 4_800)).unwrap();

    let info = inspect_native_pcm_wav(&wav).expect("valid HLAE-style PCM WAV");

    assert_eq!(info.sample_rate_hz, 48_000);
    assert_eq!(info.channel_count, 2);
    assert_eq!(info.bits_per_sample, 16);
    assert_eq!(info.sample_frame_count, 4_800);
    assert_eq!(info.data_bytes, 19_200);
}

fn pcm16_wav_with_extended_fmt(fmt_size: u32, cb_size: u16) -> Vec<u8> {
    let mut bytes = pcm16_wav_bytes(48_000, 2, 32_768);
    let padded_size = usize::try_from(fmt_size.next_multiple_of(2)).unwrap();
    bytes.splice(36..36, vec![0; padded_size - 16]);
    bytes[36..38].copy_from_slice(&cb_size.to_le_bytes());
    bytes[16..20].copy_from_slice(&fmt_size.to_le_bytes());
    let riff_size = u32::try_from(bytes.len() - 8).unwrap();
    bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
    bytes
}

#[test]
fn native_pcm_wav_inspection_accepts_pcm_waveformatex_without_extra_data() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("movie.wav");
    std::fs::write(&path, pcm16_wav_with_extended_fmt(18, 0)).unwrap();

    let source = wav::open_native_pcm_wav(&path).unwrap();
    assert_eq!(source.data_offset, 46);
    assert_eq!(source.info.sample_frame_count, 32_768);
    assert_eq!(source.info.data_bytes, 131_072);
}

#[test]
fn native_pcm_wav_inspection_rejects_partial_or_nonempty_format_extensions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("movie.wav");
    for (fmt_size, cb_size) in [(17, 0), (18, 1), (20, 2)] {
        std::fs::write(&path, pcm16_wav_with_extended_fmt(fmt_size, cb_size)).unwrap();

        let error = inspect_native_pcm_wav(&path).unwrap_err();
        assert!(matches!(error, PlatformError::InvalidInput(_)));
    }
}

#[test]
fn native_pcm_wav_inspection_rejects_truncated_and_inconsistent_chunks() {
    let directory = tempfile::tempdir().unwrap();
    let truncated = directory.path().join("truncated.wav");
    let mut bytes = pcm16_wav_bytes(48_000, 2, 100);
    bytes.truncate(bytes.len() - 1);
    std::fs::write(&truncated, &bytes).unwrap();
    let error = inspect_native_pcm_wav(&truncated).unwrap_err();
    assert!(matches!(error, PlatformError::InvalidInput(_)));

    let inconsistent = directory.path().join("inconsistent.wav");
    let mut bytes = pcm16_wav_bytes(48_000, 2, 100);
    bytes[28..32].copy_from_slice(&1_u32.to_le_bytes());
    std::fs::write(&inconsistent, &bytes).unwrap();
    let error = inspect_native_pcm_wav(&inconsistent).unwrap_err();
    assert!(matches!(error, PlatformError::InvalidInput(_)));
}

#[test]
fn native_pcm_wav_inspection_rejects_unsupported_format_before_encoding() {
    let directory = tempfile::tempdir().unwrap();
    let wav = directory.path().join("unsupported.wav");
    let bytes = pcm16_wav_bytes(32_000, 2, 100);
    std::fs::write(&wav, &bytes).unwrap();

    let error = inspect_native_pcm_wav(&wav).unwrap_err();

    assert!(matches!(error, PlatformError::InvalidInput(_)));
}

pub(super) fn pcm16_wav_bytes(sample_rate_hz: u32, channel_count: u16, frames: u32) -> Vec<u8> {
    let block_alignment = channel_count * 2;
    let data_bytes = frames * u32::from(block_alignment);
    let riff_size = 4 + 8 + 16 + 8 + data_bytes;
    let mut wav = Vec::with_capacity(usize::try_from(riff_size + 8).unwrap());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&channel_count.to_le_bytes());
    wav.extend_from_slice(&sample_rate_hz.to_le_bytes());
    wav.extend_from_slice(&(sample_rate_hz * u32::from(block_alignment)).to_le_bytes());
    wav.extend_from_slice(&block_alignment.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(usize::try_from(riff_size + 8).unwrap(), 0);
    wav
}

#[cfg(windows)]
#[test]
fn windows_capability_probe_reports_media_foundation_runtime_evidence() {
    let report = probe_hlae_sequence_encoder_capabilities();

    assert_ne!(report.status, HlaeSequenceEncoderProbeStatus::Unsupported);
    if report.status == HlaeSequenceEncoderProbeStatus::EncoderCandidatesRegistered {
        assert!(report.media_foundation_started);
        assert!(report.registered_h264_encoder_count > 0);
        assert!(
            report.registered_hardware_h264_encoder_count <= report.registered_h264_encoder_count
        );
    }
}

#[cfg(not(windows))]
#[test]
fn non_windows_capability_probe_is_explicitly_unsupported() {
    let report = probe_hlae_sequence_encoder_capabilities();

    assert_eq!(report.status, HlaeSequenceEncoderProbeStatus::Unsupported);
    assert!(!report.media_foundation_started);
    assert!(!report.end_to_end_mp4_encode_verified);
}
