use std::sync::Arc;

use vibe_cs_domain::DomainError;

use super::super::RECORDED_CLIP_DIRECTORY;
use super::super::backend::HlaeRecordingBackend;
use super::support::{FakeLaunchEnvironment, FakeSessionRunner, fixture};

#[cfg(unix)]
#[tokio::test]
async fn managed_recordings_root_symlink_is_rejected_before_use() {
    use std::os::unix::fs::symlink;

    let (directory, _item) = fixture();
    let external = tempfile::tempdir().expect("external recordings directory");
    symlink(
        external.path(),
        directory.path().join(RECORDED_CLIP_DIRECTORY),
    )
    .expect("recordings symlink fixture");
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );

    let error = backend
        .ensure_managed_roots()
        .await
        .expect_err("managed root symlinks must fail closed");

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("non-link"));
}

#[cfg(unix)]
#[tokio::test]
async fn recording_data_root_symlink_is_rejected_before_use() {
    use std::os::unix::fs::symlink;

    let parent = tempfile::tempdir().expect("data root parent");
    let external = tempfile::tempdir().expect("external data directory");
    let linked_data = parent.path().join("linked-data");
    symlink(external.path(), &linked_data).expect("data root symlink fixture");
    let backend = HlaeRecordingBackend::with_dependencies(
        linked_data,
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: parent.path().to_path_buf(),
        }),
    );

    let error = backend
        .ensure_managed_roots()
        .await
        .expect_err("data root symlinks must fail closed");

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("non-link"));
}

#[cfg(windows)]
#[tokio::test]
async fn managed_child_root_junctions_are_rejected_before_use() {
    use super::super::{MANAGED_HLAE_JOB_DIRECTORY, MANAGED_HLAE_LEASE_DIRECTORY};

    for child_name in [
        MANAGED_HLAE_JOB_DIRECTORY,
        MANAGED_HLAE_LEASE_DIRECTORY,
        RECORDED_CLIP_DIRECTORY,
    ] {
        let (directory, _item) = fixture();
        let external = tempfile::tempdir().expect("external managed directory");
        let sentinel = external.path().join("sentinel.txt");
        std::fs::write(&sentinel, b"external").expect("external sentinel");
        let junction = directory.path().join(child_name);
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
            // Some locked-down Windows runners prohibit creating junctions.
            // Production validation still checks FILE_ATTRIBUTE_REPARSE_POINT.
            return;
        }
        let backend = HlaeRecordingBackend::with_dependencies(
            directory.path().to_path_buf(),
            Arc::new(FakeSessionRunner::default()),
            Arc::new(FakeLaunchEnvironment {
                root: directory.path().to_path_buf(),
            }),
        );

        let error = backend
            .ensure_managed_roots()
            .await
            .expect_err("managed root junctions must fail closed");

        assert!(matches!(error, DomainError::Internal(_)));
        assert!(error.to_string().contains("non-link"));
        assert_eq!(
            std::fs::read(&sentinel).expect("external sentinel survives"),
            b"external"
        );
    }
}

#[cfg(windows)]
#[tokio::test]
async fn recording_data_root_junction_is_rejected_before_use() {
    use super::super::{MANAGED_HLAE_JOB_DIRECTORY, MANAGED_HLAE_LEASE_DIRECTORY};

    let parent = tempfile::tempdir().expect("data root parent");
    let external = tempfile::tempdir().expect("external data directory");
    let linked_data = parent.path().join("linked-data");
    let status = std::process::Command::new("cmd")
        .args([
            "/d",
            "/c",
            "mklink",
            "/J",
            &linked_data.to_string_lossy(),
            &external.path().to_string_lossy(),
        ])
        .status()
        .expect("invoke mklink");
    if !status.success() {
        return;
    }
    let backend = HlaeRecordingBackend::with_dependencies(
        linked_data,
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: parent.path().to_path_buf(),
        }),
    );

    let error = backend
        .ensure_managed_roots()
        .await
        .expect_err("data root junctions must fail closed");

    assert!(matches!(error, DomainError::Internal(_)));
    assert!(error.to_string().contains("non-link"));
    assert!(!external.path().join(MANAGED_HLAE_JOB_DIRECTORY).exists());
    assert!(!external.path().join(MANAGED_HLAE_LEASE_DIRECTORY).exists());
    assert!(!external.path().join(RECORDED_CLIP_DIRECTORY).exists());
}

#[cfg(windows)]
#[tokio::test]
async fn cleanup_refuses_a_swapped_recordings_root_and_preserves_the_external_victim() {
    use vibe_cs_domain::AppConfig;

    use crate::RecordingCancellation;

    use super::super::clip_paths::remove_managed_hlae_unpublished_clip;
    use super::support::ignored_progress;

    let (directory, item) = fixture();
    let backend = HlaeRecordingBackend::with_dependencies(
        directory.path().to_path_buf(),
        Arc::new(FakeSessionRunner::default()),
        Arc::new(FakeLaunchEnvironment {
            root: directory.path().to_path_buf(),
        }),
    );
    let clip = backend
        .record_for_test(
            &AppConfig::default(),
            &item,
            &RecordingCancellation::default(),
            &ignored_progress(),
        )
        .await
        .expect("managed clip fixture");
    let recordings = directory.path().join(RECORDED_CLIP_DIRECTORY);
    let displaced = directory.path().join("recordings-displaced");
    std::fs::rename(&recordings, &displaced).expect("displace managed recordings root");
    let external = tempfile::tempdir().expect("external victim directory");
    let victim = external.path().join("fallen-r20.mp4");
    std::fs::write(&victim, b"external-user-file").expect("external victim");
    let status = std::process::Command::new("cmd")
        .args([
            "/d",
            "/c",
            "mklink",
            "/J",
            &recordings.to_string_lossy(),
            &external.path().to_string_lossy(),
        ])
        .status()
        .expect("invoke mklink");
    if !status.success() {
        return;
    }

    let error = remove_managed_hlae_unpublished_clip(&clip)
        .await
        .expect("managed clip cleanup must be claimed")
        .expect_err("swapped managed roots must fail cleanup closed");

    assert!(matches!(error, DomainError::Internal(_)));
    assert_eq!(
        std::fs::read(&victim).expect("external victim survives"),
        b"external-user-file"
    );
    assert!(displaced.join("fallen-r20.mp4").is_file());
}
