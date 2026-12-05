//! The textured scene of a map: built from every package that holds a part of it
//! and cached as one `VMSC` file.

use std::path::Path;

use sha2::{Digest, Sha256};
use vibe_cs_domain::DomainError;
use vibe_cs_source_assets::{
    Cs2AssetStore, MAP_SCENE_REVISION, MapSceneSources, SourceAssetError, build_map_scene,
    validate_map_scene,
};

use super::{
    cache::{self, CacheEntry},
    map_source_asset_error,
};

#[derive(Debug)]
pub(super) struct SceneSource {
    sources: MapSceneSources,
    pub entry: CacheEntry,
}

/// The key of the scene `sources` give. Updating, adding or removing any of
/// those packages changes it, as does a change of the builder.
fn key(sources: &MapSceneSources) -> Result<String, DomainError> {
    let mut hash = Sha256::new();
    hash.update(b"vibe-map-scene\0");
    hash.update(MAP_SCENE_REVISION.to_le_bytes());
    for package in sources.files() {
        cache::hash_package(&mut hash, package)?;
    }
    Ok(hex::encode(hash.finalize()))
}

fn valid(bytes: &[u8]) -> bool {
    validate_map_scene(bytes).is_ok()
}

impl SceneSource {
    /// Lists what the map's scene is read from, which reads its entities.
    pub(super) fn open(
        store: &Cs2AssetStore,
        root: &Path,
        map_name: &str,
    ) -> Result<Self, DomainError> {
        // Listing the sources validates the name before it names a directory.
        let sources = store.map_scene_sources(map_name).map_err(map_scene_error)?;
        let entry = CacheEntry::open(root, &sources.map_name, &cache::SCENE, key(&sources)?)?;
        Ok(Self { sources, entry })
    }

    /// The published scene, unless there is none that is whole.
    pub(super) fn cached(&self) -> Result<Option<Vec<u8>>, DomainError> {
        self.entry.read(valid)
    }

    /// The cached scene, or a newly built one. Building takes several seconds
    /// and several hundred MiB.
    pub(super) fn load(&self, store: &Cs2AssetStore) -> Result<Vec<u8>, DomainError> {
        self.load_with(store, |sources| build_scene(store, sources))
    }

    fn load_with(
        &self,
        store: &Cs2AssetStore,
        build: impl FnOnce(&MapSceneSources) -> Result<Vec<u8>, DomainError>,
    ) -> Result<Vec<u8>, DomainError> {
        self.entry.read_or_publish(
            valid,
            || build(&self.sources),
            // The sources are listed again too: an addon installed meanwhile counts.
            || {
                let sources = store
                    .relist_map_scene_sources(&self.sources)
                    .map_err(map_scene_error)?;
                key(&sources)
            },
        )
    }
}

fn build_scene(store: &Cs2AssetStore, sources: &MapSceneSources) -> Result<Vec<u8>, DomainError> {
    let map_name = sources.map_name.as_str();
    let scene = build_map_scene(store, sources).map_err(|error| {
        tracing::warn!(%error, map_name, "unable to build map scene");
        map_scene_error(error)
    })?;
    let report = &scene.report;
    tracing::info!(
        map_name,
        bytes = scene.bytes.len(),
        triangles = report.triangles,
        textures = report.textures,
        skipped_materials = report.world.skipped_materials.len(),
        skipped_models = report.world.skipped_models.len(),
        unread_tint_masks = report.unread_tint_masks.len(),
        unread_layer_textures = report.unread_layer_textures.len(),
        lighting_fallbacks = ?report.world.lighting.fallbacks,
        entity_models = report.world.entity_models,
        hidden_entities = report.world.hidden_entities,
        unreadable_entities = report.world.unreadable_entities,
        unposed_entities = report.world.unposed_entities,
        sky_box = report.sky.is_some(),
        sky_box_fallback = report.world.sky_fallback,
        backdrop = report.backdrop,
        backdrop_fallback = report.world.backdrop_fallback,
        "built map scene"
    );
    Ok(scene.bytes)
}

/// Whatever stops the installed content from giving a scene leaves the preview
/// without its map, a missing world or a scene over budget included: none of it
/// is a fault of this application.
fn map_scene_error(error: SourceAssetError) -> DomainError {
    match error {
        SourceAssetError::InvalidMapName(_) | SourceAssetError::Io { .. } => {
            map_source_asset_error(error)
        }
        error => DomainError::DependencyUnavailable(format!("map scene is unavailable: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{Duration, SystemTime},
    };

    use vibe_cs_application::MapGeometryCacheSummary;

    use super::{
        super::{cache::cache_contents, geometry::GeometrySource},
        *,
    };

    const SCENE: &[u8] = include_bytes!("../../../source-assets/tests/fixtures/map_scene.vmsc");
    const MAP: &[u8] = include_bytes!("../../../source-assets/tests/fixtures/de_fixture.vpk");
    /// Every place a map's scene is read from, below `game`.
    const PACKAGES: [&str; 4] = [
        "csgo/maps/de_fixture.vpk",
        "csgo_community_addons/de_fixture/de_fixture_dir.vpk",
        "csgo/pak01_dir.vpk",
        "core/pak01_dir.vpk",
    ];

    /// An installation that holds only the map package. The others are added
    /// after the store is opened, which never reads them.
    fn fixture() -> (tempfile::TempDir, Cs2AssetStore) {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("game/csgo/resource/overviews")).unwrap();
        write_package(root.path(), PACKAGES[0], MAP);
        let store = Cs2AssetStore::open(root.path()).unwrap();
        (root, store)
    }

    fn write_package(root: &Path, package: &str, bytes: &[u8]) {
        let path = root.join("game").join(package);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn touch(root: &Path, package: &str, seconds: u64) {
        fs::File::options()
            .write(true)
            .open(root.join("game").join(package))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(seconds))
            .unwrap();
    }

    // Stands in for the builder, whose signature can fail.
    #[allow(clippy::unnecessary_wraps)]
    fn built(_: &MapSceneSources) -> Result<Vec<u8>, DomainError> {
        Ok(SCENE.to_vec())
    }

    fn not_rebuilt(_: &MapSceneSources) -> Result<Vec<u8>, DomainError> {
        panic!("a cache hit must not build")
    }

    #[test]
    fn caches_a_scene_and_rebuilds_a_damaged_or_oversized_one() {
        let (root, store) = fixture();
        let source = SceneSource::open(&store, &root.path().join("cache"), "DE_FIXTURE").unwrap();
        assert_eq!(
            source
                .load_with(&store, |sources| {
                    assert_eq!(sources.map_name, "de_fixture");
                    assert_eq!((sources.packages.len(), &sources.sky), (1, &None));
                    built(sources)
                })
                .unwrap(),
            SCENE
        );
        assert_eq!(fs::read(&source.entry.path).unwrap(), SCENE);
        assert_eq!(source.entry.path.extension().unwrap(), "vmsc");
        assert_eq!(source.load_with(&store, not_rebuilt).unwrap(), SCENE);

        let mut damaged = SCENE.to_vec();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&source.entry.path, &damaged).unwrap();
        assert_eq!(source.load_with(&store, built).unwrap(), SCENE);

        fs::File::options()
            .write(true)
            .open(&source.entry.path)
            .unwrap()
            .set_len(cache::SCENE.max_bytes + 1)
            .unwrap();
        assert_eq!(source.load_with(&store, built).unwrap(), SCENE);
        assert_eq!(fs::read(&source.entry.path).unwrap(), SCENE);
    }

    #[test]
    fn every_package_of_the_search_path_is_part_of_the_key() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        let open = || SceneSource::open(&store, &cache, "de_fixture").unwrap();
        let mut previous = open();
        previous.load_with(&store, built).unwrap();
        for (index, package) in PACKAGES.into_iter().enumerate() {
            if index > 0 {
                write_package(root.path(), package, b"package");
                let added = open();
                assert_ne!(added.entry.key, previous.entry.key, "added {package}");
                assert_eq!(added.sources.packages.len(), index + 1);
                added.load_with(&store, built).unwrap();
                assert!(!previous.entry.path.exists(), "retired after publication");
                previous = added;
            }
            touch(root.path(), package, 2 + index as u64);
            let updated = open();
            assert_ne!(updated.entry.key, previous.entry.key, "updated {package}");
            assert!(previous.entry.path.exists(), "kept until replaced");
            updated.load_with(&store, built).unwrap();
            assert!(!previous.entry.path.exists());
            previous = updated;
        }
        assert_eq!(cache_contents(&cache, false).unwrap().files, 1);
    }

    #[test]
    fn does_not_publish_a_scene_whose_packages_changed_while_building() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        let changes: [&dyn Fn(); 2] = [&|| touch(root.path(), PACKAGES[0], 5), &|| {
            write_package(root.path(), PACKAGES[1], b"installed meanwhile");
        }];
        for change in changes {
            let source = SceneSource::open(&store, &cache, "de_fixture").unwrap();
            let result = source.load_with(&store, |sources| {
                change();
                built(sources)
            });
            assert!(matches!(result, Err(DomainError::Conflict(_))));
            assert!(!source.entry.path.exists());
        }
        for name in ["../de_fixture", "de_fixture/other", "C:fixture", ""] {
            assert!(matches!(
                SceneSource::open(&store, &cache, name),
                Err(DomainError::InvalidInput(_))
            ));
        }
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
    }

    #[test]
    fn geometry_and_scene_keep_each_other_and_are_counted_and_cleared_together() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        let scene = SceneSource::open(&store, &cache, "de_fixture").unwrap();
        scene.load_with(&store, built).unwrap();
        let geometry = GeometrySource::open(&store, &cache, "de_fixture").unwrap();
        let vmap = geometry.load().unwrap();
        assert!(scene.entry.path.exists(), "a VMAP publication retired it");

        // Publishing a scene again retires older scenes only.
        let obsolete = scene.entry.map_dir.join(format!("{}.vmsc", "a".repeat(64)));
        fs::write(&obsolete, b"old scene").unwrap();
        fs::remove_file(&scene.entry.path).unwrap();
        scene.load_with(&store, built).unwrap();
        assert!(!obsolete.exists());
        assert!(
            geometry.entry.path.exists(),
            "a scene publication retired it"
        );

        let unrelated = scene.entry.map_dir.join("user-note.txt");
        fs::write(&unrelated, b"keep").unwrap();
        assert_eq!(
            cache_contents(&cache, false).unwrap(),
            MapGeometryCacheSummary {
                files: 2,
                bytes: (SCENE.len() + vmap.len()) as u64,
            }
        );
        cache_contents(&cache, true).unwrap();
        assert!(!scene.entry.path.exists());
        assert!(!geometry.entry.path.exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        assert_eq!(
            cache_contents(&cache, false).unwrap(),
            MapGeometryCacheSummary::default()
        );
    }

    #[test]
    fn the_summary_passes_over_what_it_cannot_open_but_clearing_does_not() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        let source = SceneSource::open(&store, &cache, "de_fixture").unwrap();
        source.load_with(&store, built).unwrap();
        // Stands in for a file that a publication beside the summary is retiring.
        let blocked = source
            .entry
            .map_dir
            .join(format!("{}.vmsc", "b".repeat(64)));
        fs::create_dir(&blocked).unwrap();

        assert_eq!(cache_contents(&cache, false).unwrap().files, 1);
        assert!(cache_contents(&cache, true).is_err());
    }

    #[test]
    fn unusable_content_makes_the_map_unavailable_and_caches_nothing() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        // The fixture package holds collision only: there is no world to draw.
        let source = SceneSource::open(&store, &cache, "de_fixture").unwrap();
        assert!(matches!(
            source.load(&store),
            Err(DomainError::DependencyUnavailable(_))
        ));
        assert!(!source.entry.path.exists());

        for error in [
            SourceAssetError::LimitExceeded {
                kind: "map scene",
                actual: 2,
                limit: 1,
            },
            SourceAssetError::EntryNotFound("maps/de_fixture/world.vwrld_c".to_owned()),
        ] {
            assert!(matches!(
                map_scene_error(error),
                DomainError::DependencyUnavailable(_)
            ));
        }
        assert!(matches!(
            map_scene_error(SourceAssetError::InvalidMapName("..".to_owned())),
            DomainError::InvalidInput(_)
        ));
    }
}
