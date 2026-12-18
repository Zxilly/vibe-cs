use std::{fs, path::Path};

use tempfile::tempdir;
use vibe_cs_domain::AppConfig;

use super::*;

/// A port over an installation whose one map holds collision only.
async fn map_port() -> (tempfile::TempDir, PathBuf, Arc<RuntimeSourceAssetPort>) {
    let root = tempdir().unwrap();
    let executable = root.path().join("game/bin/win64/cs2.exe");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::write(&executable, b"stub").unwrap();
    fs::create_dir_all(root.path().join("game/csgo/resource/overviews")).unwrap();
    let maps = root.path().join("game/csgo/maps");
    fs::create_dir_all(&maps).unwrap();
    fs::write(
        maps.join("de_fixture.vpk"),
        include_bytes!("../../../source-assets/tests/fixtures/de_fixture.vpk"),
    )
    .unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    storage
        .put_config(AppConfig {
            cs2_path: executable.to_string_lossy().into_owned(),
            ..AppConfig::default()
        })
        .await
        .unwrap();
    let port = Arc::new(RuntimeSourceAssetPort::new(
        storage,
        root.path().join("cache"),
    ));
    (root, executable, port)
}

#[tokio::test]
async fn parallel_cold_requests_share_one_asset_store() {
    let (_root, _, port) = map_port().await;
    let (a, b, c) = tokio::join!(
        port.native_asset_store(),
        port.native_asset_store(),
        port.native_asset_store()
    );
    let a = a.unwrap();
    assert!(Arc::ptr_eq(&a, &b.unwrap()));
    assert!(Arc::ptr_eq(&a, &c.unwrap()));
}

fn cached_files(installation: &Path, extension: &str) -> Vec<PathBuf> {
    fs::read_dir(installation.join("cache/de_fixture"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|found| found == extension))
        .collect()
}

#[tokio::test]
async fn geometry_cache_is_lazy_shared_and_cleared_without_an_installation() {
    let (root, executable, port) = map_port().await;
    assert_eq!(
        port.map_geometry_cache().await.unwrap(),
        MapGeometryCacheSummary::default()
    );
    let (first, second) = tokio::join!(
        port.camera_geometry("de_fixture"),
        port.camera_geometry("de_fixture")
    );
    let bvh = first.unwrap();
    assert!(Arc::ptr_eq(&bvh, &second.unwrap()));
    let geometry = cached_files(root.path(), "vmap");
    assert_eq!(geometry.len(), 1);
    let geometry_bytes = fs::metadata(&geometry[0]).unwrap().len();
    assert_eq!(
        port.map_geometry_cache().await.unwrap(),
        MapGeometryCacheSummary {
            files: 1,
            bytes: geometry_bytes,
        }
    );
    // Cleanup must not depend on CS2 still being installed.
    fs::remove_file(&executable).unwrap();
    port.clear_map_geometry_cache().await.unwrap();
    assert!(port.camera_geometry.lock().await.is_none());
    assert_eq!(
        port.map_geometry_cache().await.unwrap(),
        MapGeometryCacheSummary::default()
    );
    fs::write(&executable, b"stub").unwrap();
    let regenerated = port.camera_geometry("de_fixture").await.unwrap();
    assert!(!Arc::ptr_eq(&bvh, &regenerated));
}

#[tokio::test]
async fn reads_loose_radar_assets_from_the_configured_installation() {
    let root = tempdir().expect("installation root");
    let executable = root.path().join("game/bin/win64/cs2.exe");
    let overview_dir = root.path().join("game/csgo/resource/overviews");
    fs::create_dir_all(executable.parent().expect("executable parent")).expect("bin tree");
    fs::create_dir_all(&overview_dir).expect("overview tree");
    fs::write(&executable, b"stub").expect("executable");
    fs::write(
        overview_dir.join("de_safe.txt"),
        br#""de_safe" { "pos_x" "-2048" "pos_y" "3072" "scale" "4" }"#,
    )
    .expect("overview text");
    fs::write(
        overview_dir.join("de_safe_radar.png"),
        b"\x89PNG\r\n\x1a\nfixture",
    )
    .expect("radar image");

    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    storage
        .put_config(AppConfig {
            cs2_path: executable.to_string_lossy().into_owned(),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let port = RuntimeSourceAssetPort::new(storage, root.path().join("geometry-cache"));
    let overview = port
        .radar_overview("DE_SAFE".to_owned())
        .await
        .expect("radar overview");

    assert_eq!(overview.map_name, "de_safe");
    assert!((overview.transform.as_ref().expect("transform").scale - 4.0).abs() < f64::EPSILON);
    let image = overview.image.as_ref().expect("image");
    assert_eq!(image.content_type, "image/png");
    assert!(image.browser_displayable);
    assert_eq!(image.bytes, b"\x89PNG\r\n\x1a\nfixture");

    fs::remove_file(overview_dir.join("de_safe.txt")).expect("remove overview source");
    fs::remove_file(overview_dir.join("de_safe_radar.png")).expect("remove radar source");
    let cached = port
        .radar_overview("de_safe".to_owned())
        .await
        .expect("cached radar overview");
    assert_eq!(cached, overview);
}

#[test]
fn resolves_the_installation_above_the_nearest_game_directory() {
    let root = tempdir().expect("installation root");
    let executable = root.path().join("game/bin/win64/cs2.exe");
    fs::create_dir_all(executable.parent().expect("parent")).expect("bin tree");
    fs::write(&executable, b"stub").expect("executable");

    assert_eq!(
        installation_root_from_executable(&executable),
        Some(root.path().canonicalize().expect("canonical root"))
    );
}

#[tokio::test]
#[ignore = "requires a locally installed Steam copy of CS2"]
async fn discovers_and_decodes_the_real_mirage_radar() {
    let root = tempdir().expect("geometry cache root");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let port = RuntimeSourceAssetPort::new(storage, root.path().join("geometry-cache"));
    let overview = port
        .radar_overview("de_mirage".to_owned())
        .await
        .expect("discover and decode de_mirage radar");

    assert!(overview.transform.is_some(), "Mirage transform");
    let image = overview.image.expect("Mirage image");
    assert!(image.browser_displayable);
    assert_eq!(image.content_type, "image/png");
    assert!(image.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
}
