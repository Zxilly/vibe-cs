//! Dedicated-thread native window host for embedding `NativeSceneEngine` behind a Tauri WebView2.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use vibe_cs_source_assets::NativeMapScene;

use crate::{
    camera::CameraMode,
    engine::{NativeSceneEngine, RenderQuality, ViewportRect},
    gpu::{GpuContext, GpuError},
    scene::SceneFrameSnapshot,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RendererInfo {
    pub adapter_name: String,
    pub backend: String,
    pub has_pipeline_cache: bool,
    pub pipeline_compile_ms: f64,
    pub loaded_map: Option<String>,
    pub map_upload_ms: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CameraInput {
    Orbit { dx: f32, dy: f32 },
    Pan { dx: f32, dy: f32 },
    Zoom { delta: f32 },
    Move { forward: f32, right: f32, up: f32, dt: f32 },
    SetMode { mode: CameraMode },
    Reset,
}

enum RenderCmd {
    Resize { width: u32, height: u32 },
    SetViewport(ViewportRect),
    LoadMap {
        map_name: String,
        scene: Box<NativeMapScene>,
        reply: Sender<f64>,
    },
    UnloadMap,
    SetSnapshot(SceneFrameSnapshot),
    CameraInput(CameraInput),
    SetQuality(RenderQuality),
    PickPlayer {
        u: f32,
        v: f32,
        reply: Sender<Option<String>>,
    },
    GetInfo(Sender<RendererInfo>),
    Shutdown,
}

/// Thread-safe handle to the native `wgpu` render thread attached to the main application window.
pub struct NativeViewportHost {
    tx: Sender<RenderCmd>,
    thread: Mutex<Option<JoinHandle<()>>>,
    info: Arc<Mutex<RendererInfo>>,
}

impl std::fmt::Debug for NativeViewportHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeViewportHost")
            .field("info", &self.info.lock().ok())
            .finish_non_exhaustive()
    }
}

/// Raw handles transferred once to the render thread to create the `wgpu::Surface`.
struct SendHandles {
    window: RawWindowHandle,
    display: RawDisplayHandle,
}

impl SendHandles {
    fn into_parts(self) -> (RawWindowHandle, RawDisplayHandle) {
        (self.window, self.display)
    }
}

// SAFETY: Win32 HWND/HINSTANCE raw handles are process-global identifiers safe to send across
// threads when the owning top-level window outlives the render thread (guaranteed by Drop).
#[allow(unsafe_code)]
unsafe impl Send for SendHandles {}

impl NativeViewportHost {
    /// Spawns the dedicated render thread and attaches a `wgpu::Surface` to the given window handle.
    #[allow(unsafe_code)]
    pub fn attach(
        window: RawWindowHandle,
        display: RawDisplayHandle,
        width: u32,
        height: u32,
        cache_dir: Option<PathBuf>,
    ) -> Result<Self, GpuError> {
        let (tx, rx) = mpsc::channel::<RenderCmd>();
        let (init_tx, init_rx) = mpsc::channel::<Result<RendererInfo, GpuError>>();
        let handles = SendHandles { window, display };

        let handle = thread::Builder::new()
            .name("vibe-cs-wgpu-render".to_owned())
            .spawn(move || {
                let (window, display) = handles.into_parts();
                let instance = GpuContext::create_instance();
                // SAFETY: The caller ensures the Tauri window outlives `NativeViewportHost`,
                // and `Drop` joins this thread before the window closes.
                let surface_result = unsafe {
                    instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                        raw_display_handle: Some(display),
                        raw_window_handle: window,
                    })
                };
                let surface = match surface_result {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = init_tx.send(Err(GpuError::Surface(e.to_string())));
                        return;
                    }
                };
                let gpu = match GpuContext::from_instance(
                    instance,
                    cache_dir.as_deref(),
                    Some(&surface),
                ) {
                    Ok(g) => g,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                let caps = surface.get_capabilities(&gpu.adapter);
                let format = caps
                    .formats
                    .iter()
                    .copied()
                    .find(|f| {
                        matches!(
                            f,
                            wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                        )
                    })
                    .or_else(|| caps.formats.first().copied())
                    .unwrap_or(wgpu::TextureFormat::Bgra8UnormSrgb);
                let alpha_mode = if caps
                    .alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                {
                    wgpu::CompositeAlphaMode::PreMultiplied
                } else if caps
                    .alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
                {
                    wgpu::CompositeAlphaMode::PostMultiplied
                } else {
                    caps.alpha_modes
                        .first()
                        .copied()
                        .unwrap_or(wgpu::CompositeAlphaMode::Auto)
                };
                let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
                    wgpu::PresentMode::Mailbox
                } else {
                    wgpu::PresentMode::Fifo
                };

                let mut surface_w = width.max(1);
                let mut surface_h = height.max(1);
                let mut config = wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format,
                    width: surface_w,
                    height: surface_h,
                    present_mode,
                    desired_maximum_frame_latency: 2,
                    alpha_mode,
                    view_formats: vec![],
                    color_space: wgpu::SurfaceColorSpace::Srgb,
                };
                surface.configure(&gpu.device, &config);

                let mut engine = NativeSceneEngine::from_gpu(gpu, format);
                let init_info = RendererInfo {
                    adapter_name: engine.gpu.adapter_name.clone(),
                    backend: format!("{:?}", engine.gpu.backend),
                    has_pipeline_cache: engine.gpu.pipeline_cache.is_some(),
                    pipeline_compile_ms: engine.pipelines.compile_ms,
                    loaded_map: None,
                    map_upload_ms: None,
                };
                let _ = init_tx.send(Ok(init_info));

                let mut dirty = true;
                let mut last_frame = Instant::now();
                let mut last_upload_ms: Option<f64> = None;

                loop {
                    let timeout = if dirty || engine.viewport.visible {
                        Duration::from_millis(8)
                    } else {
                        Duration::from_millis(50)
                    };
                    match rx.recv_timeout(timeout) {
                        Ok(cmd) => {
                            if !handle_cmd(
                                cmd,
                                &mut engine,
                                &surface,
                                &mut config,
                                &mut surface_w,
                                &mut surface_h,
                                &mut last_upload_ms,
                                &mut dirty,
                            ) {
                                break;
                            }
                            while let Ok(next) = rx.try_recv() {
                                if !handle_cmd(
                                    next,
                                    &mut engine,
                                    &surface,
                                    &mut config,
                                    &mut surface_w,
                                    &mut surface_h,
                                    &mut last_upload_ms,
                                    &mut dirty,
                                ) {
                                    return;
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }

                    if !dirty && !engine.viewport.visible {
                        continue;
                    }
                    let now = Instant::now();
                    let dt = (now - last_frame).as_secs_f32().clamp(0.001, 0.1);
                    last_frame = now;

                    match surface.get_current_texture() {
                        wgpu::CurrentSurfaceTexture::Success(frame)
                        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                            let view = frame
                                .texture
                                .create_view(&wgpu::TextureViewDescriptor::default());
                            engine.render_to_view(
                                &view,
                                surface_w,
                                surface_h,
                                engine.viewport,
                                dt,
                            );
                            engine.gpu.queue.present(frame);
                            dirty = false;
                        }
                        wgpu::CurrentSurfaceTexture::Outdated
                        | wgpu::CurrentSurfaceTexture::Lost => {
                            surface.configure(&engine.gpu.device, &config);
                            dirty = true;
                        }
                        wgpu::CurrentSurfaceTexture::Timeout
                        | wgpu::CurrentSurfaceTexture::Occluded
                        | wgpu::CurrentSurfaceTexture::Validation => {}
                    }
                }
            })
            .map_err(|e| GpuError::Surface(e.to_string()))?;

        let init_info = init_rx
            .recv()
            .map_err(|e| GpuError::Surface(e.to_string()))??;
        Ok(Self {
            tx,
            thread: Mutex::new(Some(handle)),
            info: Arc::new(Mutex::new(init_info)),
        })
    }

    pub fn resize(&self, width: u32, height: u32) {
        let _ = self.tx.send(RenderCmd::Resize { width, height });
    }

    pub fn set_viewport(&self, rect: ViewportRect) {
        let _ = self.tx.send(RenderCmd::SetViewport(rect));
    }

    pub fn load_map(&self, map_name: String, scene: NativeMapScene) -> Result<f64, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::LoadMap {
                map_name: map_name.clone(),
                scene: Box::new(scene),
                reply,
            })
            .map_err(|_| "render thread stopped".to_owned())?;
        let ms = rx
            .recv()
            .map_err(|_| "render thread dropped load reply".to_owned())?;
        if let Ok(mut guard) = self.info.lock() {
            guard.loaded_map = Some(map_name);
            guard.map_upload_ms = Some(ms);
        }
        Ok(ms)
    }

    pub fn unload_map(&self) {
        let _ = self.tx.send(RenderCmd::UnloadMap);
        if let Ok(mut guard) = self.info.lock() {
            guard.loaded_map = None;
            guard.map_upload_ms = None;
        }
    }

    pub fn set_snapshot(&self, snap: SceneFrameSnapshot) {
        let _ = self.tx.send(RenderCmd::SetSnapshot(snap));
    }

    pub fn send_camera_input(&self, input: CameraInput) {
        let _ = self.tx.send(RenderCmd::CameraInput(input));
    }

    pub fn set_quality(&self, quality: RenderQuality) {
        let _ = self.tx.send(RenderCmd::SetQuality(quality));
    }

    pub fn pick_player(&self, u: f32, v: f32) -> Option<String> {
        let (reply, rx) = mpsc::channel();
        self.tx.send(RenderCmd::PickPlayer { u, v, reply }).ok()?;
        rx.recv().ok().flatten()
    }

    pub fn info(&self) -> RendererInfo {
        let (reply, rx) = mpsc::channel();
        if self.tx.send(RenderCmd::GetInfo(reply)).is_ok()
            && let Ok(info) = rx.recv_timeout(Duration::from_millis(250))
        {
            return info;
        }
        self.info.lock().map_or_else(
            |_| RendererInfo {
                adapter_name: String::new(),
                backend: String::new(),
                has_pipeline_cache: false,
                pipeline_compile_ms: 0.0,
                loaded_map: None,
                map_upload_ms: None,
            },
            |g| g.clone(),
        )
    }
}

impl Drop for NativeViewportHost {
    fn drop(&mut self) {
        let _ = self.tx.send(RenderCmd::Shutdown);
        if let Ok(mut guard) = self.thread.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_cmd(
    cmd: RenderCmd,
    engine: &mut NativeSceneEngine,
    surface: &wgpu::Surface<'_>,
    config: &mut wgpu::SurfaceConfiguration,
    surface_w: &mut u32,
    surface_h: &mut u32,
    last_upload_ms: &mut Option<f64>,
    dirty: &mut bool,
) -> bool {
    match cmd {
        RenderCmd::Resize { width, height } => {
            let w = width.max(1);
            let h = height.max(1);
            if w != *surface_w || h != *surface_h {
                *surface_w = w;
                *surface_h = h;
                config.width = w;
                config.height = h;
                surface.configure(&engine.gpu.device, config);
                *dirty = true;
            }
        }
        RenderCmd::SetViewport(rect) => {
            if engine.viewport != rect {
                engine.viewport = rect;
                *dirty = true;
            }
        }
        RenderCmd::LoadMap {
            map_name,
            scene,
            reply,
        } => {
            let ms = engine.load_map_scene(map_name, &scene);
            *last_upload_ms = Some(ms);
            let _ = reply.send(ms);
            *dirty = true;
        }
        RenderCmd::UnloadMap => {
            engine.unload_map();
            *last_upload_ms = None;
            *dirty = true;
        }
        RenderCmd::SetSnapshot(snap) => {
            engine.set_snapshot(snap);
            *dirty = true;
        }
        RenderCmd::CameraInput(input) => {
            match input {
                CameraInput::Orbit { dx, dy } => engine.camera.orbit(dx, dy),
                CameraInput::Pan { dx, dy } => engine.camera.pan(dx, dy),
                CameraInput::Zoom { delta } => engine.camera.zoom(delta),
                CameraInput::Move { forward, right, up, dt } => {
                    engine.camera.move_local(forward, right, up, dt);
                }
                CameraInput::SetMode { mode } => engine.camera.mode = mode,
                CameraInput::Reset => {
                    if let Some(map) = &engine.map {
                        engine.camera.frame_bounds(map.world_min, map.world_max);
                    }
                }
            }
            *dirty = true;
        }
        RenderCmd::SetQuality(quality) => {
            engine.quality = quality;
            *dirty = true;
        }
        RenderCmd::PickPlayer { u, v, reply } => {
            let _ = reply.send(engine.pick_player_at(u, v));
        }
        RenderCmd::GetInfo(reply) => {
            let _ = reply.send(RendererInfo {
                adapter_name: engine.gpu.adapter_name.clone(),
                backend: format!("{:?}", engine.gpu.backend),
                has_pipeline_cache: engine.gpu.pipeline_cache.is_some(),
                pipeline_compile_ms: engine.pipelines.compile_ms,
                loaded_map: engine.map_name.clone(),
                map_upload_ms: *last_upload_ms,
            });
        }
        RenderCmd::Shutdown => return false,
    }
    true
}
