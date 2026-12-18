mod cache;
mod geometry;
mod native_cache;
mod radar;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Weak},
};

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock};
use vibe_cs_application::{MapGeometryCacheSummary, RadarOverviewData, SourceAssetPort};
use vibe_cs_domain::DomainError;
use vibe_cs_integrations::discover_paths;
use vibe_cs_source_assets::{
    Cs2AssetStore, NativeActorPack, NativeMapScene, NativeUtilitySprites,
    load_native_map_scene_with_store,
};

use radar::{extract_radar_overview, installation_root_from_executable, map_source_asset_error};

const MAXIMUM_CACHED_RADARS: usize = 16;
const MAXIMUM_RADAR_CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
struct CachedCameraGeometry {
    key: String,
    geometry: Arc<crate::CameraGeometry>,
}

#[derive(Debug, Default)]
struct AssetStoreCache {
    installation_root: Option<PathBuf>,
    store: Option<Arc<Cs2AssetStore>>,
    radars: HashMap<String, RadarOverviewData>,
    radar_order: VecDeque<String>,
    radar_bytes: usize,
    /// Weak handles only: a ~1.2 GiB [`NativeMapScene`] lives exactly as long as some caller (GPU
    /// upload, disk-cache writer) still holds its `Arc`, so concurrent loads share one allocation and
    /// the CPU copy is freed the moment the upload finishes. Revisits reload from `native_cache`.
    native_maps: HashMap<String, Weak<NativeMapScene>>,
    native_actor_pack: Weak<NativeActorPack>,
    native_utility_sprites: Weak<NativeUtilitySprites>,
}

#[derive(Debug, Clone)]
pub struct RuntimeSourceAssetPort {
    storage: vibe_cs_storage::Storage,
    cache: Arc<RwLock<AssetStoreCache>>,
    store_generation: Arc<Mutex<()>>,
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
            store_generation: Arc::new(Mutex::new(())),
            radar_generation: Arc::new(Mutex::new(())),
            native_map_generation: Arc::new(Mutex::new(())),
            native_actor_generation: Arc::new(Mutex::new(())),
            native_sprites_generation: Arc::new(Mutex::new(())),
            map_cache_root,
            geometry_generation: Arc::new(Mutex::new(())),
            camera_geometry: Arc::new(Mutex::new(None)),
        }
    }

    /// Read the same display setting that CS2 loads from its isolated recording profile.
    pub async fn preview_gamma(&self) -> Option<f32> {
        let config = self.storage.get_config().await.ok()?.unwrap_or_default();
        tokio::task::spawn_blocking(move || {
            let steam = discover_paths(&config).steam?;
            let source = vibe_cs_integrations::discover_active_cs2_user_config(&steam).ok()?;
            crate::hlae_session::read_display_gamma(&source)
        })
        .await
        .ok()
        .flatten()
    }

    /// Assembles a map directly from its locally installed CS2 VPK archives into a cached
    /// in-memory [`NativeMapScene`] for the native `wgpu` renderer (zero serialization).
    /// Only weakly cached: concurrent callers share a live scene, and once every `Arc` is dropped
    /// (after GPU upload) the CPU copy is released; invalidated if the CS2 installation root changes.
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
        let cache_root = self.map_cache_root.clone();
        let (scene, miss_persist) = tokio::task::spawn_blocking(move || {
            let sources = load_store
                .map_scene_sources(&name)
                .map_err(map_source_asset_error)?;
            let cache_path = native_cache::map_cache_path(&cache_root, &sources.map_name);
            let fingerprints = native_cache::fingerprint_files(sources.files());
            native_cache::load_or_build_with_cache(
                cache_path,
                fingerprints,
                &sources.map_name,
                || {
                    load_native_map_scene_with_store(&load_store, &sources)
                        .map_err(map_source_asset_error)
                },
            )
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("native map scene task failed: {error}"))
        })??;
        let scene = Arc::new(scene);
        if let Some((cache_path, fp)) = miss_persist {
            native_cache::spawn_save_cached(cache_path, fp, Arc::clone(&scene), "map");
        }
        self.cache_native_map(cache_key, &store, &scene).await;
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
        let cache_root = self.map_cache_root.clone();
        let (pack, miss_persist) = tokio::task::spawn_blocking(move || {
            let cache_path = native_cache::actor_pack_cache_path(&cache_root);
            let fingerprints = native_cache::fingerprint_game_and_core(&load_store);
            native_cache::load_or_build_with_cache(cache_path, fingerprints, "actor-pack", || {
                load_store
                    .load_native_actor_pack()
                    .map_err(map_source_asset_error)
            })
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("native actor pack task failed: {error}"))
        })??;
        let pack = Arc::new(pack);
        if let Some((cache_path, fp)) = miss_persist {
            native_cache::spawn_save_cached(cache_path, fp, Arc::clone(&pack), "actors");
        }
        self.cache_native_actor_pack(&store, &pack).await;
        Ok(pack)
    }

    /// Loads real CS2 smoke, fire, explosion, spark, and decal sprite sheets directly from
    /// `pak01_dir.vpk` into a cached in-memory [`NativeUtilitySprites`] for the native Vulkan
    /// renderer. Invalidated automatically if the CS2 installation root changes.
    ///
    /// # Errors
    /// Fails when the CS2 installation or `pak01_dir.vpk` cannot be opened or decoded.
    pub async fn load_native_utility_sprites(
        &self,
    ) -> Result<Arc<NativeUtilitySprites>, DomainError> {
        let store = self.asset_store().await?;
        if let Some(cached) = self.cached_native_utility_sprites().await {
            return Ok(cached);
        }
        let _generation = self.native_sprites_generation.lock().await;
        if let Some(cached) = self.cached_native_utility_sprites().await {
            return Ok(cached);
        }
        let load_store = Arc::clone(&store);
        let cache_root = self.map_cache_root.clone();
        let (sprites, miss_persist) = tokio::task::spawn_blocking(move || {
            let cache_path = native_cache::utility_sprites_cache_path(&cache_root);
            let fingerprints = native_cache::fingerprint_game_and_core(&load_store);
            native_cache::load_or_build_with_cache(
                cache_path,
                fingerprints,
                "utility-sprites",
                || {
                    load_store
                        .load_native_utility_sprites()
                        .map_err(map_source_asset_error)
                },
            )
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("native utility sprites task failed: {error}"))
        })??;
        let sprites = Arc::new(sprites);
        if let Some((cache_path, fp)) = miss_persist {
            native_cache::spawn_save_cached(cache_path, fp, Arc::clone(&sprites), "sprites");
        }
        self.cache_native_utility_sprites(&store, &sprites).await;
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

        // Parallel map, actor, and sprite loads must all observe the same
        // store. Publishing another store would evict the first caller's data.
        let _open = self.store_generation.lock().await;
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
        cache.native_actor_pack = Weak::new();
        cache.native_utility_sprites = Weak::new();
        Ok(store)
    }

    async fn cached_native_map(&self, map_name: &str) -> Option<Arc<NativeMapScene>> {
        self.cache.read().await.native_maps.get(map_name)?.upgrade()
    }

    async fn cache_native_map(
        &self,
        map_name: String,
        store: &Arc<Cs2AssetStore>,
        scene: &Arc<NativeMapScene>,
    ) {
        let mut cache = self.cache.write().await;
        if cache
            .store
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, store))
        {
            return;
        }
        cache.native_maps.retain(|_, live| live.strong_count() > 0);
        cache.native_maps.insert(map_name, Arc::downgrade(scene));
    }

    async fn cached_native_actor_pack(&self) -> Option<Arc<NativeActorPack>> {
        self.cache.read().await.native_actor_pack.upgrade()
    }

    async fn cache_native_actor_pack(
        &self,
        store: &Arc<Cs2AssetStore>,
        pack: &Arc<NativeActorPack>,
    ) {
        let mut cache = self.cache.write().await;
        if cache
            .store
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, store))
        {
            return;
        }
        cache.native_actor_pack = Arc::downgrade(pack);
    }

    async fn cached_native_utility_sprites(&self) -> Option<Arc<NativeUtilitySprites>> {
        self.cache.read().await.native_utility_sprites.upgrade()
    }

    async fn cache_native_utility_sprites(
        &self,
        store: &Arc<Cs2AssetStore>,
        sprites: &Arc<NativeUtilitySprites>,
    ) {
        let mut cache = self.cache.write().await;
        if cache
            .store
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, store))
        {
            return;
        }
        cache.native_utility_sprites = Arc::downgrade(sprites);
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
