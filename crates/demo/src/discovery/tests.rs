use std::{fs, io::Write};

use super::*;

#[test]
fn recursive_discovery_is_sorted_and_ignores_symlinks() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("nested")).unwrap();
    fs::write(root.path().join("z.dem"), b"").unwrap();
    fs::write(root.path().join("nested/a.DEM"), b"").unwrap();
    fs::write(root.path().join("nested/no.txt"), b"").unwrap();

    let report = discover_demos(root.path(), DiscoveryOptions::default()).unwrap();
    assert_eq!(report.demos.len(), 2);
    assert!(report.demos[0].ends_with("a.DEM"));
    assert!(report.demos[1].ends_with("z.dem"));
}

#[test]
fn non_recursive_discovery_stays_at_root() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("nested")).unwrap();
    fs::write(root.path().join("root.dem"), b"").unwrap();
    fs::write(root.path().join("nested/hidden.dem"), b"").unwrap();
    let report = discover_demos(
        root.path(),
        DiscoveryOptions {
            recursive: false,
            ..DiscoveryOptions::default()
        },
    )
    .unwrap();
    assert_eq!(report.demos.len(), 1);
}

#[test]
fn archive_path_rejects_zip_slip_and_windows_paths() {
    for unsafe_name in [
        "../escape.dem",
        "/root.dem",
        "C:\\escape.dem",
        "folder\\bad.dem",
    ] {
        assert!(matches!(
            validate_archive_entry_path(unsafe_name),
            Err(DemoError::UnsafeArchivePath(_))
        ));
    }
    assert_eq!(
        validate_archive_entry_path("matches/good.dem").unwrap(),
        PathBuf::from("matches/good.dem")
    );
}

#[test]
fn zip_inspection_reports_safe_demo_entries() {
    let file = tempfile::Builder::new().suffix(".zip").tempfile().unwrap();
    {
        let mut writer = zip::ZipWriter::new(file.reopen().unwrap());
        writer
            .start_file("nested/match.dem", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"demo").unwrap();
        writer
            .start_file("notes.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"notes").unwrap();
        writer.finish().unwrap();
    }
    let entries = inspect_demo_zip(file.path(), ArchiveLimits::default()).unwrap();
    assert_eq!(entries, [PathBuf::from("nested/match.dem")]);
}

#[test]
fn extraction_validates_and_atomically_publishes_demo_files() {
    let root = tempfile::tempdir().unwrap();
    let archive_path = root.path().join("matches.zip");
    {
        let file = File::create(&archive_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("nested/match.dem", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"PBDEMS2\0abcdefgh").unwrap();
        writer
            .start_file("notes.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"ignored").unwrap();
        writer.finish().unwrap();
    }

    let destination = root.path().join("published");
    let report = extract_demo_zip_atomic(
        &archive_path,
        &destination,
        ArchiveLimits::default(),
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .unwrap();
    assert_eq!(report.demos.len(), 1);
    assert_eq!(report.demos[0].size, 16);
    assert!(destination.join("nested/match.dem").is_file());
    assert!(!destination.join("notes.txt").exists());
}

#[test]
fn invalid_demo_rolls_back_the_entire_archive_destination() {
    let root = tempfile::tempdir().unwrap();
    let archive_path = root.path().join("invalid.zip");
    {
        let file = File::create(&archive_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, bytes) in [
            ("valid.dem", b"PBDEMS2\0abcdefgh".as_slice()),
            ("invalid.dem", b"NOTADEMOabcdefgh".as_slice()),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    let destination = root.path().join("must-not-exist");
    assert!(
        extract_demo_zip_atomic(
            &archive_path,
            &destination,
            ArchiveLimits::default(),
            ValidationLimits::default(),
            &ParseCancellation::default(),
        )
        .is_err()
    );
    assert!(!destination.exists());
    assert!(fs::read_dir(root.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".staging")
    }));
}

#[test]
fn duplicate_case_folded_paths_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let archive_path = root.path().join("duplicate.zip");
    {
        let file = File::create(&archive_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for name in ["Match.dem", "match.DEM"] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"PBDEMS2\0abcdefgh").unwrap();
        }
        writer.finish().unwrap();
    }
    assert!(matches!(
        inspect_demo_zip(&archive_path, ArchiveLimits::default()),
        Err(DemoError::DuplicateArchivePath(_))
    ));
}

#[test]
fn portable_archive_paths_reject_aliases_and_device_names() {
    for unsafe_name in [
        "folder//match.dem",
        "folder/./match.dem",
        "folder/name:stream.dem",
        "NUL.dem",
        "trailing./match.dem",
    ] {
        assert!(matches!(
            validate_archive_entry_path(unsafe_name),
            Err(DemoError::UnsafeArchivePath(_))
        ));
    }
}

#[test]
fn archive_limits_cover_demo_count_expansion_and_compression_ratio() {
    let root = tempfile::tempdir().unwrap();
    let two_demos = root.path().join("two.zip");
    {
        let mut writer = zip::ZipWriter::new(File::create(&two_demos).unwrap());
        for (name, content) in [
            ("one.dem", b"PBDEMS2\0one-demo".as_slice()),
            ("two.dem", b"PBDEMS2\0two-demo".as_slice()),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap();
    }
    assert!(matches!(
        inspect_demo_zip(
            &two_demos,
            ArchiveLimits {
                maximum_demo_files: 1,
                ..ArchiveLimits::default()
            }
        ),
        Err(DemoError::ArchiveDemoLimit(1))
    ));
    assert!(matches!(
        inspect_demo_zip(
            &two_demos,
            ArchiveLimits {
                maximum_expanded_bytes: 15,
                ..ArchiveLimits::default()
            }
        ),
        Err(DemoError::ArchiveSizeLimit(15))
    ));

    let compressed = root.path().join("compressed.zip");
    {
        let mut writer = zip::ZipWriter::new(File::create(&compressed).unwrap());
        writer
            .start_file(
                "large.dem",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        let mut content = vec![0_u8; 1024 * 1024];
        content[..8].copy_from_slice(b"PBDEMS2\0");
        writer.write_all(&content).unwrap();
        writer.finish().unwrap();
    }
    assert!(matches!(
        inspect_demo_zip(
            &compressed,
            ArchiveLimits {
                maximum_compression_ratio: 2,
                ..ArchiveLimits::default()
            }
        ),
        Err(DemoError::ArchiveCompressionRatio(_))
    ));
}

#[test]
fn archive_symlink_entries_are_rejected_even_when_named_as_demos() {
    let file = tempfile::Builder::new().suffix(".zip").tempfile().unwrap();
    {
        let mut writer = zip::ZipWriter::new(file.reopen().unwrap());
        writer
            .add_symlink(
                "linked.dem",
                "outside.dem",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.finish().unwrap();
    }
    assert!(matches!(
        inspect_demo_zip(file.path(), ArchiveLimits::default()),
        Err(DemoError::UnsafeArchiveFileType(_))
    ));
}
