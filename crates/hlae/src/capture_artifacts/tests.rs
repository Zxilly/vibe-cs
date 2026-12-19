use std::{fs, path::Path};

use crate::{CaptureLayers, CaptureSettings, HlaeError};

use super::*;

#[test]
fn derives_scheduler_tolerant_frame_bounds_from_the_observed_tick_span() {
    assert_eq!(
        hlae_frame_count_bounds(1_000, 1_640, 64.0, 60).unwrap(),
        HlaeFrameCountBounds {
            minimum: 598,
            maximum: 603,
        }
    );
}

#[test]
fn allows_the_inclusive_terminal_frame_seen_in_real_hlae_capture() {
    assert_eq!(
        hlae_frame_count_bounds(1_000, 1_788, 64.0, 60).unwrap(),
        HlaeFrameCountBounds {
            minimum: 736,
            maximum: 742,
        }
    );
}

#[test]
fn keeps_a_short_observed_capture_non_empty() {
    assert_eq!(
        hlae_frame_count_bounds(1_000, 1_001, 64.0, 60).unwrap(),
        HlaeFrameCountBounds {
            minimum: 1,
            maximum: 4,
        }
    );
}

#[test]
fn rejects_invalid_or_unbounded_observed_capture_spans() {
    for result in [
        hlae_frame_count_bounds(1_000, 1_000, 64.0, 60),
        hlae_frame_count_bounds(1_001, 1_000, 64.0, 60),
        hlae_frame_count_bounds(0, 64, f64::NAN, 60),
        hlae_frame_count_bounds(0, u32::MAX, 1.0, 1_000),
    ] {
        assert!(matches!(result, Err(HlaeError::InvalidPlan(_))));
    }
}

#[test]
fn reserves_the_larger_openexr_depth_staging_budget() {
    let mut screen = CaptureSettings {
        fps: 60,
        width: 320,
        height: 240,
        record_wav: false,
        layers: CaptureLayers {
            screen: true,
            world: false,
            depth: false,
        },
    };
    let screen_estimate = estimate_hlae_capture_span_resources(0, 64, 64.0, &screen).unwrap();

    screen.layers.depth = true;
    let with_depth = estimate_hlae_capture_span_resources(0, 64, 64.0, &screen).unwrap();

    assert_eq!(screen_estimate.layer_count, 1);
    assert_eq!(with_depth.layer_count, 2);
    assert!(with_depth.video_bytes > screen_estimate.video_bytes);
    // One EXR frame includes a bounded header and reserves 16 bytes per pixel.
    let expected_depth_frame = 320_u64 * 240 * 16 + 64 * 1024;
    let frames = with_depth.maximum_frame_count as u64;
    assert_eq!(
        with_depth.video_bytes - screen_estimate.video_bytes,
        expected_depth_frame * frames
    );
}

fn write_tga(path: &Path, width: u16, height: u16, pixels_bgr: &[u8]) {
    let mut bytes = vec![0_u8; 18];
    bytes[2] = 2;
    bytes[12..14].copy_from_slice(&width.to_le_bytes());
    bytes[14..16].copy_from_slice(&height.to_le_bytes());
    bytes[16] = 24;
    bytes[17] = 1 << 5;
    bytes.extend_from_slice(pixels_bgr);
    fs::write(path, bytes).unwrap();
}

fn write_bgra_tga(path: &Path, width: u16, height: u16, top_down: bool, pixels_bgra: &[u8]) {
    let mut bytes = vec![0_u8; 18];
    bytes[2] = 2;
    bytes[12..14].copy_from_slice(&width.to_le_bytes());
    bytes[14..16].copy_from_slice(&height.to_le_bytes());
    bytes[16] = 32;
    bytes[17] = 8 | if top_down { 1 << 5 } else { 0 };
    bytes.extend_from_slice(pixels_bgra);
    fs::write(path, bytes).unwrap();
}

#[test]
fn binds_a_contiguous_managed_take_and_decodes_bgra() {
    let temporary = tempfile::tempdir().unwrap();
    let managed = temporary.path().join("captures");
    let take = managed.join("job-1").join("take0000");
    fs::create_dir_all(&take).unwrap();
    write_tga(&take.join("00000.tga"), 2, 1, &[1, 2, 3, 4, 5, 6]);
    write_tga(&take.join("00001.tga"), 2, 1, &[7, 8, 9, 10, 11, 12]);
    fs::write(take.join("audio.wav"), b"RIFF----WAVE").unwrap();

    let inventory = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 2,
            height: 1,
            require_audio: true,
            maximum_frames: 60,
        },
    )
    .unwrap();

    assert_eq!(inventory.frames.len(), 2);
    assert_eq!(
        inventory.audio_wav,
        Some(dunce::canonicalize(take.join("audio.wav")).unwrap())
    );
    assert_eq!(
        decode_hlae_tga_bgra(&inventory.frames[0], 2, 1).unwrap(),
        vec![1, 2, 3, 255, 4, 5, 6, 255]
    );
}

#[test]
fn binds_hlae_multi_stream_take_and_keeps_screen_as_encoder_frames() {
    let temporary = tempfile::tempdir().unwrap();
    let managed = temporary.path().join("captures");
    let take = managed.join("job-1").join("take0000");
    fs::create_dir_all(take.join("screen")).unwrap();
    fs::create_dir_all(take.join("vibeWorld")).unwrap();
    fs::create_dir_all(take.join("vibeDepth")).unwrap();
    for stream in ["screen", "vibeWorld", "vibeDepth"] {
        write_tga(&take.join(stream).join("00000.tga"), 1, 1, &[1, 2, 3]);
        write_tga(&take.join(stream).join("00001.tga"), 1, 1, &[4, 5, 6]);
    }
    fs::write(take.join("audio.wav"), b"RIFF----WAVE").unwrap();

    let inventory = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: true,
            maximum_frames: 60,
        },
    )
    .unwrap();

    assert_eq!(inventory.frames.len(), 2);
    assert_eq!(inventory.passes.len(), 3);
    assert_eq!(inventory.passes["vibeWorld"].frames.len(), 2);
    assert_eq!(inventory.passes["vibeDepth"].frames.len(), 2);
    assert_eq!(inventory.passes["screen"].frames, inventory.frames);
}

#[test]
fn accepts_openexr_depth_frames_in_the_named_depth_stream() {
    let temporary = tempfile::tempdir().unwrap();
    let managed = temporary.path().join("captures");
    let take = managed.join("job-1").join("take0000");
    fs::create_dir_all(take.join("screen")).unwrap();
    fs::create_dir_all(take.join("vibeDepth")).unwrap();
    write_tga(&take.join("screen/00000.tga"), 1, 1, &[1, 2, 3]);
    let mut exr = vec![0x76, 0x2f, 0x31, 0x01, 0, 0, 0, 0];
    exr.extend_from_slice(b"dataWindow\0box2i\0");
    exr.extend_from_slice(&16_u32.to_le_bytes());
    exr.extend_from_slice(&0_i32.to_le_bytes());
    exr.extend_from_slice(&0_i32.to_le_bytes());
    exr.extend_from_slice(&0_i32.to_le_bytes());
    exr.extend_from_slice(&0_i32.to_le_bytes());
    exr.push(0);
    fs::write(take.join("vibeDepth/00000.exr"), exr).unwrap();

    let inventory = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
    )
    .unwrap();

    assert_eq!(inventory.frames.len(), 1);
    assert_eq!(inventory.passes["vibeDepth"].frames.len(), 1);
    assert_eq!(
        inventory.passes["vibeDepth"].frames[0]
            .extension()
            .and_then(|extension| extension.to_str()),
        Some("exr")
    );
}

#[test]
fn rejects_openexr_data_window_that_overflows_capture_dimensions() {
    let temporary = tempfile::tempdir().unwrap();
    let managed = temporary.path().join("captures");
    let take = managed.join("job-1").join("take0000");
    fs::create_dir_all(take.join("screen")).unwrap();
    fs::create_dir_all(take.join("vibeDepth")).unwrap();
    write_tga(&take.join("screen/00000.tga"), 1, 1, &[1, 2, 3]);
    let mut exr = vec![0x76, 0x2f, 0x31, 0x01, 0, 0, 0, 0];
    exr.extend_from_slice(b"dataWindow\0box2i\0");
    exr.extend_from_slice(&16_u32.to_le_bytes());
    exr.extend_from_slice(&i32::MIN.to_le_bytes());
    exr.extend_from_slice(&0_i32.to_le_bytes());
    exr.extend_from_slice(&i32::MAX.to_le_bytes());
    exr.extend_from_slice(&0_i32.to_le_bytes());
    exr.push(0);
    fs::write(take.join("vibeDepth/00000.exr"), exr).unwrap();

    let error = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
    )
    .unwrap_err();

    assert!(error.to_string().contains("dataWindow width is invalid"));
}

#[test]
fn rejects_a_take_with_a_missing_frame_instead_of_encoding_partial_video() {
    let temporary = tempfile::tempdir().unwrap();
    let managed = temporary.path().join("captures");
    let take = managed.join("job-1").join("take0000");
    fs::create_dir_all(&take).unwrap();
    write_tga(&take.join("00000.tga"), 1, 1, &[1, 2, 3]);
    write_tga(&take.join("00002.tga"), 1, 1, &[4, 5, 6]);

    let error = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
    )
    .unwrap_err();

    assert!(error.to_string().contains("expected 00001, found 00002"));
}

#[test]
fn decodes_bottom_up_bgra_without_losing_alpha() {
    let temporary = tempfile::tempdir().unwrap();
    let frame = temporary.path().join("00000.tga");
    // HLAE stores the lower row first when the top-down descriptor bit is absent.
    write_bgra_tga(&frame, 1, 2, false, &[10, 20, 30, 40, 1, 2, 3, 4]);

    assert_eq!(
        decode_hlae_tga_bgra(&frame, 1, 2).unwrap(),
        vec![1, 2, 3, 4, 10, 20, 30, 40]
    );
}

#[test]
fn preserves_top_down_bgra_without_per_pixel_rewriting() {
    let temporary = tempfile::tempdir().unwrap();
    let frame = temporary.path().join("00000.tga");
    let pixels = [1, 2, 3, 4, 10, 20, 30, 40];
    write_bgra_tga(&frame, 2, 1, true, &pixels);

    assert_eq!(decode_hlae_tga_bgra(&frame, 2, 1).unwrap(), pixels);
}

#[test]
fn rejects_unexpected_artifacts_and_non_hlae_alpha_descriptors() {
    let temporary = tempfile::tempdir().unwrap();
    let managed = temporary.path().join("captures");
    let take = managed.join("job-1").join("take0000");
    fs::create_dir_all(&take).unwrap();
    write_tga(&take.join("00000.tga"), 1, 1, &[1, 2, 3]);
    fs::write(take.join("capture.log"), b"not part of an HLAE take").unwrap();

    let error = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("unexpected take artifact"));

    fs::remove_file(take.join("capture.log")).unwrap();
    let mut invalid = fs::read(take.join("00000.tga")).unwrap();
    invalid[17] = 8;
    fs::write(take.join("00000.tga"), invalid).unwrap();
    let error = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expected uncompressed true-color TGA")
    );
}
