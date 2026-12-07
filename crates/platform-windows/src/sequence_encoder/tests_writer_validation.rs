use std::path::{Path, PathBuf};

use super::{tests::pcm16_wav_bytes, types::MAX_NATIVE_MP4_WIDTH, *};
use crate::PlatformError;

#[test]
fn native_mp4_writer_rejects_unbounded_media_before_creating_a_file() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("invalid.mp4");
    let error = NativeMp4VideoWriter::create(
        &output,
        NativeMp4VideoConfig {
            width: MAX_NATIVE_MP4_WIDTH + 2,
            height: 64,
            frame_count: 1,
            frame_rate: RationalFrameRate {
                numerator: 30,
                denominator: 1,
            },
            target_bitrate_bps: 500_000,
        },
    )
    .expect_err("oversized frame must be rejected");

    assert!(matches!(error, PlatformError::InvalidInput(_)));
    assert!(!output.exists());
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn native_mp4_writer_rejects_an_explicit_partial_outside_the_output_parent() {
    let output_directory = tempfile::tempdir().unwrap();
    let partial_directory = tempfile::tempdir().unwrap();
    let output = output_directory.path().join("result.mp4");
    let partial = partial_directory.path().join("result.partial.mp4");

    let error = NativeMp4VideoWriter::create_at_temporary_path(
        &output,
        &partial,
        NativeMp4VideoConfig {
            width: 64,
            height: 64,
            frame_count: 1,
            frame_rate: RationalFrameRate {
                numerator: 30,
                denominator: 1,
            },
            target_bitrate_bps: 500_000,
        },
    )
    .expect_err("an explicit partial must share the output's canonical parent");

    assert!(matches!(error, PlatformError::InvalidInput(_)));
    assert!(!output.exists());
    assert!(!partial.exists());
}

#[test]
fn native_mp4_audio_writer_applies_the_explicit_partial_path_contract() {
    let output_directory = tempfile::tempdir().unwrap();
    let partial_directory = tempfile::tempdir().unwrap();
    let output = output_directory.path().join("result.mp4");
    let partial = partial_directory.path().join("result.partial.mp4");
    let wav = output_directory.path().join("audio.wav");
    std::fs::write(&wav, pcm16_wav_bytes(48_000, 2, 1_600)).unwrap();

    let error = NativeMp4VideoWriter::create_with_pcm_wav_at_temporary_path(
        &output,
        &partial,
        NativeMp4VideoConfig {
            width: 64,
            height: 64,
            frame_count: 1,
            frame_rate: RationalFrameRate {
                numerator: 30,
                denominator: 1,
            },
            target_bitrate_bps: 500_000,
        },
        &wav,
    )
    .expect_err("audio encoding must use the same explicit partial path contract");

    assert!(matches!(error, PlatformError::InvalidInput(_)));
    assert!(!output.exists());
    assert!(!partial.exists());
}

#[test]
fn native_mp4_writer_rejects_unsafe_explicit_partial_names() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("result.mp4");
    let config = valid_native_mp4_config();

    for partial in [
        PathBuf::from("relative.partial.mp4"),
        directory.path().join("result.temporary.mp4"),
    ] {
        let error = NativeMp4VideoWriter::create_at_temporary_path(&output, &partial, config)
            .expect_err("unsafe explicit partial paths must fail before Media Foundation starts");
        assert!(matches!(error, PlatformError::InvalidInput(_)));
    }

    let identical = directory.path().join("result.partial.mp4");
    let error = NativeMp4VideoWriter::create_at_temporary_path(&identical, &identical, config)
        .expect_err("the final and partial paths must identify different files");
    assert!(matches!(error, PlatformError::InvalidInput(_)));

    let error = NativeMp4VideoWriter::create_at_temporary_path(
        Path::new("relative.mp4"),
        &directory.path().join("relative.partial.mp4"),
        config,
    )
    .expect_err("the final path must be absolute");
    assert!(matches!(error, PlatformError::InvalidInput(_)));
}

#[test]
fn native_mp4_writer_preserves_an_existing_explicit_partial() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("result.mp4");
    let partial = directory.path().join("result.partial.mp4");
    std::fs::write(&partial, b"crash evidence").unwrap();

    let error = NativeMp4VideoWriter::create_at_temporary_path(
        &output,
        &partial,
        valid_native_mp4_config(),
    )
    .expect_err("an existing leased partial must not be truncated");

    assert!(matches!(error, PlatformError::RecoveryPending));
    assert_eq!(std::fs::read(&partial).unwrap(), b"crash evidence");
    assert!(!output.exists());
}

#[test]
fn native_mp4_writer_treats_a_missing_parent_as_invalid_input() {
    let directory = tempfile::tempdir().unwrap();
    let missing_parent = directory.path().join("missing");
    let error = NativeMp4VideoWriter::create_at_temporary_path(
        &missing_parent.join("result.mp4"),
        &missing_parent.join("result.partial.mp4"),
        valid_native_mp4_config(),
    )
    .expect_err("both native MP4 parents must already exist");

    assert!(matches!(error, PlatformError::InvalidInput(_)));
    assert!(!missing_parent.exists());
}

#[cfg(windows)]
#[test]
fn native_mp4_writer_rejects_an_explicit_partial_under_a_junction_parent() {
    let directory = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let junction = directory.path().join("recordings-link");
    let status = std::process::Command::new("cmd")
        .args([
            "/d",
            "/c",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &external.path().to_string_lossy(),
        ])
        .status()
        .expect("invoke mklink");
    if !status.success() {
        return;
    }

    let output = junction.join("result.mp4");
    let partial = junction.join("result.partial.mp4");
    let error = NativeMp4VideoWriter::create_at_temporary_path(
        &output,
        &partial,
        valid_native_mp4_config(),
    )
    .expect_err("a reparse-point parent must fail closed");

    assert!(matches!(error, PlatformError::InvalidInput(_)));
    assert_eq!(std::fs::read_dir(external.path()).unwrap().count(), 0);
}

#[test]
fn native_mp4_writer_never_overwrites_an_existing_destination() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("existing.mp4");
    std::fs::write(&output, b"keep me").unwrap();
    let error = NativeMp4VideoWriter::create(
        &output,
        NativeMp4VideoConfig {
            width: 64,
            height: 64,
            frame_count: 1,
            frame_rate: RationalFrameRate {
                numerator: 30,
                denominator: 1,
            },
            target_bitrate_bps: 500_000,
        },
    )
    .expect_err("existing output must be preserved");

    assert!(matches!(error, PlatformError::RecoveryPending));
    assert_eq!(std::fs::read(&output).unwrap(), b"keep me");
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}

fn valid_native_mp4_config() -> NativeMp4VideoConfig {
    NativeMp4VideoConfig {
        width: 64,
        height: 64,
        frame_count: 1,
        frame_rate: RationalFrameRate {
            numerator: 30,
            denominator: 1,
        },
        target_bitrate_bps: 500_000,
    }
}
