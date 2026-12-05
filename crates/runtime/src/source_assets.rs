use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock, Semaphore};
use vibe_cs_application::{
    InstalledAssetRequest, MapAssetRequest, MapGeometryCacheSummary, RadarImageData,
    RadarOverviewData, RadarTransformData, SourceAssetPort,
};
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::discover_paths;
use vibe_cs_source_assets::{
    Cs2AssetStore, RadarOverview, RadarResourceKind, SourceAssetError, decode_vtex_to_browser_image,
};

const MAXIMUM_CACHED_RADARS: usize = 16;
const MAXIMUM_RADAR_CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
struct CachedCameraGeometry {
    key: String,
    geometry: Arc<crate::CameraGeometry>,
}

mod cache;
mod geometry;
mod installed;
mod scene;

#[derive(Debug, Default)]
struct AssetStoreCache {
    installation_root: Option<PathBuf>,
    store: Option<Arc<Cs2AssetStore>>,
    radars: HashMap<String, RadarOverviewData>,
    radar_order: VecDeque<String>,
    radar_bytes: usize,
}

/// Installation-wide asset builds that run at once.
const INSTALLATION_BUILDS: usize = 4;

#[derive(Debug, Clone)]
pub struct RuntimeSourceAssetPort {
    storage: vibe_cs_storage::Storage,
    cache: Arc<RwLock<AssetStoreCache>>,
    radar_generation: Arc<Mutex<()>>,
    /// Holds map geometry, scenes, player assets and the shared utility atlas.
    map_cache_root: PathBuf,
    geometry_generation: Arc<Mutex<()>>,
    /// Held shared by every scene and installation asset build, and exclusively by a
    /// cache clear. Apart from the geometry lock: a first scene build takes
    /// tens of seconds, which camera queries must not wait out.
    build_generation: Arc<RwLock<()>>,
    /// Scene builds run one at a time: one can use several hundred MiB.
    scene_builds: Arc<Mutex<()>>,
    /// Installation asset builds are small and many (a replay names dozens of
    /// weapons), so a few run side by side.
    installation_builds: Arc<Semaphore>,
    camera_geometry: Arc<Mutex<Option<CachedCameraGeometry>>>,
}

impl RuntimeSourceAssetPort {
    #[must_use]
    pub fn new(storage: vibe_cs_storage::Storage, map_cache_root: PathBuf) -> Self {
        Self {
            storage,
            cache: Arc::new(RwLock::new(AssetStoreCache::default())),
            radar_generation: Arc::new(Mutex::new(())),
            map_cache_root,
            geometry_generation: Arc::new(Mutex::new(())),
            build_generation: Arc::new(RwLock::new(())),
            scene_builds: Arc::new(Mutex::new(())),
            installation_builds: Arc::new(Semaphore::new(INSTALLATION_BUILDS)),
            camera_geometry: Arc::new(Mutex::new(None)),
        }
    }

    /// Returns one resident map BVH, invalidated by the VMAP source fingerprint.
    /// Requests serialize construction, so concurrent preview/recording callers
    /// share the same allocation. Switching maps evicts the previous cache entry.
    ///
    /// # Errors
    /// Fails when the installation or the map's collision resource cannot be
    /// read, or when the cache cannot be used.
    pub async fn camera_geometry(
        &self,
        map_name: &str,
    ) -> Result<Arc<crate::CameraGeometry>, DomainError> {
        let generation = Arc::clone(&self.geometry_generation).lock_owned().await;
        let store = self.asset_store().await?;
        let root = self.map_cache_root.clone();
        let name = map_name.to_owned();
        let source = tokio::task::spawn_blocking(move || {
            geometry::GeometrySource::open(&store, &root, &name)
        })
        .await
        .map_err(|error| DomainError::Internal(format!("geometry task failed: {error}")))??;
        let mut cached = self.camera_geometry.lock().await;
        if let Some(entry) = cached.as_ref()
            && entry.key == source.entry.key
        {
            return Ok(Arc::clone(&entry.geometry));
        }
        // Drop the old map before allocating another large BVH. Active users
        // retain their Arc until their current shot finishes.
        *cached = None;
        let key = source.entry.key.clone();
        let (geometry, _generation) = tokio::task::spawn_blocking(move || {
            let data = source.load()?;
            let decoded = vibe_cs_source_assets::decode_map_geometry(&data)
                .map_err(map_source_asset_error)?;
            crate::CameraGeometry::new(decoded).map(|geometry| (geometry, generation))
        })
        .await
        .map_err(|error| DomainError::Internal(format!("camera BVH task failed: {error}")))??;
        let geometry = Arc::new(geometry);
        *cached = Some(CachedCameraGeometry {
            key,
            geometry: Arc::clone(&geometry),
        });
        Ok(geometry)
    }

    async fn asset_store(&self) -> Result<Arc<Cs2AssetStore>, DomainError> {
        let config = self
            .storage
            .get_config()
            .await
            .map_err(|error| {
                DomainError::Internal(format!("unable to load configuration: {error}"))
            })?
            .unwrap_or_default();
        let executable = discover_paths(&config).cs2.ok_or_else(|| {
            DomainError::DependencyUnavailable("CS2 executable was not found".to_owned())
        })?;
        let installation_root =
            installation_root_from_executable(&executable).ok_or_else(|| {
                DomainError::DependencyUnavailable(format!(
                    "CS2 installation root could not be resolved from {}",
                    executable.display()
                ))
            })?;

        {
            let cache = self.cache.read().await;
            if cache.installation_root.as_ref() == Some(&installation_root)
                && let Some(store) = &cache.store
            {
                return Ok(Arc::clone(store));
            }
        }

        let root_for_open = installation_root.clone();
        let store = tokio::task::spawn_blocking(move || Cs2AssetStore::open(root_for_open))
            .await
            .map_err(|error| DomainError::Internal(format!("asset task failed: {error}")))?
            .map_err(map_source_asset_error)?;
        let store = Arc::new(store);
        let mut cache = self.cache.write().await;
        cache.installation_root = Some(installation_root);
        cache.store = Some(Arc::clone(&store));
        cache.radars.clear();
        cache.radar_order.clear();
        cache.radar_bytes = 0;
        Ok(store)
    }

    async fn cached_radar(&self, map_name: &str) -> Option<RadarOverviewData> {
        self.cache.read().await.radars.get(map_name).cloned()
    }

    async fn cache_radar(
        &self,
        map_name: String,
        store: &Arc<Cs2AssetStore>,
        overview: RadarOverviewData,
    ) {
        let bytes = overview.image.as_ref().map_or(0, |image| image.bytes.len());
        if bytes > MAXIMUM_RADAR_CACHE_BYTES {
            return;
        }
        let mut cache = self.cache.write().await;
        if cache
            .store
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, store))
        {
            return;
        }
        if let Some(previous) = cache.radars.remove(&map_name) {
            cache.radar_bytes = cache
                .radar_bytes
                .saturating_sub(previous.image.as_ref().map_or(0, |image| image.bytes.len()));
            cache.radar_order.retain(|candidate| candidate != &map_name);
        }
        while cache.radars.len() >= MAXIMUM_CACHED_RADARS
            || cache.radar_bytes.saturating_add(bytes) > MAXIMUM_RADAR_CACHE_BYTES
        {
            let Some(oldest) = cache.radar_order.pop_front() else {
                break;
            };
            if let Some(removed) = cache.radars.remove(&oldest) {
                cache.radar_bytes = cache
                    .radar_bytes
                    .saturating_sub(removed.image.as_ref().map_or(0, |image| image.bytes.len()));
            }
        }
        cache.radar_bytes = cache.radar_bytes.saturating_add(bytes);
        cache.radar_order.push_back(map_name.clone());
        cache.radars.insert(map_name, overview);
    }
}

#[async_trait]
impl SourceAssetPort for RuntimeSourceAssetPort {
    async fn map_asset(
        &self,
        map_name: String,
        request: MapAssetRequest,
    ) -> Result<Vec<u8>, DomainError> {
        let store = self.asset_store().await?;
        let root = self.map_cache_root.clone();
        // A published artifact does not wait out another map's build, only a cache clear.
        let generation = Arc::clone(&self.build_generation).read_owned().await;
        let cached = tokio::task::spawn_blocking({
            let (store, root, map_name) = (Arc::clone(&store), root.clone(), map_name.clone());
            move || {
                let _generation = generation;
                // A read fault is left to the queued path, which reports it.
                scene::SceneSource::open(&store, &root, &map_name, request)
                    .and_then(|source| source.cached())
                    .ok()
                    .flatten()
            }
        })
        .await
        .map_err(|error| DomainError::Internal(format!("map asset task failed: {error}")))?;
        if let Some(bytes) = cached {
            return Ok(bytes);
        }
        // The generation is released above: a clear takes it exclusively, and
        // holding it while queueing behind a build could deadlock with that clear.
        let queue = Arc::clone(&self.scene_builds).lock_owned().await;
        let generation = Arc::clone(&self.build_generation).read_owned().await;
        tokio::task::spawn_blocking(move || {
            // A closing view must not release the locks while extraction still writes.
            let _locks = (queue, generation);
            scene::SceneSource::open(&store, &root, &map_name, request)?.load()
        })
        .await
        .map_err(|error| DomainError::Internal(format!("map asset task failed: {error}")))?
    }

    async fn installed_asset(
        &self,
        request: InstalledAssetRequest,
    ) -> Result<Vec<u8>, DomainError> {
        let permit = Arc::clone(&self.installation_builds)
            .acquire_owned()
            .await
            .map_err(|error| {
                DomainError::Internal(format!("installed asset queue closed: {error}"))
            })?;
        let generation = Arc::clone(&self.build_generation).read_owned().await;
        let store = self.asset_store().await?;
        let root = self.map_cache_root.clone();
        tokio::task::spawn_blocking(move || {
            let _locks = (permit, generation);
            installed::InstalledSource::open(&store, &root, request)?.load()
        })
        .await
        .map_err(|error| DomainError::Internal(format!("installed asset task failed: {error}")))?
    }

    async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError> {
        // No lock: a listing must not wait out a scene build, and it tolerates
        // files that are published or retired while it runs.
        let root = self.map_cache_root.clone();
        tokio::task::spawn_blocking(move || cache::cache_contents(&root, false))
            .await
            .map_err(|error| DomainError::Internal(format!("map cache task failed: {error}")))?
    }

    async fn clear_map_geometry_cache(&self) -> Result<(), DomainError> {
        // Builds first: waiting out a scene build while holding the geometry lock
        // would stall camera queries just as long.
        let scene = Arc::clone(&self.build_generation).write_owned().await;
        let geometry = Arc::clone(&self.geometry_generation).lock_owned().await;
        *self.camera_geometry.lock().await = None;
        let root = self.map_cache_root.clone();
        tokio::task::spawn_blocking(move || {
            let _generations = (scene, geometry);
            cache::cache_contents(&root, true).map(|_| ())
        })
        .await
        .map_err(|error| DomainError::Internal(format!("map cache cleanup task failed: {error}")))?
    }

    async fn hud_icons(&self) -> Result<BTreeMap<String, String>, DomainError> {
        let store = self.asset_store().await?;
        tokio::task::spawn_blocking(move || store.hud_icons().map_err(map_source_asset_error))
            .await
            .map_err(|error| DomainError::Internal(format!("asset task failed: {error}")))?
    }

    async fn radar_overview(&self, map_name: String) -> Result<RadarOverviewData, DomainError> {
        let cache_key = map_name.to_ascii_lowercase();
        let store = self.asset_store().await?;
        if let Some(cached) = self.cached_radar(&cache_key).await {
            return Ok(cached);
        }
        let _generation = self.radar_generation.lock().await;
        if let Some(cached) = self.cached_radar(&cache_key).await {
            return Ok(cached);
        }
        let extraction_store = Arc::clone(&store);
        let overview = tokio::task::spawn_blocking(move || {
            extract_radar_overview(&extraction_store, &map_name)
        })
        .await
        .map_err(|error| DomainError::Internal(format!("asset task failed: {error}")))??;
        self.cache_radar(cache_key, &store, overview.clone()).await;
        Ok(overview)
    }
}

fn installation_root_from_executable(executable: &Path) -> Option<PathBuf> {
    let executable = std::fs::canonicalize(executable).ok()?;
    executable
        .ancestors()
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("game"))
        })
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

fn extract_radar_overview(
    store: &Cs2AssetStore,
    map_name: &str,
) -> Result<RadarOverviewData, DomainError> {
    let overview = store
        .extract_radar_overview(map_name)
        .map_err(map_source_asset_error)?;
    let transform = match overview.radar_transform() {
        Ok(transform) => Some(RadarTransformData {
            position_x: transform.pos_x,
            position_y: transform.pos_y,
            scale: transform.scale,
            rotate: transform.rotate.unwrap_or(false),
            zoom: transform.zoom,
        }),
        Err(SourceAssetError::OverviewTextNotFound(_)) => None,
        Err(error) => return Err(map_source_asset_error(error)),
    };
    let image = select_radar_image(&overview)?;
    Ok(RadarOverviewData {
        map_name: overview.map_name,
        transform,
        image,
    })
}

fn select_radar_image(overview: &RadarOverview) -> Result<Option<RadarImageData>, DomainError> {
    if let Some(display) = overview
        .select_display_resource()
        .filter(|display| display.browser_displayable)
    {
        return Ok(Some(RadarImageData {
            bytes: display.resource.bytes.clone(),
            content_type: display.mime_type.to_owned(),
            browser_displayable: true,
        }));
    }

    let mut first_decode_error = None;
    for resource in overview.resources.iter().filter(|resource| {
        matches!(
            resource.descriptor.kind,
            RadarResourceKind::RadarVtex
                | RadarResourceKind::LowerRadarVtex
                | RadarResourceKind::SpectatorVtex
        )
    }) {
        match decode_vtex_to_browser_image(&resource.bytes) {
            Ok(decoded) => {
                return Ok(Some(RadarImageData {
                    bytes: decoded.bytes,
                    content_type: decoded.mime_type.to_owned(),
                    browser_displayable: true,
                }));
            }
            Err(error @ SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                first_decode_error.get_or_insert(error);
            }
            Err(error) => return Err(map_source_asset_error(error)),
        }
    }

    if let Some(display) = overview.select_display_resource() {
        return Ok(Some(RadarImageData {
            bytes: display.resource.bytes.clone(),
            content_type: display.mime_type.to_owned(),
            browser_displayable: false,
        }));
    }
    if let Some(error) = first_decode_error {
        return Err(map_source_asset_error(error));
    }
    Ok(None)
}

fn map_source_asset_error(error: SourceAssetError) -> DomainError {
    match error {
        SourceAssetError::InvalidMapName(map_name) => {
            DomainError::InvalidInput(format!("invalid map name: {map_name:?}"))
        }
        SourceAssetError::RadarOverviewNotFound(map_name)
        | SourceAssetError::OverviewTextNotFound(map_name) => {
            DomainError::NotFound(format!("radar overview for {map_name}"))
        }
        SourceAssetError::Cs2ContentNotFound(path) => DomainError::DependencyUnavailable(format!(
            "CS2 content directory was not found below {}",
            path.display()
        )),
        SourceAssetError::Io { path, source } => DomainError::DependencyUnavailable(format!(
            "unable to read local game asset {}: {source}",
            path.display()
        )),
        SourceAssetError::InvalidPhysics(reason) => DomainError::DependencyUnavailable(format!(
            "local map geometry is unsupported or invalid: {reason}"
        )),
        error @ (SourceAssetError::InvalidKv3(_) | SourceAssetError::InvalidResource { .. }) => {
            DomainError::DependencyUnavailable(format!(
                "local game resource is unsupported or invalid: {error}"
            ))
        }
        error => DomainError::Internal(format!("local game asset is invalid: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;
    use vibe_cs_domain::AppConfig;

    use super::*;

    const SCENE: &[u8] = include_bytes!("../../source-assets/tests/fixtures/map_scene.vmsc");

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
            include_bytes!("../../source-assets/tests/fixtures/de_fixture.vpk"),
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

    /// Put a scene where the port expects the one of the installed packages: the
    /// fixture has no world to build it from.
    fn publish_scene(installation: &Path) -> PathBuf {
        let store = Cs2AssetStore::open(installation).unwrap();
        let source = scene::SceneSource::open(
            &store,
            &installation.join("cache"),
            "de_fixture",
            MapAssetRequest::Scene,
        )
        .unwrap();
        source.entry.publish(SCENE).unwrap();
        source.entry.path.clone()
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

        publish_scene(root.path());
        assert_eq!(
            port.map_asset("de_fixture".to_owned(), MapAssetRequest::Scene)
                .await
                .unwrap(),
            SCENE
        );
        assert_eq!(
            port.map_geometry_cache().await.unwrap(),
            MapGeometryCacheSummary {
                files: 2,
                bytes: geometry_bytes + SCENE.len() as u64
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
    async fn a_damaged_scene_is_not_served_and_a_worldless_map_is_unavailable() {
        let (root, _, port) = map_port().await;
        let path = publish_scene(root.path());
        fs::write(&path, &SCENE[..SCENE.len() - 4]).unwrap();
        assert!(matches!(
            port.map_asset("de_fixture".to_owned(), MapAssetRequest::Scene)
                .await,
            Err(DomainError::DependencyUnavailable(_))
        ));
    }

    #[tokio::test]
    async fn a_published_scene_is_served_beside_a_build_but_not_beside_a_clear() {
        use std::time::Duration;
        use tokio::time::timeout;

        const PROBES: &[u8] =
            include_bytes!("../../source-assets/tests/fixtures/map_light_probes.vlpv");
        let (root, _, port) = map_port().await;
        publish_scene(root.path());
        let store = Cs2AssetStore::open(root.path()).unwrap();
        scene::SceneSource::open(
            &store,
            &root.path().join("cache"),
            "de_fixture",
            MapAssetRequest::LightProbes,
        )
        .unwrap()
        .entry
        .publish(PROBES)
        .unwrap();
        // Stands for another map's build in progress.
        let building = Arc::clone(&port.scene_builds).lock_owned().await;
        let generation = Arc::clone(&port.build_generation).read_owned().await;
        for (request, published) in [
            (MapAssetRequest::Scene, SCENE),
            (MapAssetRequest::LightProbes, PROBES),
        ] {
            assert_eq!(
                timeout(
                    Duration::from_secs(30),
                    port.map_asset("de_fixture".to_owned(), request)
                )
                .await
                .expect("a published artifact waited out another build")
                .unwrap(),
                published
            );
        }
        drop((building, generation));
        // Stands for a cache clear in progress.
        let clearing = Arc::clone(&port.build_generation).write_owned().await;
        assert!(
            timeout(
                Duration::from_millis(200),
                port.map_asset("de_fixture".to_owned(), MapAssetRequest::Scene)
            )
            .await
            .is_err(),
            "a scene was served while the cache was cleared"
        );
        drop(clearing);
    }

    #[tokio::test]
    async fn a_scene_build_stalls_neither_camera_queries_nor_the_summary() {
        use std::time::Duration;
        use tokio::time::timeout;

        let (_root, _, port) = map_port().await;
        // Stands for a build in progress.
        let building = Arc::clone(&port.build_generation).read_owned().await;
        let clearing = tokio::spawn({
            let port = Arc::clone(&port);
            async move { port.clear_map_geometry_cache().await }
        });
        // Let the cleanup reach the lock it has to wait for.
        tokio::task::yield_now().await;

        timeout(Duration::from_secs(30), port.camera_geometry("de_fixture"))
            .await
            .expect("camera geometry waited for the scene build or the waiting cleanup")
            .unwrap();
        let summary = timeout(Duration::from_secs(30), port.map_geometry_cache())
            .await
            .expect("the summary waited for the scene build")
            .unwrap();
        assert_eq!(summary.files, 1);
        assert!(!clearing.is_finished(), "cleanup ran beside a scene build");

        drop(building);
        clearing.await.unwrap().unwrap();
        assert_eq!(
            port.map_geometry_cache().await.unwrap(),
            MapGeometryCacheSummary::default()
        );
    }

    #[tokio::test]
    async fn player_assets_wait_out_a_cache_clear_and_are_counted_and_cleared() {
        use std::time::Duration;
        use tokio::time::timeout;

        const KIT: &[u8] =
            include_bytes!("../../source-assets/src/player_assets/fixtures/player_kit.vpkt");
        let (root, _, port) = map_port().await;
        // The fixture installation has no game package.
        assert!(matches!(
            port.installed_asset(InstalledAssetRequest::Kit).await,
            Err(DomainError::DependencyUnavailable(_))
        ));
        fs::write(root.path().join("game/csgo/pak01_dir.vpk"), b"package").unwrap();
        let store = port.asset_store().await.unwrap();
        let cache = root.path().join("cache");
        installed::InstalledSource::open(&store, &cache, InstalledAssetRequest::Kit)
            .unwrap()
            .entry
            .publish(KIT)
            .unwrap();

        // Another build does not hold a player asset back.
        let building = Arc::clone(&port.build_generation).read_owned().await;
        assert_eq!(
            timeout(
                Duration::from_secs(30),
                port.installed_asset(InstalledAssetRequest::Kit)
            )
            .await
            .expect("a player asset waited out another build")
            .unwrap(),
            KIT
        );
        drop(building);
        // Stands for a cache clear in progress.
        let clearing = Arc::clone(&port.build_generation).write_owned().await;
        assert!(
            timeout(
                Duration::from_millis(200),
                port.installed_asset(InstalledAssetRequest::Kit)
            )
            .await
            .is_err(),
            "a player asset was served while the cache was cleared"
        );
        drop(clearing);
        assert_eq!(
            port.installed_asset(InstalledAssetRequest::Kit)
                .await
                .unwrap(),
            KIT
        );
        assert_eq!(
            port.map_geometry_cache().await.unwrap(),
            MapGeometryCacheSummary {
                files: 1,
                bytes: KIT.len() as u64
            }
        );
        port.clear_map_geometry_cache().await.unwrap();
        assert_eq!(
            port.map_geometry_cache().await.unwrap(),
            MapGeometryCacheSummary::default()
        );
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

    #[tokio::test]
    #[ignore = "requires VIBE_CS2_INSTALL naming the cs2.exe of a real installation"]
    async fn real_map_scene_passes_through_dispatcher_cache_clear_and_regeneration() {
        use axum::{
            body::{Body, to_bytes},
            http::{Request, header},
        };
        use std::time::Instant;
        use tower::ServiceExt;
        use vibe_cs_source_assets::{
            MAP_LIGHT_PROBES_MAX_BYTES, MAP_SCENE_MAX_BYTES, validate_map_light_probes,
            validate_map_scene,
        };

        let executable = std::env::var("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
        let map_name = std::env::var("VIBE_CS2_MAP").unwrap_or_else(|_| "de_mirage".to_owned());
        let root = tempdir().unwrap();
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        storage
            .put_config(AppConfig {
                cs2_path: executable,
                ..AppConfig::default()
            })
            .await
            .unwrap();
        let port = Arc::new(RuntimeSourceAssetPort::new(
            storage.clone(),
            root.path().join("map-geometry"),
        ));
        let state = vibe_cs_application::AppState::new(storage, root.path().to_path_buf())
            .with_source_assets(port.clone());
        let app = vibe_cs_application::build_dispatcher(state);
        let request = |method: &str, path: &str| {
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", "tauri.localhost")
                .header("origin", "tauri://localhost")
                .body(Body::empty())
                .unwrap()
        };
        let route = format!("/api/source-assets/map-scene/{map_name}");

        let started = Instant::now();
        let building = tokio::spawn(app.clone().oneshot(request("GET", &route)));
        // Let the request take its lock, then ask for collision while it builds.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let (bvh, same_bvh) = tokio::join!(
            port.camera_geometry(&map_name),
            port.camera_geometry(&map_name)
        );
        let bvh = bvh.unwrap();
        assert!(Arc::ptr_eq(&bvh, &same_bvh.unwrap()));
        let camera_ready = started.elapsed();
        let scene_still_building = !building.is_finished();
        let response = building.await.unwrap().unwrap();
        let first_request = started.elapsed();
        assert!(response.status().is_success(), "{}", response.status());
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/vnd.vibe-cs.map-scene"
        );
        let bytes = to_bytes(response.into_body(), MAP_SCENE_MAX_BYTES)
            .await
            .unwrap();
        validate_map_scene(&bytes).unwrap();

        let started = Instant::now();
        let cached = port
            .map_asset(map_name.clone(), MapAssetRequest::Scene)
            .await
            .unwrap();
        let cache_hit = started.elapsed();
        assert!(cached == bytes, "the cache hit differs");
        drop(cached);
        let summary = port.map_geometry_cache().await.unwrap();
        assert_eq!(summary.files, 2);
        assert!(summary.bytes > bytes.len() as u64);

        let route = format!("/api/source-assets/map-light-probes/{map_name}");
        let response = app.clone().oneshot(request("GET", &route)).await.unwrap();
        assert!(response.status().is_success());
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/vnd.vibe-cs.map-light-probes"
        );
        let probes = to_bytes(response.into_body(), MAP_LIGHT_PROBES_MAX_BYTES)
            .await
            .unwrap();
        validate_map_light_probes(&probes).unwrap();
        let cached = port
            .map_asset(map_name.clone(), MapAssetRequest::LightProbes)
            .await
            .unwrap();
        assert_eq!(cached.as_slice(), probes.as_ref());
        assert_eq!(port.map_geometry_cache().await.unwrap().files, 3);
        drop((cached, probes));

        let response = app
            .clone()
            .oneshot(request("DELETE", "/api/source-assets/map-geometry"))
            .await
            .unwrap();
        assert!(response.status().is_success());
        assert_eq!(
            port.map_geometry_cache().await.unwrap(),
            MapGeometryCacheSummary::default()
        );
        let rebuilt = port
            .map_asset(map_name.clone(), MapAssetRequest::Scene)
            .await
            .unwrap();
        assert!(rebuilt == bytes, "a rebuild from the same packages differs");
        assert!(!Arc::ptr_eq(
            &bvh,
            &port.camera_geometry(&map_name).await.unwrap()
        ));
        if let Some(output) = std::env::var_os("VIBE_SCENE_API_OUTPUT") {
            fs::write(output, &bytes).unwrap();
        }
        eprintln!(
            "real {map_name} API: {} bytes; first request {first_request:?}, camera geometry after \
             {camera_ready:?} (scene still building: {scene_still_building}), cache hit {cache_hit:?}",
            bytes.len()
        );
    }

    /// Set `VIBE_CS2_INSTALL` to a real `cs2.exe`.
    #[tokio::test]
    #[ignore = "requires VIBE_CS2_INSTALL naming the cs2.exe of a real installation"]
    async fn real_player_assets_build_once_and_then_come_from_the_cache() {
        use std::time::Instant;

        use vibe_cs_application::{AgentAppearance, WeaponDecorations};
        use vibe_cs_source_assets::{validate_agent, validate_player_kit, validate_weapon};

        let executable = std::env::var("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
        let root = tempdir().unwrap();
        let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
        storage
            .put_config(AppConfig {
                cs2_path: executable,
                ..AppConfig::default()
            })
            .await
            .unwrap();
        let port = RuntimeSourceAssetPort::new(storage, root.path().join("map-geometry"));
        port.asset_store().await.unwrap();
        let requests = [
            ("kit", InstalledAssetRequest::Kit),
            ("utility sprites", InstalledAssetRequest::UtilitySprites),
            (
                "SAS 5037",
                InstalledAssetRequest::Agent {
                    character: 5037,
                    appearance: AgentAppearance::default(),
                },
            ),
            (
                "Phoenix 5036",
                InstalledAssetRequest::Agent {
                    character: 5036,
                    appearance: AgentAppearance::default(),
                },
            ),
            (
                "AK-47 7",
                InstalledAssetRequest::Weapon {
                    item: 7,
                    paint: None,
                    decorations: WeaponDecorations::default(),
                },
            ),
        ];
        for (name, request) in requests {
            let started = Instant::now();
            let cold = port.installed_asset(request).await.unwrap();
            let cold_time = started.elapsed();
            let started = Instant::now();
            let cached = port.installed_asset(request).await.unwrap();
            let cached_time = started.elapsed();
            assert!(cold == cached, "{name}: the cache hit differs");
            match request {
                InstalledAssetRequest::UtilitySprites => {
                    vibe_cs_source_assets::validate_utility_sprites(&cold)
                }
                InstalledAssetRequest::Kit => validate_player_kit(&cold),
                InstalledAssetRequest::Agent { .. } => validate_agent(&cold),
                InstalledAssetRequest::Weapon { .. } => validate_weapon(&cold),
            }
            .unwrap();
            eprintln!(
                "real {name}: {} bytes, cold {cold_time:?}, cached {cached_time:?}",
                cold.len()
            );
        }
        let summary = port.map_geometry_cache().await.unwrap();
        eprintln!("cache: {} files, {} bytes", summary.files, summary.bytes);
        assert_eq!(summary.files as usize, requests.len());
        let sprites = InstalledAssetRequest::UtilitySprites;
        let expected = port.installed_asset(sprites).await.unwrap();
        port.clear_map_geometry_cache().await.unwrap();
        assert_eq!(port.map_geometry_cache().await.unwrap().files, 0);
        assert_eq!(port.installed_asset(sprites).await.unwrap(), expected);
        assert_eq!(port.map_geometry_cache().await.unwrap().files, 1);
    }
}
