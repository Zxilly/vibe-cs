use vibe_cs_platform_windows::{PlatformError, ProcessCancellation};

#[cfg(windows)]
use super::write_test_pcm_wav;
use super::{
    super::{HlaeTakeMp4EncodeError, HlaeTakeMp4EncodeRequest, RuntimeHlaeSequenceEncoder},
    write_test_tga,
};

#[test]
fn sequence_encoder_rejects_a_gapped_take_without_publishing_an_mp4() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    write_test_tga(&take_directory.join("00000.tga"), 320, 240);
    write_test_tga(&take_directory.join("00002.tga"), 320, 240);
    let output = directory.path().join("result.mp4");

    let error = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: managed_root,
            take_directory,
            output_path: output.clone(),
            partial_output_path: output.with_extension("partial.mp4"),
            width: 320,
            height: 240,
            fps: 60,
            target_bitrate_bps: 4_000_000,
            require_audio: false,
            maximum_frames: 60,
            minimum_frames: 1,
        },
        &vibe_cs_platform_windows::ProcessCancellation::default(),
    )
    .expect_err("gapped HLAE sequence must fail closed");

    assert!(matches!(error, HlaeTakeMp4EncodeError::Capture(_)));
    assert!(!output.exists());
}

#[test]
fn sequence_encoder_rejects_a_contiguous_but_prematurely_stopped_take() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    write_test_tga(&take_directory.join("00000.tga"), 320, 240);
    let output = directory.path().join("result.mp4");

    let error = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: managed_root,
            take_directory,
            output_path: output.clone(),
            partial_output_path: output.with_extension("partial.mp4"),
            width: 320,
            height: 240,
            fps: 60,
            target_bitrate_bps: 4_000_000,
            require_audio: false,
            maximum_frames: 120,
            minimum_frames: 119,
        },
        &ProcessCancellation::default(),
    )
    .expect_err("an early clean stop must not publish a short MP4");

    assert!(matches!(
        error,
        HlaeTakeMp4EncodeError::Platform(PlatformError::InvalidInput(message))
            if message.contains("ended early")
    ));
    assert!(!output.exists());
}

#[test]
fn sequence_encoder_rejects_unknown_take_artifacts_without_publishing() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    write_test_tga(&take_directory.join("00000.tga"), 320, 240);
    std::fs::write(take_directory.join("unexpected.txt"), b"not an HLAE frame")
        .expect("unexpected take artifact");
    let output = directory.path().join("result.mp4");

    let error = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: managed_root,
            take_directory,
            output_path: output.clone(),
            partial_output_path: output.with_extension("partial.mp4"),
            width: 320,
            height: 240,
            fps: 60,
            target_bitrate_bps: 4_000_000,
            require_audio: false,
            maximum_frames: 60,
            minimum_frames: 1,
        },
        &ProcessCancellation::default(),
    )
    .expect_err("unknown take artifacts must fail closed");

    assert!(matches!(error, HlaeTakeMp4EncodeError::Capture(_)));
    assert!(!output.exists());
}

#[test]
fn sequence_encoder_rejects_a_malformed_wav_before_publishing() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    write_test_tga(&take_directory.join("00000.tga"), 320, 240);
    std::fs::write(take_directory.join("audio.wav"), b"RIFF\0\0\0\0WAVE")
        .expect("malformed marker-only WAV");
    let output = directory.path().join("result.mp4");

    let error = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: managed_root,
            take_directory,
            output_path: output.clone(),
            partial_output_path: output.with_extension("partial.mp4"),
            width: 320,
            height: 240,
            fps: 60,
            target_bitrate_bps: 4_000_000,
            require_audio: true,
            maximum_frames: 60,
            minimum_frames: 1,
        },
        &ProcessCancellation::default(),
    )
    .expect_err("malformed PCM WAV must fail closed");

    assert!(matches!(
        error,
        HlaeTakeMp4EncodeError::Platform(PlatformError::InvalidInput(_))
    ));
    assert!(!output.exists());
}

#[test]
fn sequence_encoder_honors_pre_cancellation_without_publishing() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let output = directory.path().join("cancelled.mp4");
    let cancellation = ProcessCancellation::default();
    cancellation.cancel();

    let error = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: directory.path().join("missing-managed-root"),
            take_directory: directory.path().join("missing-take"),
            output_path: output.clone(),
            partial_output_path: output.with_extension("partial.mp4"),
            width: 320,
            height: 240,
            fps: 60,
            target_bitrate_bps: 4_000_000,
            require_audio: false,
            maximum_frames: 60,
            minimum_frames: 1,
        },
        &cancellation,
    )
    .expect_err("pre-cancelled encode must stop before filesystem work");

    assert!(matches!(
        error,
        HlaeTakeMp4EncodeError::Platform(PlatformError::Cancelled { process_id: None })
    ));
    assert!(!output.exists());
}

#[test]
fn sequence_encoder_never_overwrites_an_existing_destination() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    write_test_tga(&take_directory.join("00000.tga"), 320, 240);
    let output = directory.path().join("result.mp4");
    std::fs::write(&output, b"keep me").expect("existing destination");

    let error = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: managed_root,
            take_directory,
            output_path: output.clone(),
            partial_output_path: output.with_extension("partial.mp4"),
            width: 320,
            height: 240,
            fps: 60,
            target_bitrate_bps: 4_000_000,
            require_audio: false,
            maximum_frames: 60,
            minimum_frames: 1,
        },
        &ProcessCancellation::default(),
    )
    .expect_err("existing MP4 destination must not be replaced");

    assert!(matches!(
        error,
        HlaeTakeMp4EncodeError::Platform(PlatformError::RecoveryPending)
    ));
    assert_eq!(
        std::fs::read(output).expect("existing destination"),
        b"keep me"
    );
}

#[test]
fn sequence_encoder_preserves_the_exact_leased_partial_output() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    write_test_tga(&take_directory.join("00000.tga"), 320, 240);
    let output = directory.path().join("result.mp4");
    let partial = directory.path().join("result.partial.mp4");
    std::fs::write(&partial, b"crash evidence").expect("existing leased partial");

    let error = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: managed_root,
            take_directory,
            output_path: output.clone(),
            partial_output_path: partial.clone(),
            width: 320,
            height: 240,
            fps: 60,
            target_bitrate_bps: 4_000_000,
            require_audio: false,
            maximum_frames: 60,
            minimum_frames: 1,
        },
        &ProcessCancellation::default(),
    )
    .expect_err("the encoder must never truncate a leased partial output");

    assert!(matches!(
        error,
        HlaeTakeMp4EncodeError::Platform(PlatformError::RecoveryPending)
    ));
    assert_eq!(
        std::fs::read(partial).expect("existing partial survives"),
        b"crash evidence"
    );
    assert!(!output.exists());
}

#[cfg(windows)]
#[test]
#[ignore = "runs the real Windows Media Foundation H.264/AAC pipeline"]
fn sequence_encoder_streams_a_managed_hlae_take_to_verified_h264_aac_mp4() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    for index in 0..3 {
        write_test_tga(&take_directory.join(format!("{index:05}.tga")), 320, 240);
    }
    write_test_pcm_wav(&take_directory.join("audio.wav"), 4_800);
    let output = directory.path().join("result.mp4");

    let evidence = RuntimeHlaeSequenceEncoder::encode(
        &HlaeTakeMp4EncodeRequest {
            managed_output_root: managed_root,
            take_directory,
            output_path: output.clone(),
            partial_output_path: output.with_extension("partial.mp4"),
            width: 320,
            height: 240,
            fps: 30,
            target_bitrate_bps: 2_000_000,
            require_audio: true,
            maximum_frames: 60,
            minimum_frames: 1,
        },
        &ProcessCancellation::default(),
    )
    .expect("real Media Foundation encode");

    assert_eq!(evidence.summary.output_path, output);
    assert_eq!(evidence.summary.frame_count, 3);
    assert!(evidence.summary.audio_stream_included);
    assert!(evidence.inspection.video_subtype_is_h264);
    assert!(evidence.inspection.audio_stream_is_aac);
    assert_eq!(
        (evidence.inspection.width, evidence.inspection.height),
        (320, 240)
    );
    assert_eq!(evidence.inspection.sample_count, 3);
    assert!(evidence.inspection.timestamps_are_monotonic);
    assert!(evidence.inspection.audio_timestamps_are_monotonic);
    assert!(output.is_file());
}
