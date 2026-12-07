use std::{fs, path::Path};

use super::*;

fn manager(root: &Path) -> BackupManager {
    BackupManager::new(root.join("recovery")).unwrap()
}

#[test]
fn restores_a_file_collection_including_an_originally_absent_file() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first.cfg");
    let second = root.path().join("second.cfg");
    fs::write(&first, b"original").unwrap();
    let replacement = b"managed";
    let manager = manager(root.path());
    manager
        .prepare(&[
            ManagedFile::for_bytes(&first, replacement),
            ManagedFile::for_bytes(&second, replacement),
        ])
        .unwrap();
    fs::write(&first, replacement).unwrap();
    fs::write(&second, replacement).unwrap();

    assert!(matches!(
        manager.status().unwrap(),
        RecoveryStatus::Pending {
            restorable: true,
            ..
        }
    ));
    manager.restore().unwrap();
    assert_eq!(fs::read(first).unwrap(), b"original");
    assert!(!second.exists());
    assert_eq!(manager.status().unwrap(), RecoveryStatus::Clean);
}

#[test]
fn tampered_backup_blocks_all_restore_writes() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first.cfg");
    let second = root.path().join("second.cfg");
    fs::write(&first, b"first-original").unwrap();
    fs::write(&second, b"second-original").unwrap();
    let replacement = b"managed";
    let manager = manager(root.path());
    manager
        .prepare(&[
            ManagedFile::for_bytes(&first, replacement),
            ManagedFile::for_bytes(&second, replacement),
        ])
        .unwrap();
    fs::write(&first, replacement).unwrap();
    fs::write(&second, replacement).unwrap();
    let backup = fs::read_dir(root.path().join("recovery"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "backup")
        })
        .unwrap();
    fs::write(backup, b"tampered").unwrap();

    assert!(matches!(
        manager.status().unwrap(),
        RecoveryStatus::Pending {
            restorable: false,
            ..
        }
    ));
    assert!(matches!(
        manager.restore(),
        Err(PlatformError::BackupIntegrity { .. })
    ));
    assert_eq!(fs::read(first).unwrap(), replacement);
    assert_eq!(fs::read(second).unwrap(), replacement);
}

#[test]
fn third_party_target_edit_blocks_collection_restore() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first.cfg");
    let second = root.path().join("second.cfg");
    fs::write(&first, b"first-original").unwrap();
    fs::write(&second, b"second-original").unwrap();
    let replacement = b"managed";
    let manager = manager(root.path());
    manager
        .prepare(&[
            ManagedFile::for_bytes(&first, replacement),
            ManagedFile::for_bytes(&second, replacement),
        ])
        .unwrap();
    fs::write(&first, replacement).unwrap();
    fs::write(&second, b"external-edit").unwrap();

    assert!(matches!(
        manager.restore(),
        Err(PlatformError::RecoveryConflict { .. })
    ));
    assert_eq!(fs::read(first).unwrap(), replacement);
    assert_eq!(fs::read(second).unwrap(), b"external-edit");
}

#[test]
fn prepare_exposes_crash_recovery_status_before_managed_write() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("config.cfg");
    fs::write(&target, b"original").unwrap();
    let manager = manager(root.path());
    manager
        .prepare(&[ManagedFile::for_bytes(&target, b"managed")])
        .unwrap();

    assert!(matches!(
        manager.status().unwrap(),
        RecoveryStatus::Pending {
            restorable: true,
            files,
            ..
        } if files[0].target_state == TargetState::Original
    ));
    manager.restore().unwrap();
}

#[test]
fn prepare_rejects_control_bearing_target_paths() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("unsafe\nconfig.cfg");
    let manager = manager(root.path());
    assert!(matches!(
        manager.prepare(&[ManagedFile::for_bytes(target, b"managed")]),
        Err(PlatformError::InvalidInput(_))
    ));
    assert_eq!(manager.status().unwrap(), RecoveryStatus::Clean);
}

#[test]
fn prepare_never_overwrites_a_preexisting_backup() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("config.cfg");
    fs::write(&target, b"original").unwrap();
    let manager = manager(root.path());
    let backup = root.path().join("recovery").join(backup_name(0, &target));
    fs::write(&backup, b"do-not-overwrite").unwrap();

    assert!(matches!(
        manager.prepare(&[ManagedFile::for_bytes(&target, b"managed")]),
        Err(PlatformError::BackupIntegrity { .. })
    ));
    assert_eq!(fs::read(backup).unwrap(), b"do-not-overwrite");
    assert_eq!(fs::read(target).unwrap(), b"original");
}
