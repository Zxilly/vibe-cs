use std::{
    fs,
    io::{Cursor, Write as _},
    path::Path,
};

use sha2::{Digest as _, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

use super::{MANAGED_ARCHIVE_FILE, ManagedHlaeRelease, archive::verify_release_directory};
use crate::HlaeDiscoverySource;

fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut bytes);
        for (name, contents) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap();
    }
    bytes.into_inner()
}

fn fixture_release(bytes: &[u8]) -> ManagedHlaeRelease {
    ManagedHlaeRelease {
        version: "v-test".to_owned(),
        archive_url: "https://example.invalid/hlae.zip".to_owned(),
        archive_size: u64::try_from(bytes.len()).unwrap(),
        archive_sha256: hex::encode(Sha256::digest(bytes)),
        signing_fingerprint: "test-only".to_owned(),
    }
}

fn write_bundled_release(directory: &Path, entries: &[(&str, &[u8])], archive_bytes: &[u8]) {
    fs::create_dir_all(directory).unwrap();
    fs::write(directory.join(MANAGED_ARCHIVE_FILE), archive_bytes).unwrap();
    for (name, contents) in entries {
        let target = directory.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(target, contents).unwrap();
    }
}

#[test]
fn bundled_managed_release_verifies_and_detects_tampering() {
    let root = tempfile::tempdir().unwrap();
    let entries: &[(&str, &[u8])] = &[
        ("HLAE.exe", b"hlae"),
        ("x64/AfxHookSource2.dll", b"hook"),
        ("LICENSES/notice.txt", b"notice"),
    ];
    let bytes = archive(entries);
    let release = fixture_release(&bytes);
    let release_dir = root.path().join(&release.version);
    write_bundled_release(&release_dir, entries, &bytes);

    let verified = verify_release_directory(&release_dir, &release).unwrap();
    assert_eq!(verified.source, HlaeDiscoverySource::Managed);
    assert_eq!(verified.root, release_dir);
    assert_eq!(fs::read(&verified.source2_hook).unwrap(), b"hook");

    fs::write(&verified.source2_hook, b"evil").unwrap();
    assert!(verify_release_directory(&release_dir, &release).is_err());
}

#[test]
fn rejects_archive_integrity_mismatch_on_verification() {
    let root = tempfile::tempdir().unwrap();
    let entries: &[(&str, &[u8])] = &[("HLAE.exe", b"hlae"), ("x64/AfxHookSource2.dll", b"hook")];
    let bytes = archive(entries);
    let mut release = fixture_release(&bytes);
    let release_dir = root.path().join(&release.version);
    write_bundled_release(&release_dir, entries, &bytes);
    release.archive_sha256 = "0".repeat(64);

    assert!(verify_release_directory(&release_dir, &release).is_err());
}

#[test]
fn rejects_traversal_and_windows_alias_paths_in_cached_archive() {
    for unsafe_name in ["../outside.txt", "nested\\outside.txt", "file:stream"] {
        let entries: &[(&str, &[u8])] = &[
            ("HLAE.exe", b"hlae"),
            ("x64/AfxHookSource2.dll", b"hook"),
            (unsafe_name, b"unsafe"),
        ];
        let bytes = archive(entries);
        let release = fixture_release(&bytes);
        let root = tempfile::tempdir().unwrap();
        let release_dir = root.path().join(&release.version);
        fs::create_dir_all(&release_dir).unwrap();
        fs::write(release_dir.join(MANAGED_ARCHIVE_FILE), &bytes).unwrap();

        assert!(verify_release_directory(&release_dir, &release).is_err());
    }
}
