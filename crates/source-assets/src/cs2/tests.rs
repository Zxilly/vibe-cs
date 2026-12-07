use std::{
    fs::{self, File},
    io::Cursor,
};

use same_file::Handle;
use tempfile::tempdir;

use super::*;
use crate::{
    SourceAssetError,
    test_support::{TestEntry, TestLocation, write_vpk},
};

#[test]
fn finds_a_skybox_world_loose_or_inside_the_addon() {
    let root = tempdir().expect("temporary install");
    let content = root.path().join("game/csgo");
    fs::create_dir_all(content.join("maps/prefabs/de_x")).expect("directories");
    fs::create_dir_all(root.path().join("game/addon")).expect("directories");
    let map = content.join("maps/de_x.vpk");
    let addon = root.path().join("game/addon/de_x_dir.vpk");
    write_vpk(&content.join("pak01_dir.vpk"), &[]);
    fs::write(&map, b"never opened as a package").expect("map");
    write_vpk(
        &addon,
        &[TestEntry::new(
            "maps/de_x_skybox.vpk",
            b"",
            b"sky",
            TestLocation::Inline,
        )],
    );
    let store = Cs2AssetStore::open(root.path()).expect("store");
    let packages = [addon];
    assert_eq!(
        store.locate_sky(&packages, "de_x_skybox").expect("nested"),
        Some(SkyPackage::Nested {
            package: 0,
            entry: "maps/de_x_skybox.vpk".to_owned(),
        })
    );
    assert_eq!(
        store
            .locate_sky(&packages, "prefabs/de_x/sky")
            .expect("none"),
        None
    );

    // A loose package wins over an entry of the same name.
    let loose = content.join("maps/de_x_skybox.vpk");
    fs::write(&loose, b"sky").expect("loose");
    let found = store.locate_sky(&packages, "de_x_skybox").expect("loose");
    let expected = fs::canonicalize(&loose).expect("canonical");
    assert_eq!(found, Some(SkyPackage::Loose(expected.clone())));
    let sources = MapSceneSources {
        map_name: "de_x".to_owned(),
        packages: packages.to_vec(),
        sky: found,
    };
    assert_eq!(
        sources.files().collect::<Vec<_>>(),
        [packages[0].as_path(), expected.as_path()]
    );
}

#[test]
fn locates_and_extracts_radar_resources_from_a_cs2_installation() {
    let installation = tempdir().expect("create installation root");
    let content_root = installation.path().join("game/csgo");
    fs::create_dir_all(&content_root).expect("create content root");
    write_vpk(
        &content_root.join("pak01_dir.vpk"),
        &[
            TestEntry::new(
                "resource/overviews/de_safe.txt",
                b"\"pos_x\" ",
                b"\"100\"",
                TestLocation::Inline,
            ),
            TestEntry::new(
                "resource/overviews/de_safe_radar.dds",
                b"DDS ",
                b"radar",
                TestLocation::External(1),
            ),
            TestEntry::new(
                "panorama/images/overheadmaps/de_safe_radar.png",
                b"\x89PNG",
                b"panorama",
                TestLocation::Inline,
            ),
            TestEntry::new(
                "panorama/images/overheadmaps/de_safe_radar.vtex_c",
                b"VTEX",
                b"compiled",
                TestLocation::External(1),
            ),
        ],
    );

    let store = Cs2AssetStore::open(installation.path()).expect("open asset store");
    assert_eq!(store.content_root(), content_root.canonicalize().unwrap());
    let location = store
        .locate_radar_overview("DE_SAFE")
        .expect("locate overview");
    assert_eq!(location.map_name, "de_safe");
    assert!(location.has_overview_text());
    assert!(location.has_radar_image());
    assert_eq!(location.resources.len(), 4);
    assert!(
        location
            .resources
            .iter()
            .all(|resource| matches!(resource.origin, RadarResourceOrigin::VpkEntry { .. }))
    );

    let overview = store
        .extract_radar_overview("de_safe")
        .expect("extract overview");
    assert_eq!(
        overview
            .get(RadarResourceKind::OverviewText)
            .expect("overview text")
            .bytes,
        b"\"pos_x\" \"100\""
    );
    assert_eq!(
        overview
            .get(RadarResourceKind::RadarDds)
            .expect("radar DDS")
            .bytes,
        b"DDS radar"
    );
    assert_eq!(
        overview
            .get(RadarResourceKind::PanoramaPng)
            .expect("panorama PNG")
            .bytes,
        b"\x89PNGpanorama"
    );
    assert_eq!(
        overview
            .get(RadarResourceKind::RadarVtex)
            .expect("compiled radar texture")
            .bytes,
        b"VTEXcompiled"
    );
}

/// A store lives as long as the app, and a game update must still be able
/// to replace the package files it has read: Windows refuses to move a
/// file over one that is open. A file nobody else holds opens exclusively.
#[cfg(windows)]
#[test]
fn holds_no_package_file_between_reads() {
    use std::os::windows::fs::OpenOptionsExt;
    let installation = tempdir().expect("create installation root");
    let content_root = installation.path().join("game/csgo");
    fs::create_dir_all(&content_root).expect("create content root");
    write_vpk(
        &content_root.join("pak01_dir.vpk"),
        &[
            TestEntry::new(
                "resource/overviews/de_safe.txt",
                b"",
                b"\"pos_x\" \"100\"",
                TestLocation::Inline,
            ),
            TestEntry::new(
                "resource/overviews/de_safe_radar.dds",
                b"DDS ",
                b"radar",
                TestLocation::External(0),
            ),
        ],
    );
    let files = ["pak01_dir.vpk", "pak01_000.vpk"].map(|name| content_root.join(name));
    let held = || {
        files.iter().map(|file| {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(file)
                .is_err()
        })
    };
    let store = Cs2AssetStore::open(installation.path()).expect("open asset store");
    let overview = store.extract_radar_overview("de_safe").expect("extract");
    assert_eq!(overview.resources.len(), 2);
    assert!(held().all(|held| !held), "the store still holds a file");

    // A package that is still in use does hold them.
    let package = store.package().expect("package");
    package
        .read("resource/overviews/de_safe.txt")
        .expect("inline");
    package
        .read("resource/overviews/de_safe_radar.dds")
        .expect("external");
    assert!(held().all(|held| held));
}

#[test]
fn loose_radar_resources_override_packaged_resources() {
    let installation = tempdir().expect("create installation root");
    let content_root = installation.path().join("game/csgo");
    let overview_root = content_root.join("resource/overviews");
    fs::create_dir_all(&overview_root).expect("create overview root");
    write_vpk(
        &content_root.join("pak01_dir.vpk"),
        &[TestEntry::new(
            "resource/overviews/de_safe.txt",
            b"",
            b"packaged",
            TestLocation::Inline,
        )],
    );
    fs::write(overview_root.join("de_safe.txt"), b"loose").expect("write loose overview");

    let store = Cs2AssetStore::open(installation.path()).expect("open asset store");
    let location = store
        .locate_radar_overview("de_safe")
        .expect("locate overview");
    assert!(matches!(
        location.resources[0].origin,
        RadarResourceOrigin::LooseFile { .. }
    ));
    assert_eq!(
        store
            .extract_radar_overview("de_safe")
            .expect("extract overview")
            .resources[0]
            .bytes,
        b"loose"
    );
}

#[test]
fn rejects_unsafe_map_names_missing_assets_and_oversized_loose_files() {
    let installation = tempdir().expect("create installation root");
    let overview_root = installation.path().join("game/csgo/resource/overviews");
    fs::create_dir_all(&overview_root).expect("create overview root");
    let store = Cs2AssetStore::open(installation.path()).expect("open loose asset store");
    for invalid in ["", "../de_safe", "de/safe", "C:map", "dé_safe"] {
        assert!(matches!(
            store.locate_radar_overview(invalid),
            Err(SourceAssetError::InvalidMapName(_))
        ));
    }
    assert!(matches!(
        store.locate_radar_overview("de_missing"),
        Err(SourceAssetError::RadarOverviewNotFound(_))
    ));

    fs::write(overview_root.join("de_large.txt"), b"12345").expect("write large overview");
    let store = Cs2AssetStore::open_with_limits(
        installation.path(),
        VpkLimits {
            max_entry_size: 4,
            ..VpkLimits::default()
        },
    )
    .expect("open bounded store");
    assert!(matches!(
        store.locate_radar_overview("de_large"),
        Err(SourceAssetError::LimitExceeded {
            kind: "radar resource",
            actual: 5,
            limit: 4
        })
    ));
}

#[test]
fn rejects_aggregate_radar_resources_before_loading_them() {
    let resources = [
        RadarResourceDescriptor {
            kind: RadarResourceKind::OverviewText,
            virtual_path: "resource/overviews/de_safe.txt".to_owned(),
            size: 40,
            crc32: None,
            origin: RadarResourceOrigin::LooseFile {
                path: PathBuf::from("de_safe.txt"),
            },
        },
        RadarResourceDescriptor {
            kind: RadarResourceKind::RadarVtex,
            virtual_path: "panorama/images/overheadmaps/de_safe_radar.vtex_c".to_owned(),
            size: 25,
            crc32: None,
            origin: RadarResourceOrigin::LooseFile {
                path: PathBuf::from("de_safe_radar.vtex_c"),
            },
        },
    ];
    assert!(matches!(
        enforce_radar_aggregate_size(&resources, 64),
        Err(SourceAssetError::LimitExceeded {
            kind: "radar overview aggregate",
            actual: 65,
            limit: 64,
        })
    ));
}

#[test]
fn file_handle_identity_distinguishes_same_sized_resources() {
    let directory = tempdir().expect("create identity test directory");
    let left = directory.path().join("left.bin");
    let right = directory.path().join("right.bin");
    fs::write(&left, b"same").expect("write left resource");
    fs::write(&right, b"same").expect("write right resource");
    let left_handle = Handle::from_path(&left).expect("left handle");
    let alias_handle =
        Handle::from_file(File::open(&left).expect("left alias")).expect("left alias handle");
    let right_handle = Handle::from_path(right).expect("right handle");
    assert_eq!(left_handle, alias_handle);
    assert_ne!(left_handle, right_handle);
}

#[test]
fn loose_reads_enforce_remaining_aggregate_budget() {
    let installation = tempdir().expect("create installation root");
    let overview_root = installation.path().join("game/csgo/resource/overviews");
    fs::create_dir_all(&overview_root).expect("create overview root");
    let resource = overview_root.join("de_budget.txt");
    fs::write(&resource, b"12345").expect("write resource");
    let store = Cs2AssetStore::open(installation.path()).expect("open asset store");
    assert!(matches!(
        store.read_loose_file(&resource, 60, 64),
        Err(SourceAssetError::LimitExceeded {
            kind: "radar overview aggregate",
            actual: 65,
            limit: 64,
        })
    ));
}

#[test]
fn selects_browser_resources_before_dds_and_vtex_without_mime_spoofing() {
    let resources = [
        radar_resource(RadarResourceKind::RadarVtex),
        radar_resource(RadarResourceKind::RadarDds),
        radar_resource(RadarResourceKind::SpectatorPng),
        radar_resource(RadarResourceKind::PanoramaPng),
    ];
    let selected = select_display_resource(&resources).expect("select PNG");
    assert_eq!(
        selected.resource.descriptor.kind,
        RadarResourceKind::PanoramaPng
    );
    assert_eq!(selected.mime_type, "image/png");
    assert!(selected.browser_displayable);

    let selected = select_display_resource(&resources[..2]).expect("select DDS");
    assert_eq!(
        selected.resource.descriptor.kind,
        RadarResourceKind::RadarDds
    );
    assert_eq!(selected.mime_type, "image/vnd-ms.dds");
    assert!(!selected.browser_displayable);

    let invalid_png = RadarResource {
        bytes: b"not a PNG".to_vec(),
        ..radar_resource(RadarResourceKind::PanoramaPng)
    };
    let invalid_resources = [invalid_png, radar_resource(RadarResourceKind::RadarDds)];
    let selected = select_display_resource(&invalid_resources).expect("ignore spoofed PNG");
    assert_eq!(
        selected.resource.descriptor.kind,
        RadarResourceKind::RadarDds
    );

    let selected = select_display_resource(&resources[..1]).expect("select VTEX");
    assert_eq!(
        selected.resource.descriptor.kind,
        RadarResourceKind::RadarVtex
    );
    assert_eq!(selected.mime_type, "application/octet-stream");
    assert!(!selected.browser_displayable);
    assert!(
        select_display_resource(&[radar_resource(RadarResourceKind::OverviewText)]).is_none()
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL to point at a local CS2 installation"]
fn opens_real_cs2_radar_assets_read_only() {
    let installation = std::env::var_os("VIBE_CS2_INSTALL")
        .map(PathBuf::from)
        .expect("set VIBE_CS2_INSTALL");
    let store = Cs2AssetStore::open(installation).expect("open real CS2 assets");
    assert_ne!(store.package().expect("main package").len(), 0);
    let location = store
        .locate_radar_overview("de_dust2")
        .expect("locate de_dust2 radar");
    for resource in &location.resources {
        eprintln!(
            "{:?} {} {} bytes",
            resource.kind, resource.virtual_path, resource.size
        );
    }
    assert!(location.has_radar_image());
    let extracted = store
        .extract_radar_overview("de_dust2")
        .expect("verify and extract de_dust2 radar");
    assert_ne!(extracted.resources.len(), 0);
    let transform = extracted
        .radar_transform()
        .expect("parse de_dust2 overview transform");
    assert!(transform.scale > 0.0);
    let display = extracted
        .select_display_resource()
        .expect("select de_dust2 radar source");
    let decoded = crate::decode_vtex_to_browser_image(&display.resource.bytes)
        .expect("decode de_dust2 compiled radar");
    assert_eq!((decoded.width, decoded.height), (1_024, 1_024));
    assert_eq!(decoded.mime_type, "image/png");
    assert!(decoded.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let mut png = png::Decoder::new(Cursor::new(&decoded.bytes))
        .read_info()
        .expect("read generated radar PNG");
    let mut pixels = vec![
        0;
        png.output_buffer_size()
            .expect("bounded generated PNG output")
    ];
    let frame = png
        .next_frame(&mut pixels)
        .expect("decode generated radar PNG");
    assert_eq!((frame.width, frame.height), (1_024, 1_024));
    assert!(
        pixels[..frame.buffer_size()]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[..3] != [0, 0, 0])
    );
    assert_eq!(display.mime_type, "application/octet-stream");
    assert!(!display.browser_displayable);
}

fn radar_resource(kind: RadarResourceKind) -> RadarResource {
    RadarResource {
        descriptor: RadarResourceDescriptor {
            kind,
            virtual_path: "resource/overviews/test".to_owned(),
            size: 1,
            crc32: None,
            origin: RadarResourceOrigin::LooseFile {
                path: PathBuf::from("resource/overviews/test"),
            },
        },
        bytes: if matches!(
            kind,
            RadarResourceKind::PanoramaPng
                | RadarResourceKind::RadarPng
                | RadarResourceKind::LowerRadarPng
                | RadarResourceKind::SpectatorPng
        ) {
            b"\x89PNG\r\n\x1a\n".to_vec()
        } else {
            vec![0]
        },
    }
}
