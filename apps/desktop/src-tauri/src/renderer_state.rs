//! Shared async-initialized state for the desktop's offscreen native `wgpu` 3D renderer.
//!
//! Vulkan device creation, NGX/DLSS probing, and pipeline compilation run on a background task
//! after the main window is shown so desktop startup stays instant; any `scene3d_*` command that
//! arrives during warmup seamlessly awaits the single in-flight initialization.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio::sync::{Mutex as AsyncMutex, OnceCell};
use vibe_cs_renderer::NativeViewportHost;
use vibe_cs_runtime::RuntimeSourceAssetPort;

use crate::{ReplayBytesSource, surface_hwnd::SurfaceHwndRegistry};

type HostSlot = Mutex<Option<Arc<NativeViewportHost>>>;

#[derive(Debug, Default)]
pub(crate) struct NativeRendererState {
    host_slot: Arc<OnceCell<Result<HostSlot, String>>>,
    shutting_down: Arc<AtomicBool>,
    cache_dir: OnceCell<PathBuf>,
    pub(crate) surfaces: SurfaceHwndRegistry,
    source_assets: OnceCell<Arc<RuntimeSourceAssetPort>>,
    pub(crate) replay_source: OnceCell<ReplayBytesSource>,
    pub(crate) replay_loads: Mutex<HashMap<String, Arc<()>>>,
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

    /// Starts Vulkan/NGX/pipeline initialization in the background after the main window opens.
    pub(crate) fn start_background_init(&self, cache_dir: PathBuf) {
        let _ = self.cache_dir.set(cache_dir.clone());
        let slot = Arc::clone(&self.host_slot);
        let shutting_down = Arc::clone(&self.shutting_down);
        tauri::async_runtime::spawn(async move {
            if let Err(error) = init_host_slot(slot, shutting_down, Some(cache_dir)).await {
                tracing::error!(%error, "native wgpu renderer failed to initialize");
            }
        });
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
