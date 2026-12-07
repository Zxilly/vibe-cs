use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock};
use vibe_cs_application::{
    MapGeometryCacheSummary, RadarImageData, RadarOverviewData, RadarTransformData,
    SourceAssetPort,
};
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::discover_paths;
use vibe_cs_source_assets::{
    Cs2AssetStore, NativeActorPack, NativeMapScene, NativeUtilitySprites, RadarOverview,
    RadarResourceKind, SourceAssetError, decode_vtex_to_browser_image, load_native_map_scene,
};

const MAXIMUM_CACHED_RADARS: usize = 16;
const MAXIMUM_RADAR_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAXIMUM_CACHED_NATIVE_MAPS: usize = 2;

#[derive(Debug)]
struct CachedCameraGeometry {
    key: String,
    geometry: Arc<crate::CameraGeometry>,
}

mod cache;
mod geometry;

#[derive(Debug, Default)]
struct AssetStoreCache {
    installation_root: Option<PathBuf>,
    store: Option<Arc<Cs2AssetStore>>,
    radars: HashMap<String, RadarOverviewData>,
    radar_order: VecDeque<String>,
    radar_bytes: usize,
    native_maps: HashMap<String, Arc<NativeMapScene>>,
    native_map_order: VecDeque<String>,
    native_actor_pack: Option<Arc<NativeActorPack>>,
    native_utility_sprites: Option<Arc<NativeUtilitySprites>>,
}

#[derive(Debug, Clone)]
pub struct RuntimeSourceAssetPort {
    storage: vibe_cs_storage::Storage,
    cache: Arc<RwLock<AssetStoreCache>>,
    radar_generation: Arc<Mutex<()>>,
    native_map_generation: Arc<Mutex<()>>,
    native_actor_generation: Arc<Mutex<()>>,
    native_sprites_generation: Arc<Mutex<()>>,
    /// Holds `.vmap` collision geometry cache for camera planning.
    map_cache_root: PathBuf,
    geometry_generation: Arc<Mutex<()>>,
    camera_geometry: Arc<Mutex<Option<CachedCameraGeometry>>>,
}

impl RuntimeSourceAssetPort {
    #[must_use]
    pub fn new(storage: vibe_cs_storage::Storage, map_cache_root: PathBuf) -> Self {
        Self {
            storage,
            cache: Arc::new(RwLock::new(AssetStoreCache::default())),
            radar_generation: Arc::new(Mutex::new(())),
            native_map_generation: Arc::new(Mutex::new(())),
            native_actor_generation: Arc::new(Mutex::new(())),
            native_sprites_generation: Arc::new(Mutex::new(())),
            map_cache_root,
            geometry_generation: Arc::new(Mutex::new(())),
            camera_geometry: Arc::new(Mutex::new(None)),
        }
    }

    /// Assembles a map directly from its locally installed CS2 VPK archives into a cached
    /// in-memory [`NativeMapScene`] for the native `wgpu` renderer (zero serialization).
    /// Retains the most recent 2 maps in memory and invalidates automatically if the CS2
    /// installation root changes.
    ///
    /// # Errors
    /// Fails when the CS2 installation or map VPK packages cannot be opened or decoded.
    pub async fn load_native_map_scene(
        &self,
        map_name: &str,
    ) -> Result<Arc<NativeMapScene>, DomainError> {
        let cache_key = map_name.to_ascii_lowercase();
        let store = self.asset_store().await?;
        if let Some(cached) = self.cached_native_map(&cache_key).await {
            return Ok(cached);
        }
        let _generation = self.native_map_generation.lock().await;
        if let Some(cached) = self.cached_native_map(&cache_key).await {
            return Ok(cached);
        }
        let load_store = Arc::clone(&store);
        let name = map_name.to_owned();
        let scene = tokio::task::spawn_blocking(move || {
            let sources = load_store
                .map_scene_sources(&name)
                .map_err(map_source_asset_error)?;
            load_native_map_scene(&sources).map_err(map_source_asset_error)
        })
        .await
        .map_err(|error| DomainError::Internal(format!("native map scene task failed: {error}")))??;
        let scene = Arc::new(scene);
        self.cache_native_map(cache_key, &store, Arc::clone(&scene))
            .await;
        Ok(scene)
    }

    /// Loads real CS2 agent models, third-person weapons, and Animgraph2 clips directly from
    /// `pak01_dir.vpk` into a cached in-memory [`NativeActorPack`] for the native Vulkan renderer.
    /// Invalidated automatically if the CS2 installation root changes.
    ///
    /// # Errors
    /// Fails when the CS2 installation or `pak01_dir.vpk` cannot be opened or decoded.
    pub async fn load_native_actor_pack(&self) -> Result<Arc<NativeActorPack>, DomainError> {
        let store = self.asset_store().await?;
        if let Some(cached) = self.cached_native_actor_pack().await {
            return Ok(cached);
        }
        let _generation = self.native_actor_generation.lock().await;
        if let Some(cached) = self.cached_native_actor_pack().await {
            return Ok(cached);
        }
        let load_store = Arc::clone(&store);
        let pack = tokio::task::spawn_blocking(move || {
            load_store
                .load_native_actor_pack()
                .map_err(map_source_asset_error)
        })
        .await
        .map_err(|error| DomainError::Internal(format!("native actor pack task failed: {error}")))??;
        let pack = Arc::new(pack);
        self.cache_native_actor_pack(&store, Arc::clone(&pack)).await;
        Ok(pack)
    }

    /// Loads real CS2 smoke, fire, explosion, spark, and decal sprite sheets directly from
    /// `pak01_dir.vpk` into a cached in-memory [`NativeUtilitySprites`] for the native Vulkan
    /// renderer. Invalidated automatically if the CS2 installation root changes.
    ///
    /// # Errors
    /// Fails when the CS2 installation or `pak01_dir.vpk` cannot be opened or decoded.
    pub async fn load_native_utility_sprites(&self) -> Result<Arc<NativeUtilitySprites>, DomainError> {
        let store = self.asset_store().await?;
        if let Some(cached) = self.cached_native_utility_sprites().await {
            return Ok(cached);
        }
        let _generation = self.native_sprites_generation.lock().await;
        if let Some(cached) = self.cached_native_utility_sprites().await {
            return Ok(cached);
        }
        let load_store = Arc::clone(&store);
        let sprites = tokio::task::spawn_blocking(move || {
            load_store
                .load_native_utility_sprites()
                .map_err(map_source_asset_error)
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("native utility sprites task failed: {error}"))
        })??;
        let sprites = Arc::new(sprites);
        self.cache_native_utility_sprites(&store, Arc::clone(&sprites))
            .await;
        Ok(sprites)
    }

    /// Returns a shared handle to the open [`Cs2AssetStore`] so the native Vulkan renderer
    /// can load custom agents, gloves, weapon finishes, stickers, charms, and first-person
    /// viewmodels directly from VPK on cache miss.
    ///
    /// # Errors
    /// Fails when the CS2 installation cannot be resolved or opened.
    pub async fn native_asset_store(&self) -> Result<Arc<Cs2AssetStore>, DomainError> {
        self.asset_store().await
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
        cache.native_maps.clear();
        cache.native_map_order.clear();
        cache.native_actor_pack = None;
        cache.native_utility_sprites = None;
        Ok(store)
    }

    async fn cached_native_map(&self, map_name: &str) -> Option<Arc<NativeMapScene>> {
        let mut cache = self.cache.write().await;
        let scene = cache.native_maps.get(map_name).cloned()?;
        cache.native_map_order.retain(|candidate| candidate != map_name);
        cache.native_map_order.push_back(map_name.to_owned());
        Some(scene)
    }

    async fn cache_native_map(
        &self,
        map_name: String,
        store: &Arc<Cs2AssetStore>,
        scene: Arc<NativeMapScene>,
    ) {
        let mut cache = self.cache.write().await;
        if cache
            .store
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, store))
        {
            return;
        }
        cache.native_map_order.retain(|candidate| candidate != &map_name);
        while cache.native_maps.len() >= MAXIMUM_CACHED_NATIVE_MAPS {
            let Some(oldest) = cache.native_map_order.pop_front() else {
                break;
            };
            cache.native_maps.remove(&oldest);
        }
        cache.native_map_order.push_back(map_name.clone());
        cache.native_maps.insert(map_name, scene);
    }

    async fn cached_native_actor_pack(&self) -> Option<Arc<NativeActorPack>> {
        self.cache.read().await.native_actor_pack.clone()
    }

    async fn cache_native_actor_pack(
        &self,
        store: &Arc<Cs2AssetStore>,
        pack: Arc<NativeActorPack>,
    ) {
        let mut cache = self.cache.write().await;
        if cache
            .store
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, store))
        {
            return;
        }
        cache.native_actor_pack = Some(pack);
    }

    async fn cached_native_utility_sprites(&self) -> Option<Arc<NativeUtilitySprites>> {
        self.cache.read().await.native_utility_sprites.clone()
    }

    async fn cache_native_utility_sprites(
        &self,
        store: &Arc<Cs2AssetStore>,
        sprites: Arc<NativeUtilitySprites>,
    ) {
        let mut cache = self.cache.write().await;
        if cache
            .store
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, store))
        {
            return;
        }
        cache.native_utility_sprites = Some(sprites);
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
    async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError> {
        let root = self.map_cache_root.clone();
        tokio::task::spawn_blocking(move || cache::cache_contents(&root, false))
            .await
            .map_err(|error| DomainError::Internal(format!("map cache task failed: {error}")))?
    }

    async fn clear_map_geometry_cache(&self) -> Result<(), DomainError> {
        let geometry = Arc::clone(&self.geometry_generation).lock_owned().await;
        *self.camera_geometry.lock().await = None;
        let root = self.map_cache_root.clone();
        tokio::task::spawn_blocking(move || {
            let _generation = geometry;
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
}
