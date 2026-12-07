use std::{fs, fs::OpenOptions, path::Path};

use tempfile::tempdir;

use super::super::*;
use super::{single_entry_tree, wrap_tree};
use crate::test_support::{TestEntry, TestLocation, build_vpk, write_vpk};

#[test]
fn rejects_crc_mismatch_and_truncated_external_archive() {
    let directory = tempdir().expect("create temp directory");
    let vpk_path = directory.path().join("pak01_dir.vpk");
    write_vpk(
        &vpk_path,
        &[TestEntry::new(
            "resource/overviews/de_safe.txt",
            b"",
            b"content",
            TestLocation::External(0),
        )],
    );
    let chunk = directory.path().join("pak01_000.vpk");
    fs::write(&chunk, b"xxxxxxx").expect("corrupt chunk");
    let archive = VpkArchive::open(&vpk_path).expect("open VPK");
    assert!(matches!(
        archive.read("resource/overviews/de_safe.txt"),
        Err(SourceAssetError::CrcMismatch { .. })
    ));

    OpenOptions::new()
        .write(true)
        .open(&chunk)
        .expect("open chunk")
        .set_len(2)
        .expect("truncate chunk");
    assert!(matches!(
        archive.read("resource/overviews/de_safe.txt"),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

#[test]
fn reads_entries_from_many_threads_through_the_held_files() {
    let directory = tempdir().expect("create temp directory");
    let vpk_path = directory.path().join("pak01_dir.vpk");
    let contents = (0..48_usize)
        .map(|index| {
            let body = (0..1_000 + index * 37)
                .map(|byte| u8::try_from((byte * 7 + index) % 251).expect("below 251"))
                .collect::<Vec<_>>();
            let location = match index % 3 {
                0 => TestLocation::Inline,
                1 => TestLocation::External(0),
                _ => TestLocation::External(1),
            };
            (format!("data/entry_{index}.bin"), body, location)
        })
        .collect::<Vec<_>>();
    let entries = contents
        .iter()
        .enumerate()
        .map(|(index, (path, body, location))| {
            // Every other entry starts in the tree.
            let split = if index % 2 == 0 { 0 } else { 16 };
            TestEntry::new(path, &body[..split], &body[split..], *location)
        })
        .collect::<Vec<_>>();
    write_vpk(&vpk_path, &entries);

    let archive = VpkArchive::open(&vpk_path).expect("open VPK");
    std::thread::scope(|scope| {
        for thread in 0..8 {
            let (archive, contents) = (&archive, &contents);
            scope.spawn(move || {
                // Each thread starts elsewhere, so that first reads of an
                // archive meet.
                for (path, body, _) in contents.iter().cycle().skip(thread * 5).take(144) {
                    assert_eq!(&archive.read(path).expect("read entry"), body, "{path}");
                }
            });
        }
    });
}

#[test]
fn checks_every_read_of_an_archive_it_holds_open() {
    let directory = tempdir().expect("create temp directory");
    let vpk_path = directory.path().join("pak01_dir.vpk");
    write_vpk(
        &vpk_path,
        &[
            TestEntry::new(
                "data/inline.txt",
                b"",
                b"inline bytes",
                TestLocation::Inline,
            ),
            TestEntry::new(
                "data/external.txt",
                b"",
                b"external bytes",
                TestLocation::External(0),
            ),
        ],
    );
    let archive = VpkArchive::open(&vpk_path).expect("open VPK");
    assert_eq!(
        archive.read("data/inline.txt").expect("inline"),
        b"inline bytes"
    );
    assert_eq!(
        archive.read("data/external.txt").expect("external"),
        b"external bytes"
    );

    // Both files are open now; what happens to them on disk still shows.
    let chunk = directory.path().join("pak01_000.vpk");
    fs::write(&chunk, b"EXTERNAL BYTES").expect("damage chunk");
    assert!(matches!(
        archive.read("data/external.txt"),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
    let shrink = |path: &Path, by: u64| {
        let file = OpenOptions::new().write(true).open(path).expect("open");
        let length = file.metadata().expect("metadata").len();
        file.set_len(length - by).expect("truncate");
    };
    shrink(&chunk, 1);
    assert!(matches!(
        archive.read("data/external.txt"),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
    shrink(&vpk_path, 1);
    assert!(matches!(
        archive.read("data/inline.txt"),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

#[test]
fn rejects_traversal_invalid_terminator_and_inline_overflow() {
    let directory = tempdir().expect("create temp directory");
    let vpk_path = directory.path().join("pak01_dir.vpk");

    let traversal_tree = single_entry_tree("txt", "../outside", "map", 0, 0, 0xffff);
    fs::write(&vpk_path, wrap_tree(&traversal_tree, &[])).expect("write traversal VPK");
    assert!(matches!(
        VpkArchive::open(&vpk_path),
        Err(SourceAssetError::UnsafeVirtualPath { .. })
    ));

    let bad_terminator = single_entry_tree("txt", "resource", "map", 0, 0, 0);
    fs::write(&vpk_path, wrap_tree(&bad_terminator, &[])).expect("write bad VPK");
    assert!(matches!(
        VpkArchive::open(&vpk_path),
        Err(SourceAssetError::InvalidDirectoryTree { .. })
    ));

    let overflow = single_entry_tree("txt", "resource", "map", 0, 1, 0xffff);
    fs::write(&vpk_path, wrap_tree(&overflow, &[])).expect("write overflow VPK");
    assert!(matches!(
        VpkArchive::open(&vpk_path),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

#[test]
fn enforces_tree_entry_path_and_archive_index_limits() {
    let directory = tempdir().expect("create temp directory");
    let vpk_path = directory.path().join("pak01_dir.vpk");
    let built = build_vpk(&[TestEntry::new(
        "resource/overviews/de_safe.txt",
        b"",
        b"content",
        TestLocation::External(7),
    )]);
    fs::write(&vpk_path, &built.directory).expect("write VPK");

    let limits = VpkLimits {
        max_tree_size: u64::MAX,
        max_trailing_data: 0,
        max_entries: 0,
        max_path_length: 1_024,
        max_entry_size: u64::MAX,
        max_archive_index: 7,
    };
    assert!(matches!(
        VpkArchive::open_with_limits(&vpk_path, limits),
        Err(SourceAssetError::LimitExceeded {
            kind: "VPK entry count",
            ..
        })
    ));

    let limits = VpkLimits {
        max_entries: 1,
        max_archive_index: 6,
        ..limits
    };
    assert!(matches!(
        VpkArchive::open_with_limits(&vpk_path, limits),
        Err(SourceAssetError::ArchiveIndexLimit { index: 7, limit: 6 })
    ));

    let limits = VpkLimits {
        max_path_length: 8,
        max_archive_index: 7,
        ..limits
    };
    assert!(matches!(
        VpkArchive::open_with_limits(&vpk_path, limits),
        Err(SourceAssetError::LimitExceeded { .. })
    ));

    let tree_size = u64::from(read_header_u32(
        built.directory[..VPK_V2_HEADER_LENGTH]
            .try_into()
            .expect("header"),
        8,
    ));
    let limits = VpkLimits {
        max_tree_size: tree_size - 1,
        max_path_length: 1_024,
        ..limits
    };
    assert!(matches!(
        VpkArchive::open_with_limits(&vpk_path, limits),
        Err(SourceAssetError::LimitExceeded {
            kind: "VPK directory tree",
            ..
        })
    ));
}

#[test]
fn bounds_trailing_data_and_requires_full_tree_consumption() {
    let directory = tempdir().expect("create temp directory");
    let vpk_path = directory.path().join("pak01_dir.vpk");
    let built = build_vpk(&[]);
    let mut trailing_file = built.directory.clone();
    trailing_file.push(0xaa);
    fs::write(&vpk_path, trailing_file).expect("write trailing file");
    VpkArchive::open_with_limits(
        &vpk_path,
        VpkLimits {
            max_trailing_data: 1,
            ..VpkLimits::default()
        },
    )
    .expect("accept bounded Source 2 trailer");
    assert!(matches!(
        VpkArchive::open_with_limits(
            &vpk_path,
            VpkLimits {
                max_trailing_data: 0,
                ..VpkLimits::default()
            }
        ),
        Err(SourceAssetError::LimitExceeded {
            kind: "VPK trailing data",
            ..
        })
    ));

    let extra_tree = vec![0, 0xaa];
    fs::write(&vpk_path, wrap_tree(&extra_tree, &[])).expect("write extra tree bytes");
    assert!(matches!(
        VpkArchive::open(&vpk_path),
        Err(SourceAssetError::InvalidDirectoryTree { .. })
    ));
}
