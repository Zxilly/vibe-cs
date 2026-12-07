use std::{
    fs,
    io::{Cursor, Write as _},
};

use sha2::{Digest as _, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

use super::{
    ManagedHlaeRelease, archive::verify_release_directory, install_managed_hlae_archive,
    install_release_archive, managed_hlae_release_directory,
};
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

#[test]
fn verified_portable_archive_is_published_as_an_immutable_managed_release() {
    let root = tempfile::tempdir().unwrap();
    let bytes = archive(&[
        ("HLAE.exe", b"hlae"),
        ("x64/AfxHookSource2.dll", b"hook"),
        ("LICENSES/notice.txt", b"notice"),
    ]);

    let installed = install_release_archive(&bytes, root.path(), &fixture_release(&bytes)).unwrap();

    assert_eq!(installed.source, HlaeDiscoverySource::Managed);
    assert_eq!(installed.root, root.path().join("v-test"));
    assert_eq!(fs::read(&installed.source2_hook).unwrap(), b"hook");
    assert!(verify_release_directory(&installed.root, &fixture_release(&bytes)).is_ok());
    fs::write(&installed.source2_hook, b"evil").unwrap();
    assert!(verify_release_directory(&installed.root, &fixture_release(&bytes)).is_err());
    assert!(install_release_archive(&bytes, root.path(), &fixture_release(&bytes)).is_err());
}

#[test]
fn rejects_archive_integrity_mismatch_before_creating_a_release() {
    let root = tempfile::tempdir().unwrap();
    let bytes = archive(&[("HLAE.exe", b"hlae"), ("x64/AfxHookSource2.dll", b"hook")]);
    let mut release = fixture_release(&bytes);
    release.archive_sha256 = "0".repeat(64);

    assert!(install_release_archive(&bytes, root.path(), &release).is_err());
    assert!(!root.path().join("v-test").exists());
}

#[test]
fn rejects_traversal_and_windows_alias_paths() {
    for unsafe_name in ["../outside.txt", "nested\\outside.txt", "file:stream"] {
        let bytes = archive(&[
            ("HLAE.exe", b"hlae"),
            ("x64/AfxHookSource2.dll", b"hook"),
            (unsafe_name, b"unsafe"),
        ]);
        let root = tempfile::tempdir().unwrap();

        assert!(install_release_archive(&bytes, root.path(), &fixture_release(&bytes)).is_err());
    }
}

#[test]
#[ignore = "requires the independently downloaded official HLAE release archive"]
fn installs_the_reviewed_official_portable_release() {
    let archive_path = std::env::var_os("VIBE_CS_HLAE_ARCHIVE")
        .expect("VIBE_CS_HLAE_ARCHIVE must point to the reviewed release ZIP");
    let bytes = fs::read(archive_path).unwrap();
    let root = tempfile::tempdir().unwrap();

    let installed = install_managed_hlae_archive(&bytes, root.path()).unwrap();

    assert_eq!(installed.source, HlaeDiscoverySource::Managed);
    assert_eq!(installed.root, managed_hlae_release_directory(root.path()));
    assert!(installed.executable.is_file());
    assert!(installed.source2_hook.is_file());
    let discovered = crate::discover_managed_hlae(root.path());
    assert_eq!(discovered.installation, Some(installed));
}
