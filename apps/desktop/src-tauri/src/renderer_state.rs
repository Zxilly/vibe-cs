//! Shared async-initialized state for the desktop's offscreen native `wgpu` 3D renderer.
//!
//! Vulkan device creation, NGX/DLSS probing, and pipeline compilation run on a background task
//! after the main window is shown so desktop startup stays instant; any `scene3d_*` command that
//! arrives during warmup seamlessly awaits the single in-flight initialization.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::body::Bytes;
use tokio::sync::{Mutex as AsyncMutex, OnceCell};
use vibe_cs_renderer::{
    NativeViewportHost,
    replay_store::{NativeReplayData, NativeReplayStore},
};
use vibe_cs_runtime::RuntimeSourceAssetPort;

use crate::{ReplayBytesSource, surface_hwnd::SurfaceHwndRegistry};

/// Keeps request identity during loading. A loaded viewport belongs to the
/// renderer. Dropping it must also release its match, even during a page reload.
#[derive(Debug)]
pub(crate) enum ReplaySlot {
    Loading(Arc<()>),
    Ready(Weak<NativeReplayStore>),
}

type HostSlot = Mutex<Option<Arc<NativeViewportHost>>>;

#[derive(Debug)]
struct ReplayEntry {
    bytes: Bytes,
    data: Arc<NativeReplayData>,
}

#[derive(Debug, Default)]
pub(crate) struct NativeRendererState {
    host_slot: Arc<OnceCell<Result<HostSlot, String>>>,
    shutting_down: Arc<AtomicBool>,
    cache_dir: OnceCell<PathBuf>,
    pub(crate) surfaces: SurfaceHwndRegistry,
    pub(crate) viewports: Mutex<HashSet<String>>,
    source_assets: OnceCell<Arc<RuntimeSourceAssetPort>>,
    pub(crate) replay_source: OnceCell<ReplayBytesSource>,
    replay_entry: AsyncMutex<Option<ReplayEntry>>,
    pub(crate) replay_loads: Mutex<HashMap<String, ReplaySlot>>,
    scene_assets_lock: AsyncMutex<()>,
    pub(crate) load_lock: AsyncMutex<()>,
    pub(crate) surface_sync: AsyncMutex<()>,
}

async fn init_host_slot(
    slot: Arc<OnceCell<Result<HostSlot, String>>>,
    shutting_down: Arc<AtomicBool>,
    cache_dir: Option<PathBuf>,
) -> Result<Arc<NativeViewportHost>, String> {
    let result = slot
        .get_or_init(|| async move {
            let started = std::time::Instant::now();
            let created = tokio::task::spawn_blocking(move || NativeViewportHost::new(cache_dir))
                .await
                .map_err(|e| format!("native wgpu renderer init task panicked: {e}"))?
                .map_err(|e| format!("failed to initialize native wgpu renderer: {e}"))?;
            if shutting_down.load(Ordering::SeqCst) {
                drop(created);
                return Ok(Mutex::new(None));
            }
            let host = Arc::new(created);
            let info = host.info();
            tracing::info!(
                adapter = %info.adapter_name,
                backend = %info.backend,
                pipeline_cache = info.has_pipeline_cache,
                compile_ms = format!("{:.1}", info.pipeline_compile_ms),
                total_init_ms = format!("{:.1}", started.elapsed().as_secs_f64() * 1000.0),
                "initialized offscreen native wgpu renderer"
            );
            Ok(Mutex::new(Some(host)))
        })
        .await;
    match result {
        Ok(guard_slot) => guard_slot
            .lock()
            .map_err(|_| "native renderer lock poisoned".to_owned())?
            .clone()
            .ok_or_else(|| "native 3D renderer has shut down".to_owned()),
        Err(err) => Err(err.clone()),
    }
}

impl NativeRendererState {
    /// The application returns a shared Bytes allocation on cache hits.
    /// Share the last decode across shot switches. The previous shot may
    /// unload before its replacement has requested the same match.
    pub(crate) async fn replay_data(&self, bytes: Bytes) -> Result<Arc<NativeReplayData>, String> {
        let mut entry = self.replay_entry.lock().await;
        if let Some(previous) = entry.as_ref()
            && std::ptr::eq(previous.bytes.as_ref(), bytes.as_ref())
        {
            return Ok(Arc::clone(&previous.data));
        }
        let source = bytes.clone();
        let data = tokio::task::spawn_blocking(move || NativeReplayData::decode(&source))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let data = Arc::new(data);
        if !self.viewports.lock().map_err(|e| e.to_string())?.is_empty() {
            *entry = Some(ReplayEntry {
                bytes,
                data: Arc::clone(&data),
            });
        }
        Ok(data)
    }

    pub(crate) async fn release_idle_replay(&self) -> Result<(), String> {
        let mut entry = self.replay_entry.lock().await;
        if self.viewports.lock().map_err(|e| e.to_string())?.is_empty() {
            *entry = None;
        }
        Ok(())
    }

    pub(crate) fn new() -> Self {
        Self {
            surfaces: SurfaceHwndRegistry::new(),
            ..Self::default()
        }
    }

    pub(crate) fn set_source_assets(&self, port: Arc<RuntimeSourceAssetPort>) {
        let _ = self.source_assets.set(port);
    }

    pub(crate) fn set_replay_source(&self, source: ReplayBytesSource) {
        let _ = self.replay_source.set(source);
    }

    pub(crate) fn set_cache_dir(&self, cache_dir: PathBuf) {
        let _ = self.cache_dir.set(cache_dir);
    }

    /// Cold startup and the first map share a single upload. The independent
    /// map read and replay decode can proceed while the device is compiling.
    pub(crate) async fn ensure_scene_host(&self) -> Result<Arc<NativeViewportHost>, String> {
        let _guard = self.scene_assets_lock.lock().await;
        let current = self.try_host();
        let source_assets = self.source_assets()?;
        let need_actors = current.as_ref().is_none_or(|host| !host.has_actors());
        let need_sprites = current.as_ref().is_none_or(|host| !host.has_sprites());
        let need_store = current.as_ref().is_none_or(|host| !host.has_asset_store());
        // Reading the map and actor assets from disk does not require a GPU.
        // Overlap those reads with device creation and pipeline compilation.
        let (host, actors_res, sprites_res, store_res) = tokio::join!(
            self.ensure_host(),
            async {
                if need_actors {
                    Some(source_assets.load_native_actor_pack().await)
                } else {
                    None
                }
            },
            async {
                if need_sprites {
                    Some(source_assets.load_native_utility_sprites().await)
                } else {
                    None
                }
            },
            async {
                if need_store {
                    Some(source_assets.native_asset_store().await)
                } else {
                    None
                }
            },
        );
        let host = host?;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err("native 3D renderer has shut down".into());
        }
        if let Some(store_res) = store_res {
            match store_res {
                Ok(store) => host.set_asset_store(store),
                Err(e) => {
                    tracing::warn!(error = %e, "failed to attach CS2 asset store for on-demand cosmetics");
                }
            }
        }
        if let Some(sprites_res) = sprites_res {
            match sprites_res {
                Ok(sprites) => {
                    let host_for_sprites = Arc::clone(&host);
                    match tokio::task::spawn_blocking(move || {
                        host_for_sprites.load_utility_sprites(sprites)
                    })
                    .await
                    {
                        Ok(Ok(())) => {
                            tracing::info!("native CS2 utility & combat FX sprites ready on GPU");
                        }
                        Ok(Err(e)) => {
                            tracing::warn!(error = %e, "failed to upload CS2 utility sprites to GPU");
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "utility sprites GPU upload task panicked");
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "failed to load CS2 utility sprites from VPK; using procedural fallback");
                }
            }
        }
        if let Some(actors_res) = actors_res {
            match actors_res {
                Ok(pack) => {
                    let host_for_actors = Arc::clone(&host);
                    match tokio::task::spawn_blocking(move || host_for_actors.load_actors(pack))
                        .await
                    {
                        Ok(Ok(ms)) => {
                            tracing::info!(
                                upload_ms = format!("{ms:.1}"),
                                "native CS2 skinned agents & weapons ready on GPU"
                            );
                        }
                        Ok(Err(e)) => {
                            tracing::warn!(error = %e, "failed to upload CS2 actor pack to GPU");
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "actor pack GPU upload task panicked");
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "failed to load CS2 actor pack from VPK; using fallback silhouettes");
                }
            }
        }
        Ok(host)
    }

    pub(crate) fn reposition_surfaces(&self) {
        self.surfaces.reposition_all_on_ui_thread();
    }

    pub(crate) fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let viewport_ids = self.surfaces.take_all_viewport_ids();
        if let Some(Ok(slot)) = self.host_slot.get()
            && let Ok(mut guard) = slot.lock()
        {
            if let Some(host) = guard.as_ref() {
                for id in &viewport_ids {
                    host.detach_surface(id.clone());
                }
            }
            let _ = guard.take();
        }
        for id in &viewport_ids {
            self.surfaces.destroy_surface(None, id);
        }
    }

    pub(crate) fn try_host(&self) -> Option<Arc<NativeViewportHost>> {
        let Ok(slot) = self.host_slot.get()? else {
            return None;
        };
        slot.lock().ok()?.clone()
    }

    pub(crate) async fn ensure_host(&self) -> Result<Arc<NativeViewportHost>, String> {
        if let Some(host) = self.try_host() {
            return Ok(host);
        }
        init_host_slot(
            Arc::clone(&self.host_slot),
            Arc::clone(&self.shutting_down),
            self.cache_dir.get().cloned(),
        )
        .await
    }

    pub(crate) fn source_assets(&self) -> Result<Arc<RuntimeSourceAssetPort>, String> {
        self.source_assets
            .get()
            .cloned()
            .ok_or_else(|| "source asset store is not initialized".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_cs_renderer::replay_store::{NativeReplayStore, ReplaySupplements};

    #[tokio::test]
    async fn concurrent_shots_share_one_decode_and_release_the_match() {
        let state = NativeRendererState::new();
        state.viewports.lock().unwrap().insert("monitor".into());
        let bytes = Bytes::from_static(include_bytes!(
            "../../../web/src/data/test/fixtures/replay-v18.bin"
        ));
        let (first, next) = tokio::join!(
            state.replay_data(bytes.clone()),
            state.replay_data(bytes.clone())
        );
        let (first, next) = (first.unwrap(), next.unwrap());
        assert!(Arc::ptr_eq(&first, &next));
        let previous = Arc::downgrade(&first);
        let viewport = NativeReplayStore::new(first, ReplaySupplements::default()).unwrap();
        drop(next);
        drop(viewport);
        state.release_idle_replay().await.unwrap();
        // A different range of the same backing buffer must be revalidated.
        assert!(
            state
                .replay_data(bytes.slice(..bytes.len() - 1))
                .await
                .is_err()
        );
        let reused = state.replay_data(bytes).await.unwrap();
        assert!(Arc::ptr_eq(&previous.upgrade().unwrap(), &reused));
        drop(reused);
        state.viewports.lock().unwrap().clear();
        state.release_idle_replay().await.unwrap();
        assert!(previous.upgrade().is_none());
    }
}
