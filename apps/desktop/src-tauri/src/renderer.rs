//! Tauri command bridge driving the native Rust `wgpu` 3D viewport underneath `WebView2`.

#![allow(clippy::needless_pass_by_value)]

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use tauri::{Manager, State, WebviewWindow, WindowEvent};
use tokio::sync::OnceCell;
use vibe_cs_renderer::{
    CameraInput, NativeViewportHost, RenderQuality, RendererInfo, SceneFrameSnapshot, ViewportRect,
};
use vibe_cs_runtime::RuntimeSourceAssetPort;

#[derive(Debug, Default)]
pub(crate) struct NativeRendererState {
    host: Mutex<Option<Arc<NativeViewportHost>>>,
    source_assets: OnceCell<Arc<RuntimeSourceAssetPort>>,
}

impl NativeRendererState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn set_source_assets(&self, port: Arc<RuntimeSourceAssetPort>) {
        let _ = self.source_assets.set(port);
    }

    pub(crate) fn attach_to_window(
        &self,
        window: &WebviewWindow,
        cache_dir: PathBuf,
    ) -> Result<(), String> {
        let win_handle = window
            .window_handle()
            .map_err(|e| format!("failed to get window handle: {e}"))?;
        let disp_handle = window
            .display_handle()
            .map_err(|e| format!("failed to get display handle: {e}"))?;
        let size = window
            .inner_size()
            .map_err(|e| format!("failed to get window inner size: {e}"))?;

        let host = Arc::new(
            NativeViewportHost::attach(
                win_handle.as_raw(),
                disp_handle.as_raw(),
                size.width.max(1),
                size.height.max(1),
                Some(cache_dir),
            )
            .map_err(|e| format!("failed to initialize native wgpu renderer: {e}"))?,
        );
        let info = host.info();
        tracing::info!(
            adapter = %info.adapter_name,
            backend = %info.backend,
            pipeline_cache = info.has_pipeline_cache,
            compile_ms = format!("{:.1}", info.pipeline_compile_ms),
            "attached native wgpu renderer to main window"
        );

        let resize_host = Arc::clone(&host);
        if let Ok(mut guard) = self.host.lock() {
            *guard = Some(host);
        }

        let app_handle = window.app_handle().clone();
        window.on_window_event(move |event| match event {
            WindowEvent::Resized(new_size) => {
                if new_size.width > 0 && new_size.height > 0 {
                    resize_host.resize(new_size.width, new_size.height);
                }
            }
            WindowEvent::Destroyed => {
                if let Some(state) = app_handle.try_state::<NativeRendererState>() {
                    state.detach();
                }
            }
            _ => {}
        });

        Ok(())
    }

    pub(crate) fn detach(&self) {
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

#[tauri::command]
pub(crate) fn scene3d_info(state: State<'_, NativeRendererState>) -> Result<RendererInfo, String> {
    Ok(state.host()?.info())
}

#[tauri::command]
pub(crate) fn scene3d_set_viewport(
    rect: ViewportRect,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.host()?.set_viewport(rect);
    Ok(())
}

#[tauri::command]
pub(crate) async fn scene3d_load_map(
    map_name: String,
    state: State<'_, NativeRendererState>,
) -> Result<f64, String> {
    let host = state.host()?;
    if host.info().loaded_map.as_deref() == Some(map_name.as_str()) {
        return Ok(0.0);
    }
    let source_assets = state.source_assets()?;
    let scene = source_assets
        .load_native_map_scene(&map_name)
        .await
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || host.load_map(map_name, scene))
        .await
        .map_err(|e| format!("map upload task panicked: {e}"))?
}

#[tauri::command]
pub(crate) fn scene3d_unload_map(state: State<'_, NativeRendererState>) -> Result<(), String> {
    state.host()?.unload_map();
    Ok(())
}

#[tauri::command]
pub(crate) fn scene3d_set_frame(
    snapshot: SceneFrameSnapshot,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.host()?.set_snapshot(snapshot);
    Ok(())
}

#[tauri::command]
pub(crate) fn scene3d_camera_input(
    input: CameraInput,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.host()?.send_camera_input(input);
    Ok(())
}

#[tauri::command]
pub(crate) fn scene3d_set_quality(
    quality: RenderQuality,
    state: State<'_, NativeRendererState>,
) -> Result<(), String> {
    state.host()?.set_quality(quality);
    Ok(())
}

#[tauri::command]
pub(crate) fn scene3d_pick_player(
    u: f32,
    v: f32,
    state: State<'_, NativeRendererState>,
) -> Result<Option<String>, String> {
    Ok(state.host()?.pick_player(u, v))
}
