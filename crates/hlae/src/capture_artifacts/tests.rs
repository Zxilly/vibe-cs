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
fn reserves_the_larger_openexr_depth_and_pcm_staging_budgets() {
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
    screen.record_wav = true;
    let with_depth = estimate_hlae_capture_span_resources(0, 64, 64.0, &screen).unwrap();

    assert_eq!(screen_estimate.layer_count, 1);
    assert_eq!(with_depth.layer_count, 2);
    assert!(with_depth.video_bytes > screen_estimate.video_bytes);
    // One EXR frame includes a bounded header and reserves 16 bytes per pixel.
    let expected_depth_frame = 320_u64 * 240 * 16 + 64 * 1024;
    let frames = with_depth.maximum_frame_count as u64;
    assert_eq!(with_depth.audio_bytes, frames * (192_000 / 60) + 46);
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

#[path = "../../tests/fixtures/depth.rs"]
mod depth;

static DEPTH_EXR: std::sync::LazyLock<Vec<u8>> =
    std::sync::LazyLock::new(|| depth::depth_frame(128, 128, false));
const DEPTH_HEADER_LEN: usize = 277;

#[test]
fn snapshots_allow_incomplete_frames_but_reject_mixed_stream_formats() {
    let root = tempfile::tempdir().unwrap();
    let take = root.path().join("take0000");
    let depth = take.join("vibeDepth");
    fs::create_dir_all(&depth).unwrap();
    let expectation = HlaeTakeExpectation {
        width: 128,
        height: 128,
        require_audio: false,
        maximum_frames: 2,
    };
    let snapshot = || snapshot_hlae_take(root.path(), &take, expectation);
    let empty = snapshot().unwrap();
    fs::write(depth.join("00001.exr"), &DEPTH_EXR[..DEPTH_HEADER_LEN]).unwrap();
    let partial = snapshot().unwrap();
    assert_ne!(empty, partial);
    fs::write(depth.join("00001.exr"), &*DEPTH_EXR).unwrap();
    assert_ne!(partial, snapshot().unwrap());
    fs::write(depth.join("00000.tga"), []).unwrap();
    assert!(
        snapshot()
            .unwrap_err()
            .to_string()
            .contains("mixed image formats")
    );
}

#[test]
fn accepts_openexr_depth_frames_larger_than_the_header_limit() {
    let temporary = tempfile::tempdir().unwrap();
    let managed = temporary.path().join("captures");
    let take = managed.join("job-1").join("take0000");
    fs::create_dir_all(take.join("screen")).unwrap();
    fs::create_dir_all(take.join("vibeDepth")).unwrap();
    write_tga(
        &take.join("screen/00000.tga"),
        128,
        128,
        &vec![0; 128 * 128 * 3],
    );
    fs::write(take.join("vibeDepth/00000.exr"), &*DEPTH_EXR).unwrap();

    let inventory = inspect_hlae_take(
        &managed,
        &take,
        HlaeTakeExpectation {
            width: 128,
            height: 128,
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
fn requires_the_openexr_header_terminator_within_the_first_64_kib() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("00000.exr");
    for header_size in [65_536, 65_537] {
        let mut exr = DEPTH_EXR[..DEPTH_HEADER_LEN - 1].to_vec();
        exr.extend_from_slice(b"comments\0string\0");
        let padding = header_size - exr.len() - 4 - 1;
        exr.extend_from_slice(&u32::try_from(padding).unwrap().to_le_bytes());
        exr.resize(header_size - 1, b'x');
        exr.push(0);
        // Moving the header end also moves every scan line block.
        let offsets_end = DEPTH_HEADER_LEN + 128 * 8;
        for &entry in DEPTH_EXR[DEPTH_HEADER_LEN..offsets_end].as_chunks::<8>().0 {
            let offset = u64::from_le_bytes(entry);
            exr.extend_from_slice(
                &(offset + (header_size - DEPTH_HEADER_LEN) as u64).to_le_bytes(),
            );
        }
        exr.extend_from_slice(&DEPTH_EXR[offsets_end..]);
        fs::write(&path, exr).unwrap();

        let result = validate_exr_file(&path, 128, 128);
        if header_size == 65_536 {
            result.unwrap();
        } else {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("header is truncated")
            );
        }
    }
}

#[test]
fn rejects_openexr_without_a_terminator_or_with_wrong_dimensions() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("00000.exr");
    fs::write(&path, &DEPTH_EXR[..DEPTH_HEADER_LEN - 1]).unwrap();
    let error = validate_exr_file(&path, 128, 128).unwrap_err();
    assert!(error.to_string().contains("header is truncated"));

    fs::write(&path, &*DEPTH_EXR).unwrap();
    let error = validate_exr_file(&path, 1, 1).unwrap_err();
    assert!(error.to_string().contains("dataWindow disagrees"));
}

#[test]
fn checks_openexr_scanline_table_and_payload_separately_from_the_header() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("00000.exr");
    let zip = depth::depth_frame(17, 19, true);
    for (frame, width, height) in [(DEPTH_EXR.as_slice(), 128, 128), (&zip, 17, 19)] {
        fs::write(&path, frame).unwrap();
        validate_exr_file(&path, width, height).unwrap();
        for len in [DEPTH_HEADER_LEN, DEPTH_HEADER_LEN + 7, frame.len() - 1] {
            fs::write(&path, &frame[..len]).unwrap();
            assert!(
                validate_exr_file(&path, width, height).is_err(),
                "accepted {len} bytes"
            );
        }
        let mut missing_offset = frame.to_vec();
        missing_offset[DEPTH_HEADER_LEN..DEPTH_HEADER_LEN + 8].fill(0);
        fs::write(&path, missing_offset).unwrap();
        assert!(validate_exr_file(&path, width, height).is_err());
    }
}

#[test]
fn rejects_openexr_with_ambiguous_or_non_depth_headers() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("00000.exr");
    let find = |key: &[u8]| DEPTH_EXR.windows(key.len()).position(|v| v == key).unwrap();
    for (key, replacement) in [
        (&b"Z\0\x02"[..], &b"R\0\x02"[..]),
        (b"Z\0\x02", b"Z\0\x01"),
        (
            b"compression\0compression\0\x01\0\0\0\0",
            b"compression\0compression\0\x01\0\0\0\xff",
        ),
        (
            b"channels\0chlist\0\x13\0\0\0",
            b"channels\0chlist\0\xff\xff\xff\xff",
        ),
        (b"lineOrder\0lineOrder\0", b"lineOrder\0bogusType\0"),
    ] {
        let mut frame = DEPTH_EXR.to_vec();
        let offset = find(key);
        frame[offset..offset + key.len()].copy_from_slice(replacement);
        fs::write(&path, frame).unwrap();
        assert!(
            validate_exr_file(&path, 128, 128).is_err(),
            "accepted {replacement:?}"
        );
    }
    let window = b"dataWindow\0box2i\0";
    let offset = find(window);
    let mut frame = DEPTH_EXR.to_vec();
    frame.splice(
        8..8,
        DEPTH_EXR[offset..offset + window.len() + 4 + 16]
            .iter()
            .copied(),
    );
    fs::write(&path, frame).unwrap();
    let error = validate_exr_file(&path, 128, 128).unwrap_err();
    assert!(error.to_string().contains("duplicate"));

    let mut frame = DEPTH_EXR.to_vec();
    let start = offset + window.len() + 4;
    frame[start..start + 4].copy_from_slice(&i32::MIN.to_le_bytes());
    frame[start + 8..start + 12].copy_from_slice(&i32::MAX.to_le_bytes());
    fs::write(&path, frame).unwrap();
    let error = validate_exr_file(&path, 128, 128).unwrap_err();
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
