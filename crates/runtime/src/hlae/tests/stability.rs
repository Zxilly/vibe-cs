use std::{io::Write as _, path::Path, time::Duration};

use vibe_cs_hlae::HlaeTakeExpectation;
use vibe_cs_platform_windows::ProcessCancellation;

#[path = "../../../../hlae/tests/fixtures/depth.rs"]
mod depth;

use super::{
    super::{HlaeTakeStabilityError, HlaeTakeStabilityPolicy, wait_for_stable_hlae_take},
    create_directory_link, write_test_tga,
};

#[tokio::test]
async fn take_stability_waits_for_a_growing_frame_then_returns_the_valid_inventory() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    let frame = take_directory.join("00000.tga");
    let mut header = vec![0_u8; 18];
    header[2] = 2;
    header[12..14].copy_from_slice(&10_u16.to_le_bytes());
    header[14..16].copy_from_slice(&1_u16.to_le_bytes());
    header[16] = 24;
    header[17] = 0x20;
    std::fs::write(&frame, header).expect("partial TGA header");

    let growing_frame = frame.clone();
    let writer = tokio::spawn(async move {
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(3)).await;
            std::fs::OpenOptions::new()
                .append(true)
                .open(&growing_frame)
                .expect("open growing frame")
                .write_all(&[0x10, 0x20, 0x30])
                .expect("grow frame");
        }
    });

    let inventory = wait_for_stable_hlae_take(
        &managed_root,
        &take_directory,
        HlaeTakeExpectation {
            width: 10,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy {
            poll_interval: Duration::from_millis(5),
            required_unchanged_polls: 3,
            // The full HLAE test filter runs many filesystem-heavy tests in
            // parallel on Windows. Keep this comfortably above the 30 ms
            // synthetic write while preserving the bounded wait contract.
            timeout: Duration::from_secs(2),
        },
        &ProcessCancellation::default(),
    )
    .await
    .expect("completed HLAE take becomes stable");
    writer.await.expect("frame writer");

    assert_eq!(
        inventory.frames,
        vec![dunce::canonicalize(frame).expect("canonical test frame")]
    );
}

#[tokio::test]
async fn take_stability_times_out_while_a_take_never_stops_growing() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    let frame = take_directory.join("00000.tga");
    std::fs::write(&frame, b"still being flushed").expect("growing artifact");
    let growing_frame = frame.clone();
    let writer = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(2)).await;
            std::fs::OpenOptions::new()
                .append(true)
                .open(&growing_frame)
                .expect("open growing frame")
                .write_all(&[0])
                .expect("grow frame");
        }
    });

    let error = wait_for_stable_hlae_take(
        &managed_root,
        &take_directory,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy {
            poll_interval: Duration::from_millis(5),
            required_unchanged_polls: 3,
            timeout: Duration::from_millis(80),
        },
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("continuously growing take must time out");
    writer.abort();
    let _ = writer.await;

    assert!(matches!(error, HlaeTakeStabilityError::TimedOut { .. }));
}

#[tokio::test]
async fn take_stability_stops_promptly_when_cancelled() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    write_test_tga(&take_directory.join("00000.tga"), 1, 1);
    let cancellation = ProcessCancellation::default();
    let cancellation_trigger = cancellation.clone();
    let trigger = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancellation_trigger.cancel();
    });

    let error = wait_for_stable_hlae_take(
        &managed_root,
        &take_directory,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy {
            poll_interval: Duration::from_millis(10),
            required_unchanged_polls: 20,
            timeout: Duration::from_millis(500),
        },
        &cancellation,
    )
    .await
    .expect_err("cancelled stabilization must stop");
    trigger.await.expect("cancellation trigger");

    assert!(matches!(error, HlaeTakeStabilityError::Cancelled));
}

#[tokio::test]
async fn take_stability_rejects_a_stable_malformed_frame() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(&take_directory).expect("managed take directory");
    std::fs::write(take_directory.join("00000.tga"), b"truncated").expect("malformed stable frame");

    let error = wait_for_stable_hlae_take(
        &managed_root,
        &take_directory,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy {
            poll_interval: Duration::from_millis(2),
            required_unchanged_polls: 2,
            timeout: Duration::from_millis(500),
        },
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("stable malformed take must fail exact inspection");

    assert!(matches!(error, HlaeTakeStabilityError::Capture(_)));
    assert!(
        error.to_string().contains("failed to fill whole buffer"),
        "unexpected malformed-frame error: {error}"
    );
}

#[tokio::test]
async fn take_stability_rejects_a_take_outside_the_managed_root() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let outside_take = directory.path().join("outside").join("take0000");
    std::fs::create_dir_all(&managed_root).expect("managed root");
    std::fs::create_dir_all(&outside_take).expect("outside take");
    write_test_tga(&outside_take.join("00000.tga"), 1, 1);

    let error = wait_for_stable_hlae_take(
        &managed_root,
        &outside_take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy::default(),
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("outside take must fail before polling");

    assert!(matches!(error, HlaeTakeStabilityError::Capture(_)));
    assert!(error.to_string().contains("strict descendant"));
}

#[tokio::test]
async fn take_stability_rejects_a_linked_take_even_when_its_target_is_managed() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let real_take = managed_root.join("real-take");
    let linked_take = managed_root.join("take0000");
    std::fs::create_dir_all(&real_take).expect("real managed take");
    write_test_tga(&real_take.join("00000.tga"), 1, 1);
    create_directory_link(&real_take, &linked_take);

    let error = wait_for_stable_hlae_take(
        &managed_root,
        &linked_take,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy::default(),
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("linked take must fail before polling");

    assert!(matches!(error, HlaeTakeStabilityError::Capture(_)));
    assert!(error.to_string().contains("regular non-link directory"));
}

#[tokio::test]
async fn take_stability_accepts_exr_only_in_the_depth_stream() {
    let root = tempfile::tempdir().unwrap();
    let take = root.path().join("take0000");
    std::fs::create_dir_all(take.join("screen")).unwrap();
    std::fs::create_dir_all(take.join("vibeDepth")).unwrap();
    write_test_tga(&take.join("screen/00000.tga"), 128, 128);
    let depth = take.join("vibeDepth/00000.exr");
    std::fs::write(&depth, depth::depth_frame(128, 128, false)).unwrap();
    let expectation = HlaeTakeExpectation {
        width: 128,
        height: 128,
        require_audio: false,
        maximum_frames: 1,
    };
    let policy = HlaeTakeStabilityPolicy {
        poll_interval: Duration::from_millis(2),
        required_unchanged_polls: 2,
        timeout: Duration::from_secs(1),
    };
    let cancellation = ProcessCancellation::default();
    let wait = || wait_for_stable_hlae_take(root.path(), &take, expectation, policy, &cancellation);
    let inventory = wait().await.unwrap();
    assert_eq!(inventory.frames, inventory.passes["screen"].frames);
    assert_eq!(
        inventory.passes["vibeDepth"].frames,
        [dunce::canonicalize(&depth).unwrap()]
    );

    for name in ["00000.exr", "screen/00000.exr", "vibeDepth/000000.exr"] {
        let path = take.join(name);
        std::fs::copy(&depth, &path).unwrap();
        let error = wait().await.unwrap_err();
        assert!(
            error.to_string().contains(name.rsplit('/').next().unwrap()),
            "{error}"
        );
        std::fs::remove_file(path).unwrap();
    }
}

#[tokio::test]
async fn take_stability_accepts_named_streams_and_rejects_unexpected_direct_entries() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed");
    let take_directory = managed_root.join("take0000");
    std::fs::create_dir_all(take_directory.join("screen")).expect("screen stream");
    std::fs::create_dir_all(take_directory.join("vibeWorld")).expect("world stream");
    write_test_tga(&take_directory.join("screen/00000.tga"), 1, 1);
    write_test_tga(&take_directory.join("vibeWorld/00000.tga"), 1, 1);

    let inventory = wait_for_stable_hlae_take(
        &managed_root,
        &take_directory,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy {
            poll_interval: Duration::from_millis(2),
            required_unchanged_polls: 2,
            timeout: Duration::from_secs(1),
        },
        &ProcessCancellation::default(),
    )
    .await
    .expect("named HLAE streams are part of the take contract");
    assert_eq!(inventory.frames.len(), 1);
    assert_eq!(inventory.passes.len(), 2);

    std::fs::remove_dir_all(take_directory.join("vibeWorld")).expect("remove layer directory");
    std::fs::write(take_directory.join("capture.log"), b"unexpected")
        .expect("unexpected direct artifact");
    let error = wait_for_stable_hlae_take(
        &managed_root,
        &take_directory,
        HlaeTakeExpectation {
            width: 1,
            height: 1,
            require_audio: false,
            maximum_frames: 60,
        },
        HlaeTakeStabilityPolicy::default(),
        &ProcessCancellation::default(),
    )
    .await
    .expect_err("unexpected direct artifact is outside the screen-only contract");
    assert!(error.to_string().contains("unexpected take artifact"));
}

#[test]
fn adapter_checks_only_the_managed_release_location() {
    let managed_root = Path::new("missing/managed-hlae");
    let discovery = vibe_cs_hlae::discover_managed_hlae(managed_root);
    assert!(discovery.installation.is_none());
    assert_eq!(
        discovery.checked_locations,
        vec![vibe_cs_hlae::managed_hlae_release_directory(managed_root).join("HLAE.exe")]
    );
}
