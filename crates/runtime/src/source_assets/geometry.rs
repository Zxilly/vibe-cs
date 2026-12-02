use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use vibe_cs_domain::DomainError;
use vibe_cs_source_assets::{
    Cs2AssetStore, VpkArchive, decode_map_geometry, encode_map_geometry, extract_world_geometry,
};

use super::{
    cache::{self, CacheEntry},
    map_source_asset_error,
};

#[derive(Debug)]
pub(super) struct GeometrySource {
    map_name: String,
    package: PathBuf,
    pub entry: CacheEntry,
}

fn fingerprint(path: &Path) -> Result<String, DomainError> {
    let mut hash = Sha256::new();
    // Revision covers both extraction policy and VMAP format. Rebuilding a
    // changed extractor bumps this number; obsolete files are discarded locally.
    hash.update(b"vibe-map-geometry-4\0");
    cache::hash_package(&mut hash, path)?;
    Ok(hex::encode(hash.finalize()))
}

impl GeometrySource {
    pub(super) fn open(
        store: &Cs2AssetStore,
        root: &Path,
        map_name: &str,
    ) -> Result<Self, DomainError> {
        let map_name = map_name.to_ascii_lowercase();
        let package = store
            .map_package_path(&map_name)
            .map_err(map_source_asset_error)?;
        let entry = CacheEntry::open(root, &map_name, &cache::GEOMETRY, fingerprint(&package)?)?;
        Ok(Self {
            map_name,
            package,
            entry,
        })
    }

    pub(super) fn load(&self) -> Result<Vec<u8>, DomainError> {
        if let Some(bytes) = self
            .entry
            .read(|bytes| decode_map_geometry(bytes).is_ok())?
        {
            return Ok(bytes);
        }
        let package = VpkArchive::open(&self.package).map_err(map_source_asset_error)?;
        let resource = package
            .read(&format!("maps/{}/world_physics.vmdl_c", self.map_name))
            .map_err(map_source_asset_error)?;
        let geometry = extract_world_geometry(&resource).map_err(map_source_asset_error)?;
        let bytes = encode_map_geometry(&geometry).map_err(map_source_asset_error)?;
        if fingerprint(&self.package)? != self.entry.key {
            return Err(DomainError::Conflict("CS2 updated this map while geometry was being prepared; retry with the new package".to_owned()));
        }
        self.entry.publish(&bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use vibe_cs_application::MapGeometryCacheSummary;

    use super::{
        super::{cache::cache_contents, scene::SceneSource},
        *,
    };

    fn fixture() -> (tempfile::TempDir, Cs2AssetStore, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("game/csgo/resource/overviews")).unwrap();
        fs::create_dir_all(root.path().join("game/csgo/maps")).unwrap();
        let package = root.path().join("game/csgo/maps/de_fixture.vpk");
        fs::write(
            &package,
            include_bytes!("../../../source-assets/tests/fixtures/de_fixture.vpk"),
        )
        .unwrap();
        let store = Cs2AssetStore::open(root.path()).unwrap();
        (root, store, package)
    }

    #[test]
    fn caches_real_extraction_recovers_corruption_and_retires_updated_packages() {
        let (root, store, package) = fixture();
        let cache = root.path().join("cache");
        let source = GeometrySource::open(&store, &cache, "de_fixture").unwrap();
        let first = source.load().unwrap();
        let geometry = decode_map_geometry(&first).unwrap();
        assert_eq!(
            (geometry.vertices.len(), geometry.triangles.len()),
            (28, 38)
        );

        let historical = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        fs::File::options()
            .write(true)
            .open(&source.entry.path)
            .unwrap()
            .set_modified(historical)
            .unwrap();
        assert_eq!(source.load().unwrap(), first);
        assert_eq!(
            fs::metadata(&source.entry.path)
                .unwrap()
                .modified()
                .unwrap(),
            historical,
            "cache hit must not regenerate"
        );

        fs::write(&source.entry.path, b"corrupt cache").unwrap();
        assert_eq!(
            source.load().unwrap(),
            first,
            "corrupt cache is regenerated from VPK"
        );
        let old_key = source.entry.key.clone();
        fs::File::options()
            .write(true)
            .open(&package)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(2))
            .unwrap();
        let updated = GeometrySource::open(&store, &cache, "de_fixture").unwrap();
        assert_ne!(updated.entry.key, old_key);
        assert_eq!(updated.load().unwrap(), first);
        assert!(
            !source.entry.path.exists(),
            "old generation retired only after publication"
        );
        assert!(updated.entry.path.exists());

        let timestamp = fs::metadata(&package).unwrap().modified().unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&package)
            .unwrap()
            .write_all(b"certificate trailer")
            .unwrap();
        fs::File::options()
            .write(true)
            .open(&package)
            .unwrap()
            .set_modified(timestamp)
            .unwrap();
        let resized = GeometrySource::open(&store, &cache, "de_fixture").unwrap();
        assert_ne!(
            resized.entry.key, updated.entry.key,
            "size alone invalidates the cache"
        );
        assert_eq!(resized.load().unwrap(), first);
    }

    #[test]
    fn clears_generated_files_and_regenerates_on_the_next_read() {
        let (root, store, package) = fixture();
        let cache = root.path().join("cache");
        assert_eq!(
            cache_contents(&cache, false).unwrap(),
            MapGeometryCacheSummary::default()
        );
        let source = GeometrySource::open(&store, &cache, "de_fixture").unwrap();
        let bytes = source.load().unwrap();
        let unrelated = source.entry.dir.join("user-note.txt");
        fs::write(&unrelated, b"keep").unwrap();
        let obsolete = source.entry.dir.join(format!("{}.vmap", "a".repeat(64)));
        fs::write(&obsolete, b"old cache").unwrap();
        assert_eq!(
            cache_contents(&cache, false).unwrap(),
            MapGeometryCacheSummary {
                files: 2,
                bytes: bytes.len() as u64 + 9,
            }
        );
        cache_contents(&cache, true).unwrap();
        assert!(!source.entry.path.exists());
        assert!(!obsolete.exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        assert_eq!(
            fs::read(&package).unwrap(),
            include_bytes!("../../../source-assets/tests/fixtures/de_fixture.vpk")
        );
        assert_eq!(
            cache_contents(&cache, false).unwrap(),
            MapGeometryCacheSummary::default()
        );
        assert_eq!(source.load().unwrap(), bytes);
        assert_eq!(cache_contents(&cache, false).unwrap().files, 1);
    }

    #[test]
    fn does_not_publish_an_extraction_when_the_source_fingerprint_changed() {
        let (root, store, package) = fixture();
        let cache = root.path().join("cache");
        let source = GeometrySource::open(&store, &cache, "de_fixture").unwrap();
        source.load().unwrap();
        fs::File::options()
            .write(true)
            .open(&package)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        fs::remove_file(&source.entry.path).unwrap();
        assert!(matches!(source.load(), Err(DomainError::Conflict(_))));
        assert!(!source.entry.path.exists());
        for name in ["../de_fixture", "de_fixture/other", "C:fixture", ""] {
            assert!(matches!(
                GeometrySource::open(&store, &cache, name),
                Err(DomainError::InvalidInput(_))
            ));
        }
    }

    #[cfg(windows)]
    #[test]
    fn refuses_cache_junctions_and_does_not_touch_the_external_directory() {
        let (root, store, _) = fixture();
        let cache = root.path().join("cache");
        fs::create_dir(&cache).unwrap();
        let map_cache = cache.join("de_fixture");
        let external = tempfile::tempdir().unwrap();
        let sentinels =
            ["vmap", "vmsc"].map(|kind| external.path().join(format!("{}.{kind}", "a".repeat(64))));
        for sentinel in &sentinels {
            fs::write(sentinel, b"external user file").unwrap();
        }
        let result = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&map_cache)
            .arg(external.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(GeometrySource::open(&store, &cache, "de_fixture").is_err());
        assert!(
            SceneSource::open(
                &store,
                &cache,
                "de_fixture",
                vibe_cs_application::MapAssetRequest::Scene
            )
            .is_err()
        );
        assert_eq!(cache_contents(&cache, true).unwrap().files, 0);
        for sentinel in &sentinels {
            assert_eq!(fs::read(sentinel).unwrap(), b"external user file");
        }
        assert_eq!(fs::read_dir(external.path()).unwrap().count(), 2);
        fs::remove_dir(&map_cache).unwrap();
    }
}
