mod validation;

use std::fs;

use tempfile::tempdir;

use super::*;
use crate::test_support::{TestEntry, TestLocation, build_vpk, write_vpk};

#[test]
fn reads_empty_inline_entries_with_unused_sentinel_offsets() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("pak01_dir.vpk");
    let tree = single_entry_tree("cfg", "panorama", "window_keybinds", u32::MAX, 0, u16::MAX);
    fs::write(&path, wrap_tree(&tree, &[])).unwrap();
    let archive = VpkArchive::open(&path).unwrap();
    assert_eq!(
        archive.read("panorama/window_keybinds.cfg").unwrap().len(),
        0
    );
    // The same offset must still be rejected when bytes would be read.
    let tree = single_entry_tree("cfg", "panorama", "window_keybinds", u32::MAX, 1, u16::MAX);
    fs::write(&path, wrap_tree(&tree, &[])).unwrap();
    assert!(matches!(
        VpkArchive::open(&path),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

#[test]
fn reads_standalone_map_package_with_preload_and_crc() {
    let directory = tempdir().expect("create temp directory");
    let path = directory.path().join("de_safe.vpk");
    let resource = "maps/de_safe/world_physics.vphys_c";
    let built = build_vpk(&[TestEntry::new(
        resource,
        b"header",
        b"physics",
        TestLocation::Inline,
    )]);
    fs::write(&path, built.directory).expect("write standalone package");
    let archive = VpkArchive::open(&path).expect("open standalone map");
    assert_eq!(
        archive.read(resource).expect("read physics"),
        b"headerphysics"
    );
    assert_eq!(
        archive.entry(resource).unwrap().unwrap().archive(),
        VpkArchiveLocation::Inline
    );
}

#[test]
fn reads_inline_and_external_entries_with_preload_and_crc() {
    let directory = tempdir().expect("create temp directory");
    let vpk_path = directory.path().join("pak01_dir.vpk");
    write_vpk(
        &vpk_path,
        &[
            TestEntry::new(
                "resource/overviews/de_safe.txt",
                b"pre",
                b"load",
                TestLocation::Inline,
            ),
            TestEntry::new(
                "resource/overviews/de_safe_radar.dds",
                b"DDS ",
                b"pixels",
                TestLocation::External(0),
            ),
        ],
    );

    let archive = VpkArchive::open(&vpk_path).expect("open VPK");
    assert_eq!(archive.len(), 2);
    assert_eq!(
        archive
            .entry("RESOURCE/OVERVIEWS/DE_SAFE.TXT")
            .expect("validate path")
            .expect("entry exists")
            .archive(),
        VpkArchiveLocation::Inline
    );
    assert_eq!(
        archive
            .read("resource/overviews/de_safe.txt")
            .expect("read inline entry"),
        b"preload"
    );
    assert_eq!(
        archive
            .read("resource/overviews/de_safe_radar.dds")
            .expect("read archive entry"),
        b"DDS pixels"
    );
    let external = archive
        .entry("resource/overviews/de_safe_radar.dds")
        .unwrap()
        .unwrap();
    assert_eq!(archive.read_range(external, 2..7).unwrap(), b"S pix");
    assert_eq!(archive.read_range(external, 4..10).unwrap(), b"pixels");
    assert!(matches!(
        archive.read_range(external, 6..11),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

#[test]
fn opens_a_package_stored_inside_another() {
    let inner = |location| {
        build_vpk(&[TestEntry::new(
            "maps/sky/world.vwrld_c",
            b"",
            b"world bytes",
            location,
        )])
        .directory
    };
    let whole = inner(TestLocation::Inline);
    let split = inner(TestLocation::External(0));
    let directory = tempdir().expect("create temp directory");
    let path = directory.path().join("de_x_dir.vpk");
    write_vpk(
        &path,
        &[
            TestEntry::new("maps/sky.vpk", b"", &whole, TestLocation::External(0)),
            TestEntry::new("maps/near.vpk", b"", &whole, TestLocation::Inline),
            TestEntry::new("maps/split.vpk", b"", &split, TestLocation::Inline),
            TestEntry::new(
                "maps/front.vpk",
                &whole[..4],
                &whole[4..],
                TestLocation::Inline,
            ),
            TestEntry::new("maps/text.vpk", b"", &[b'x'; 64], TestLocation::Inline),
        ],
    );
    let outer = VpkArchive::open(&path).expect("open outer");
    for name in ["maps/sky.vpk", "maps/near.vpk"] {
        let nested = outer.open_nested(name).expect("nested").expect("present");
        assert_eq!(
            nested.read("maps/sky/world.vwrld_c").expect("entry"),
            b"world bytes",
            "{name}"
        );
    }
    assert!(
        outer
            .open_nested("maps/none.vpk")
            .expect("absent")
            .is_none()
    );
    assert!(matches!(
        outer.open_nested("maps/split.vpk"),
        Err(SourceAssetError::InvalidDirectoryTree { .. })
    ));
    assert!(matches!(
        outer.open_nested("maps/front.vpk"),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
    assert!(matches!(
        outer.open_nested("maps/text.vpk"),
        Err(SourceAssetError::InvalidVpkSignature { .. })
    ));
}

#[test]
fn refuses_a_nested_package_whose_bytes_are_damaged() {
    // Larger than one read of the check.
    let body = vec![7; 3 << 20];
    let mut inner = build_vpk(&[TestEntry::new(
        "maps/sky/world.vwrld_c",
        b"",
        &body,
        TestLocation::Inline,
    )])
    .directory;
    let directory = tempdir().expect("create temp directory");
    let path = directory.path().join("de_x_dir.vpk");
    write_vpk(
        &path,
        &[TestEntry::new(
            "maps/sky.vpk",
            b"",
            &inner,
            TestLocation::External(0),
        )],
    );
    let outer = VpkArchive::open(&path).expect("open outer");
    assert!(outer.open_nested("maps/sky.vpk").expect("intact").is_some());

    // One byte of the inner tree rots: what it named would read as absent.
    let at = inner
        .windows(5)
        .position(|window| window == b"world")
        .expect("the entry's name");
    inner[at] = b'x';
    fs::write(directory.path().join("de_x_000.vpk"), &inner).expect("damage");
    assert!(matches!(
        outer.open_nested("maps/sky.vpk"),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
}

pub(super) fn single_entry_tree(
    extension: &str,
    directory: &str,
    filename: &str,
    offset: u32,
    length: u32,
    terminator: u16,
) -> Vec<u8> {
    let mut tree = Vec::new();
    push_cstring(&mut tree, extension);
    push_cstring(&mut tree, directory);
    push_cstring(&mut tree, filename);
    tree.extend_from_slice(&crc32fast::hash(&[]).to_le_bytes());
    tree.extend_from_slice(&0_u16.to_le_bytes());
    tree.extend_from_slice(&VPK_INLINE_ARCHIVE_INDEX.to_le_bytes());
    tree.extend_from_slice(&offset.to_le_bytes());
    tree.extend_from_slice(&length.to_le_bytes());
    tree.extend_from_slice(&terminator.to_le_bytes());
    tree.extend_from_slice(&[0, 0, 0]);
    tree
}

pub(super) fn wrap_tree(tree: &[u8], inline: &[u8]) -> Vec<u8> {
    let mut vpk = Vec::new();
    vpk.extend_from_slice(&VPK_SIGNATURE.to_le_bytes());
    vpk.extend_from_slice(&VPK_VERSION_2.to_le_bytes());
    vpk.extend_from_slice(
        &u32::try_from(tree.len())
            .expect("tree length fits")
            .to_le_bytes(),
    );
    vpk.extend_from_slice(
        &u32::try_from(inline.len())
            .expect("inline length fits")
            .to_le_bytes(),
    );
    vpk.extend_from_slice(&[0; 12]);
    vpk.extend_from_slice(tree);
    vpk.extend_from_slice(inline);
    vpk
}

fn push_cstring(bytes: &mut Vec<u8>, value: &str) {
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
}
