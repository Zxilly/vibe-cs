use super::{tests::pcm16_wav_bytes, *};
use crate::PlatformError;

#[test]
#[ignore = "writes a real H.264 MP4 under target/ignored and requires Windows Media Foundation codecs"]
fn native_sink_writer_publishes_a_readable_h264_mp4() {
    let output_directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("ignored");
    std::fs::create_dir_all(&output_directory).expect("create ignored output directory");
    let output = output_directory.join(format!("mf-h264-smoke-{}.mp4", uuid::Uuid::new_v4()));
    let config = NativeMp4VideoConfig {
        width: 64,
        height: 64,
        frame_count: 12,
        frame_rate: RationalFrameRate {
            numerator: 30,
            denominator: 1,
        },
        target_bitrate_bps: 500_000,
    };
    let cancellation = crate::ProcessCancellation::default();
    let mut writer =
        NativeMp4VideoWriter::create(&output, config).expect("create Media Foundation MP4 writer");
    for frame_index in 0..config.frame_count {
        let frame = synthetic_bgra_frame(config.width, config.height, frame_index);
        let timing = writer
            .write_bgra_frame(&frame, &cancellation)
            .expect("write BGRA frame");
        assert_eq!(timing.sample_index, frame_index);
    }
    let summary = writer.finish(&cancellation).expect("publish MP4");

    assert_eq!(summary.frame_count, config.frame_count);
    assert_eq!(summary.video_duration_100ns, 4_000_000);
    assert!(!summary.audio_stream_included);
    assert!(summary.output_bytes > 1_024);
    assert!(output.is_file());

    let evidence = inspect_native_h264_mp4(&output)
        .expect("Media Foundation Source Reader accepts encoded MP4");
    assert!(evidence.video_subtype_is_h264);
    assert_eq!(
        (evidence.width, evidence.height),
        (config.width, config.height)
    );
    assert_eq!(evidence.frame_rate, config.frame_rate);
    assert_eq!(evidence.sample_count, config.frame_count);
    assert!(evidence.timestamps_are_monotonic);
    assert!(evidence.video_duration_100ns.abs_diff(4_000_000) <= 1);
}

#[test]
#[ignore = "writes a real fractional-rate H.264 MP4 under target/ignored"]
fn native_sink_writer_preserves_fractional_frame_rate_and_duration() {
    let output_directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("ignored");
    std::fs::create_dir_all(&output_directory).unwrap();
    let output = output_directory.join(format!(
        "mf-h264-fractional-smoke-{}.mp4",
        uuid::Uuid::new_v4()
    ));
    let config = NativeMp4VideoConfig {
        width: 64,
        height: 64,
        frame_count: 30,
        frame_rate: RationalFrameRate {
            numerator: 30_000,
            denominator: 1_001,
        },
        target_bitrate_bps: 500_000,
    };
    let cancellation = crate::ProcessCancellation::default();
    let mut writer = NativeMp4VideoWriter::create(&output, config).unwrap();
    for frame_index in 0..config.frame_count {
        writer
            .write_bgra_frame(
                &synthetic_bgra_frame(config.width, config.height, frame_index),
                &cancellation,
            )
            .unwrap();
    }
    let summary = writer.finish(&cancellation).unwrap();
    let inspection = inspect_native_h264_mp4(&output).unwrap();

    assert_eq!(summary.video_duration_100ns, 10_010_000);
    assert_eq!(inspection.frame_rate, config.frame_rate);
    assert_eq!(inspection.sample_count, config.frame_count);
    assert!(inspection.timestamps_are_monotonic);
    assert!(
        inspection.video_duration_100ns.abs_diff(10_010_000)
            <= i64::try_from(config.frame_count).unwrap().cast_unsigned()
    );
}

#[test]
#[ignore = "writes and reads back a real H.264/AAC MP4 under target/ignored"]
fn native_sink_writer_muxes_pcm_wav_as_aac_and_pads_the_tail() {
    let output_directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("ignored");
    std::fs::create_dir_all(&output_directory).unwrap();
    let id = uuid::Uuid::new_v4();
    let wav = output_directory.join(format!("mf-aac-source-{id}.wav"));
    let output = output_directory.join(format!("mf-h264-aac-smoke-{id}.mp4"));
    // 200 sample frames short of the 19,200 frames required by 12/30s.
    std::fs::write(&wav, pcm16_wav_bytes(48_000, 2, 19_000)).unwrap();
    let config = NativeMp4VideoConfig {
        width: 64,
        height: 64,
        frame_count: 12,
        frame_rate: RationalFrameRate {
            numerator: 30,
            denominator: 1,
        },
        target_bitrate_bps: 500_000,
    };
    let cancellation = crate::ProcessCancellation::default();
    let mut writer = NativeMp4VideoWriter::create_with_pcm_wav(&output, config, &wav).unwrap();
    for frame_index in 0..config.frame_count {
        writer
            .write_bgra_frame(
                &synthetic_bgra_frame(config.width, config.height, frame_index),
                &cancellation,
            )
            .unwrap();
    }
    let summary = writer.finish(&cancellation).unwrap();
    let inspection = inspect_native_h264_mp4(&output).unwrap();

    assert!(summary.audio_stream_included);
    assert!(inspection.video_subtype_is_h264);
    assert!(inspection.audio_stream_is_aac);
    assert_eq!(inspection.sample_count, 12);
    assert!(inspection.audio_sample_count > 0);
    assert!(inspection.timestamps_are_monotonic);
    assert!(inspection.audio_timestamps_are_monotonic);
    let one_video_frame = 333_333_i64;
    assert!(
        inspection
            .audio_duration_100ns
            .abs_diff(inspection.video_duration_100ns)
            <= one_video_frame.cast_unsigned()
    );
}

#[test]
#[ignore = "writes and reads back a real trimmed H.264/AAC MP4 under target/ignored"]
fn native_sink_writer_trims_pcm_wav_at_the_video_boundary() {
    let output_directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("ignored");
    std::fs::create_dir_all(&output_directory).unwrap();
    let id = uuid::Uuid::new_v4();
    let wav = output_directory.join(format!("mf-aac-trim-source-{id}.wav"));
    let output = output_directory.join(format!("mf-h264-aac-trim-smoke-{id}.mp4"));
    // 4,800 sample frames longer than the 19,200-frame video timeline.
    std::fs::write(&wav, pcm16_wav_bytes(48_000, 2, 24_000)).unwrap();
    let config = NativeMp4VideoConfig {
        width: 64,
        height: 64,
        frame_count: 12,
        frame_rate: RationalFrameRate {
            numerator: 30,
            denominator: 1,
        },
        target_bitrate_bps: 500_000,
    };
    let cancellation = crate::ProcessCancellation::default();
    let mut writer = NativeMp4VideoWriter::create_with_pcm_wav(&output, config, &wav).unwrap();
    assert_eq!(
        writer.audio.as_ref().unwrap().timing.adjustment,
        HlaeAudioLengthAdjustment::TrimEnd {
            sample_frame_count: 4_800
        }
    );
    for frame_index in 0..config.frame_count {
        writer
            .write_bgra_frame(
                &synthetic_bgra_frame(config.width, config.height, frame_index),
                &cancellation,
            )
            .unwrap();
    }
    let summary = writer.finish(&cancellation).unwrap();
    let inspection = inspect_native_h264_mp4(&output).unwrap();

    assert!(summary.audio_stream_included);
    assert!(inspection.audio_stream_is_aac);
    assert!(inspection.audio_timestamps_are_monotonic);
    assert!(
        inspection
            .audio_duration_100ns
            .abs_diff(inspection.video_duration_100ns)
            <= 333_333
    );
}

#[test]
#[ignore = "writes and reads back a real 44.1-kHz mono H.264/AAC MP4"]
fn native_sink_writer_muxes_44100_hz_mono_pcm_as_aac() {
    let output_directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("ignored");
    std::fs::create_dir_all(&output_directory).unwrap();
    let id = uuid::Uuid::new_v4();
    let wav = output_directory.join(format!("mf-aac-44100-source-{id}.wav"));
    let output = output_directory.join(format!("mf-h264-aac-44100-smoke-{id}.mp4"));
    std::fs::write(&wav, pcm16_wav_bytes(44_100, 1, 8_820)).unwrap();
    let config = NativeMp4VideoConfig {
        width: 64,
        height: 64,
        frame_count: 6,
        frame_rate: RationalFrameRate {
            numerator: 30,
            denominator: 1,
        },
        target_bitrate_bps: 500_000,
    };
    let cancellation = crate::ProcessCancellation::default();
    let mut writer = NativeMp4VideoWriter::create_with_pcm_wav(&output, config, &wav).unwrap();
    for frame_index in 0..config.frame_count {
        writer
            .write_bgra_frame(
                &synthetic_bgra_frame(config.width, config.height, frame_index),
                &cancellation,
            )
            .unwrap();
    }
    assert!(writer.finish(&cancellation).unwrap().audio_stream_included);
    let inspection = inspect_native_h264_mp4(&output).unwrap();

    assert!(inspection.audio_stream_is_aac);
    assert!(inspection.audio_sample_count > 0);
    assert!(inspection.audio_timestamps_are_monotonic);
    assert!(
        inspection
            .audio_duration_100ns
            .abs_diff(inspection.video_duration_100ns)
            <= 333_333
    );
}

#[test]
#[ignore = "opens a real Windows Media Foundation H.264 pipeline"]
fn cancelled_native_sink_writer_removes_its_unpublished_partial_file() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("cancelled.mp4");
    let config = NativeMp4VideoConfig {
        width: 64,
        height: 64,
        frame_count: 2,
        frame_rate: RationalFrameRate {
            numerator: 30,
            denominator: 1,
        },
        target_bitrate_bps: 500_000,
    };
    let mut writer = NativeMp4VideoWriter::create(&output, config).unwrap();
    let partial = writer.temporary_path.clone();
    assert!(partial.is_file());
    let cancellation = crate::ProcessCancellation::default();
    cancellation.cancel();

    let error = writer
        .write_bgra_frame(
            &synthetic_bgra_frame(config.width, config.height, 0),
            &cancellation,
        )
        .expect_err("cancelled write must stop before accepting a frame");
    assert!(matches!(
        error,
        PlatformError::Cancelled { process_id: None }
    ));
    drop(writer);

    assert!(!partial.exists());
    assert!(!output.exists());
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

fn synthetic_bgra_frame(width: u32, height: u32, frame_index: u64) -> Vec<u8> {
    let mut frame = vec![0_u8; (width * height * 4) as usize];
    let frame_modulo = u32::try_from(frame_index % 256).expect("modulo fits u32");
    for y in 0..height {
        for x in 0..width {
            let offset = ((y * width + x) * 4) as usize;
            frame[offset] = u8::try_from((x + frame_modulo * 3) % 256).expect("modulo fits u8");
            frame[offset + 1] =
                u8::try_from((y * 4 + frame_modulo * 7) % 256).expect("modulo fits u8");
            frame[offset + 2] =
                u8::try_from((x + y + frame_modulo * 11) % 256).expect("modulo fits u8");
            frame[offset + 3] = 255;
        }
    }
    frame
}
