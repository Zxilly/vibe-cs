//! Tauri command bridge driving the dedicated offscreen Rust Vulkan `wgpu` 3D renderer
//! with independent multi-viewport sessions sharing one GPU map & actor scene.

#![allow(clippy::needless_pass_by_value)]

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{Manager, State};
use uuid::Uuid;
use vibe_cs_renderer::{
    CameraInput, RenderQuality, RendererInfo, SceneFrameSnapshot,
    replay_store::{NativeReplayStore, ReplayPlaybackControl, ReplaySupplements},
};

pub(crate) use crate::renderer_state::NativeRendererState;
use crate::renderer_state::ReplaySlot;
use crate::surface_hwnd::SurfaceBounds;
use vibe_cs_renderer::scene::ReplayCameraPose;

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
pub(crate) async fn scene3d_info(
    state: State<'_, NativeRendererState>,
) -> Result<RendererInfo, String> {
    Ok(state.ensure_host().await?.info())
}

#[tauri::command]
pub(crate) async fn scene3d_create_viewport(
    viewport_id: String,
    on_models_ready: tauri::ipc::Channel<()>,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    let assets = state.source_assets()?;
    state
        .viewports
        .lock()
        .map_err(|e| e.to_string())?
        .insert(viewport_id.clone());
    let (host, gamma) = tokio::join!(state.ensure_host(), assets.preview_gamma());
    let viewports = state.viewports.lock().map_err(|e| e.to_string())?;
    if !viewports.contains(&viewport_id) {
        return Ok(());
    }
    host?.create_viewport(
        viewport_id,
        gamma,
        Some(Box::new(move || {
            let _ = on_models_ready.send(());
        })),
    );
    Ok(())
}

/// A full document reload skips React's unmount effects. Retire its child
/// HWNDs and canvas sessions, keeping shared GPU assets alive for the new page.
pub(crate) fn release_page_viewports(window: tauri::WebviewWindow) {
    let state = window.state::<NativeRendererState>();
    let ids = std::mem::take(&mut *state.viewports.lock().expect("viewport registry"));
    if ids.is_empty() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        for id in ids {
            if let Err(error) = scene3d_destroy_viewport(id, window.clone(), window.state()).await {
                tracing::warn!(%error, "failed to release viewport on page reload");
            }
        }
    });
}

#[tauri::command]
pub(crate) async fn scene3d_destroy_viewport(
    viewport_id: String,
    window: tauri::WebviewWindow,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    let sync_guard = state.surface_sync.lock().await;
    state
        .viewports
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&viewport_id);
    state
        .replay_loads
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&viewport_id);
    if let Some(host) = state.try_host() {
        let detach_host = Arc::clone(&host);
        let id = viewport_id.clone();
        tokio::task::spawn_blocking(move || detach_host.detach_surface(id))
            .await
            .map_err(|e| e.to_string())?;
        state.surfaces.destroy_surface(Some(&window), &viewport_id);
        host.destroy_viewport(viewport_id);
    } else {
        state.surfaces.destroy_surface(Some(&window), &viewport_id);
    }
    drop(sync_guard);
    state.release_idle_replay().await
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
    // Wait for background renderer warmup before creating a visible Win32 overlay HWND so the
    // WebView loading state is never covered by an unattached black surface.
    let host = state.ensure_host().await?;
    if !state
        .viewports
        .lock()
        .map_err(|e| e.to_string())?
        .contains(&viewport_id)
    {
        return Ok(false);
    }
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
    let host = state.ensure_host().await?;
    let replay_source = state
        .replay_source
        .get()
        .ok_or("replay source is not initialized")?;
    let request = Arc::new(());
    state
        .replay_loads
        .lock()
        .map_err(|e| e.to_string())?
        .insert(
            viewport_id.clone(),
            ReplaySlot::Loading(Arc::clone(&request)),
        );
    let store = async {
        let mut supplements = supplements;
        let bytes = replay_source.fetch(source, &mut supplements).await?;
        let data = state.replay_data(bytes).await?;
        tokio::task::spawn_blocking(move || NativeReplayStore::new(data, supplements))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }
    .await;
    let mut loads = state.replay_loads.lock().map_err(|e| e.to_string())?;
    if !matches!(loads.get(&viewport_id), Some(ReplaySlot::Loading(active)) if Arc::ptr_eq(active, &request))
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
    let store = Arc::new(store);
    host.load_replay(viewport_id.clone(), Arc::clone(&store))?;
    loads.insert(viewport_id, ReplaySlot::Ready(Arc::downgrade(&store)));
    Ok(info)
}

#[tauri::command]
pub(crate) async fn scene3d_set_replay_control(
    viewport_id: String,
    control: ReplayPlaybackControl,
    width: Option<u32>,
    height: Option<u32>,
    state: State<'_, NativeRendererState>,
) -> Result<Option<ReplayCameraPose>, String> {
    let host = state.ensure_host().await?;
    if let Some(size) = width.zip(height).filter(|&(w, h)| w >= 2 && h >= 2) {
        host.set_surface_size(viewport_id.clone(), Some(size));
    }
    let observer = if !control.playing && control.view.shot.is_some_and(|shot| shot.pov.is_some()) {
        let store = match state
            .replay_loads
            .lock()
            .map_err(|e| e.to_string())?
            .get(&viewport_id)
        {
            Some(ReplaySlot::Ready(store)) => store.upgrade(),
            _ => None,
        };
        store.and_then(|store| store.observer_pose(&control))
    } else {
        None
    };
    host.set_replay_control(viewport_id, control)?;
    Ok(observer)
}

#[tauri::command]
pub(crate) fn scene3d_unload_replay(
    viewport_id: String,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    let mut loads = state.replay_loads.lock().map_err(|e| e.to_string())?;
    loads.remove(&viewport_id);
    if let Some(host) = state.try_host() {
        host.unload_replay(viewport_id)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn scene3d_present_frame(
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
    let host = state.ensure_host().await?;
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
    let host = state.ensure_host().await?;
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
    let current = state.try_host();
    if current
        .as_ref()
        .is_some_and(|host| host.info().loaded_map.as_deref() == Some(map_name.as_str()))
    {
        return Ok(0.0);
    }
    let started = std::time::Instant::now();
    tracing::info!(map = %map_name, "loading native 3D map directly from CS2 VPK");
    let source_assets = state.source_assets()?;
    let (host, scene_res) = tokio::join!(
        state.ensure_scene_host(),
        source_assets.load_native_map_scene(&map_name),
    );
    let host = host?;
    let scene = scene_res.map_err(|e| {
        tracing::error!(map = %map_name, error = %e, "failed to load native 3D map from VPK");
        e.to_string()
    })?;
    let prepare_ms = started.elapsed().as_secs_f64() * 1000.0;
    let map_for_log = map_name.clone();
    let upload_ms = tokio::task::spawn_blocking(move || host.load_map(map_name, scene))
        .await
        .map_err(|e| format!("map upload task panicked: {e}"))??;
    tracing::info!(
        map = %map_for_log,
        gpu_and_asset_prepare_ms = format!("{prepare_ms:.1}"),
        gpu_upload_ms = format!("{upload_ms:.1}"),
        "native 3D map ready on GPU"
    );
    Ok(upload_ms)
}

#[tauri::command]
pub(crate) fn scene3d_unload_map(state: State<'_, NativeRendererState>) {
    if let Some(host) = state.try_host() {
        host.unload_map();
    }
}

#[tauri::command]
pub(crate) async fn scene3d_camera_input(
    viewport_id: String,
    input: CameraInput,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state
        .ensure_host()
        .await?
        .send_camera_input(viewport_id, input);
    Ok(())
}

#[tauri::command]
pub(crate) async fn scene3d_set_quality(
    viewport_id: String,
    quality: RenderQuality,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.ensure_host().await?.set_quality(viewport_id, quality);
    Ok(())
}

#[tauri::command]
pub(crate) async fn scene3d_pick_player(
    viewport_id: String,
    u: f32,
    v: f32,
    state: State<'_, NativeRendererState>,
) -> Result<Option<String>, String> {
    Ok(state.ensure_host().await?.pick_player(viewport_id, u, v))
}
