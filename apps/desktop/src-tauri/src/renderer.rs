//! Tauri command bridge driving the dedicated offscreen Rust Vulkan `wgpu` 3D renderer
//! with independent multi-viewport sessions sharing one GPU map & actor scene.

#![allow(clippy::needless_pass_by_value)]

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use tauri::State;
use tokio::sync::{Mutex as AsyncMutex, OnceCell};
use uuid::Uuid;
use vibe_cs_renderer::{
    CameraInput, NativeViewportHost, RenderQuality, RendererInfo, SceneFrameSnapshot,
    replay_store::{NativeReplayStore, ReplayPlaybackControl, ReplaySupplements},
};
use vibe_cs_runtime::RuntimeSourceAssetPort;

use crate::{
    ReplayBytesSource,
    surface_hwnd::{SurfaceBounds, SurfaceHwndRegistry},
};

#[derive(Debug, Default)]
pub(crate) struct NativeRendererState {
    host: Mutex<Option<Arc<NativeViewportHost>>>,
    surfaces: SurfaceHwndRegistry,
    source_assets: OnceCell<Arc<RuntimeSourceAssetPort>>,
    replay_source: OnceCell<ReplayBytesSource>,
    replay_loads: Mutex<HashMap<String, Arc<()>>>,
    load_lock: AsyncMutex<()>,
    surface_sync: AsyncMutex<()>,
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

    pub(crate) fn initialize(&self, cache_dir: PathBuf) -> Result<(), String> {
        let host = Arc::new(
            NativeViewportHost::new(Some(cache_dir))
                .map_err(|e| format!("failed to initialize native wgpu renderer: {e}"))?,
        );
        let info = host.info();
        tracing::info!(
            adapter = %info.adapter_name,
            backend = %info.backend,
            pipeline_cache = info.has_pipeline_cache,
            compile_ms = format!("{:.1}", info.pipeline_compile_ms),
            "initialized offscreen native wgpu renderer"
        );
        if let Ok(mut guard) = self.host.lock() {
            *guard = Some(host);
        }
        Ok(())
    }

    pub(crate) fn reposition_surfaces(&self) {
        self.surfaces.reposition_all_on_ui_thread();
    }

    pub(crate) fn shutdown(&self) {
        let viewport_ids = self.surfaces.take_all_viewport_ids();
        if let Ok(guard) = self.host.lock()
            && let Some(host) = guard.as_ref()
        {
            for id in &viewport_ids {
                host.detach_surface(id.clone());
            }
        }
        for id in &viewport_ids {
            self.surfaces.destroy_surface(None, id);
        }
        if let Ok(mut guard) = self.host.lock() {
            let _ = guard.take();
        }
    }

    fn host(&self) -> Result<Arc<NativeViewportHost>, String> {
        self.host
            .lock()
            .map_err(|_| "native renderer lock poisoned".to_owned())?
            .clone()
            .ok_or_else(|| "native 3D renderer is not initialized".to_owned())
    }

    fn source_assets(&self) -> Result<Arc<RuntimeSourceAssetPort>, String> {
        self.source_assets
            .get()
            .cloned()
            .ok_or_else(|| "source asset store is not initialized".to_owned())
    }
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ReplaySourceRef {
    Demo { demo_id: Uuid },
    Run { run_id: Uuid },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReplayLoadedInfo {
    start_tick: f64,
    end_tick: f64,
    tick_rate: f64,
    frame_count: usize,
}

#[tauri::command]
pub(crate) fn scene3d_info(state: State<'_, NativeRendererState>) -> Result<RendererInfo, String> {
    Ok(state.host()?.info())
}

#[tauri::command]
pub(crate) fn scene3d_create_viewport(
    viewport_id: String,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.host()?.create_viewport(viewport_id);
    Ok(())
}

#[tauri::command]
pub(crate) async fn scene3d_destroy_viewport(
    viewport_id: String,
    window: tauri::WebviewWindow,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    let _sync = state.surface_sync.lock().await;
    let host = state.host()?;
    state
        .replay_loads
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&viewport_id);
    let detach_host = Arc::clone(&host);
    let id = viewport_id.clone();
    tokio::task::spawn_blocking(move || detach_host.detach_surface(id))
        .await
        .map_err(|e| e.to_string())?;
    state.surfaces.destroy_surface(Some(&window), &viewport_id);
    host.destroy_viewport(viewport_id);
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn scene3d_sync_surface(
    viewport_id: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    visible: bool,
    occluders: Vec<[i32; 4]>,
    window: tauri::WebviewWindow,
    state: State<'_, NativeRendererState>,
) -> Result<bool, String> {
    let _sync = state.surface_sync.lock().await;
    let bounds = SurfaceBounds {
        x,
        y,
        width,
        height,
        visible,
    };
    let synced = match state
        .surfaces
        .sync_surface(&window, &viewport_id, bounds, occluders)
    {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(viewport_id = %viewport_id, error = %err, "scene3d_sync_surface failed to sync Win32 HWND");
            return Err(err);
        }
    };
    let Some((raw_hwnd, newly_created)) = synced else {
        return Ok(false);
    };
    let host = state.host()?;
    let size = (visible && width >= 2 && height >= 2)
        .then_some((width.cast_unsigned(), height.cast_unsigned()));
    if newly_created {
        let attach_vp = viewport_id.clone();
        let w = width.max(2).cast_unsigned();
        let h = height.max(2).cast_unsigned();
        let attach_host = Arc::clone(&host);
        let res = tokio::task::spawn_blocking(move || {
            attach_host.attach_surface(attach_vp, raw_hwnd, w, h)
        })
        .await
        .map_err(|e| format!("attach surface task panicked: {e}"))?;
        if let Err(err) = res {
            tracing::warn!(viewport_id = %viewport_id, error = %err, "scene3d_sync_surface failed to attach native wgpu swapchain");
            state.surfaces.destroy_surface(Some(&window), &viewport_id);
            return Err(err);
        }
    }
    host.set_surface_size(viewport_id, size);
    Ok(size.is_some())
}

#[tauri::command]
pub(crate) async fn scene3d_load_replay(
    viewport_id: String,
    source: ReplaySourceRef,
    supplements: ReplaySupplements,
    state: State<'_, NativeRendererState>,
) -> Result<ReplayLoadedInfo, String> {
    let host = state.host()?;
    let replay_source = state
        .replay_source
        .get()
        .ok_or("replay source is not initialized")?;
    let request = Arc::new(());
    state
        .replay_loads
        .lock()
        .map_err(|e| e.to_string())?
        .insert(viewport_id.clone(), Arc::clone(&request));
    let store = async {
        let bytes = replay_source.fetch(source).await?;
        tokio::task::spawn_blocking(move || NativeReplayStore::from_arpl_bytes(&bytes, supplements))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }
    .await;
    let mut loads = state.replay_loads.lock().map_err(|e| e.to_string())?;
    if !loads
        .get(&viewport_id)
        .is_some_and(|active| Arc::ptr_eq(active, &request))
    {
        return Err("replay load was superseded".to_owned());
    }
    loads.remove(&viewport_id);
    let store = store?;
    let (start_tick, end_tick) = store.tick_bounds();
    let info = ReplayLoadedInfo {
        start_tick,
        end_tick,
        tick_rate: store.tick_rate(),
        frame_count: store.frame_count(),
    };
    host.load_replay(viewport_id, Arc::new(store))?;
    Ok(info)
}

#[tauri::command]
pub(crate) fn scene3d_set_replay_control(
    viewport_id: String,
    control: ReplayPlaybackControl,
    width: Option<u32>,
    height: Option<u32>,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    let host = state.host()?;
    if let Some(size) = width.zip(height).filter(|&(w, h)| w >= 2 && h >= 2) {
        host.set_surface_size(viewport_id.clone(), Some(size));
    }
    host.set_replay_control(viewport_id, control)
}

#[tauri::command]
pub(crate) fn scene3d_unload_replay(
    viewport_id: String,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    let mut loads = state.replay_loads.lock().map_err(|e| e.to_string())?;
    loads.remove(&viewport_id);
    state.host()?.unload_replay(viewport_id)
}

#[tauri::command(async)]
pub(crate) fn scene3d_present_frame(
    viewport_id: String,
    width: u32,
    height: u32,
    snapshot: Option<SceneFrameSnapshot>,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    if state.surfaces.get_hwnd(&viewport_id).is_none() {
        return Err(format!(
            "viewport '{viewport_id}' has no active surface HWND"
        ));
    }
    let host = state.host()?;
    if let Some(snap) = snapshot {
        host.set_snapshot(viewport_id.clone(), snap);
    }
    // Coalesced latest-request mailbox: returns once the render thread is woken, never waiting
    // for GPU submission or swapchain presentation (snapshots stay on the ordered channel).
    host.enqueue_present(&viewport_id, width, height).inspect_err(|err| {
        tracing::warn!(viewport_id = %viewport_id, width, height, error = %err, "scene3d_present_frame failed");
    })
}

#[tauri::command]
pub(crate) async fn scene3d_render_frame(
    viewport_id: String,
    width: u32,
    height: u32,
    snapshot: Option<SceneFrameSnapshot>,
    state: State<'_, NativeRendererState>,
) -> Result<tauri::ipc::Response, String> {
    let host = state.host()?;
    if let Some(snap) = snapshot {
        host.set_snapshot(viewport_id.clone(), snap);
    }
    let packet = tokio::task::spawn_blocking(move || host.render_frame(viewport_id, width, height))
        .await
        .map_err(|e| format!("render frame task panicked: {e}"))??;
    Ok(tauri::ipc::Response::new(packet))
}

#[tauri::command]
pub(crate) async fn scene3d_load_map(
    map_name: String,
    state: State<'_, NativeRendererState>,
) -> Result<f64, String> {
    let _load_guard = state.load_lock.lock().await;
    let host = state.host()?;
    if host.info().loaded_map.as_deref() == Some(map_name.as_str()) {
        return Ok(0.0);
    }
    let started = std::time::Instant::now();
    tracing::info!(map = %map_name, "loading native 3D map directly from CS2 VPK");
    let source_assets = state.source_assets()?;
    let need_actors = !host.has_actors();
    let need_sprites = !host.has_sprites();
    let need_store = !host.has_asset_store();
    let (scene_res, actors_res, sprites_res, store_res) = tokio::join!(
        source_assets.load_native_map_scene(&map_name),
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
    let scene = scene_res.map_err(|e| {
        tracing::error!(map = %map_name, error = %e, "failed to load native 3D map from VPK");
        e.to_string()
    })?;
    let parse_ms = started.elapsed().as_secs_f64() * 1000.0;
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
                match tokio::task::spawn_blocking(move || host_for_actors.load_actors(pack)).await {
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
    let map_for_log = map_name.clone();
    let upload_ms = tokio::task::spawn_blocking(move || host.load_map(map_name, scene))
        .await
        .map_err(|e| format!("map upload task panicked: {e}"))??;
    tracing::info!(
        map = %map_for_log,
        vpk_parse_ms = format!("{parse_ms:.1}"),
        gpu_upload_ms = format!("{upload_ms:.1}"),
        "native 3D map ready on GPU"
    );
    Ok(upload_ms)
}

#[tauri::command]
pub(crate) fn scene3d_unload_map(state: State<'_, NativeRendererState>) -> Result<(), String> {
    state.host()?.unload_map();
    Ok(())
}

#[tauri::command]
pub(crate) fn scene3d_camera_input(
    viewport_id: String,
    input: CameraInput,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.host()?.send_camera_input(viewport_id, input);
    Ok(())
}

#[tauri::command]
pub(crate) fn scene3d_set_quality(
    viewport_id: String,
    quality: RenderQuality,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.host()?.set_quality(viewport_id, quality);
    Ok(())
}

#[tauri::command]
pub(crate) fn scene3d_pick_player(
    viewport_id: String,
    u: f32,
    v: f32,
    state: State<'_, NativeRendererState>,
) -> Result<Option<String>, String> {
    Ok(state.host()?.pick_player(viewport_id, u, v))
}
