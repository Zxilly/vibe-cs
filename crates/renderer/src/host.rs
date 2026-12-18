//! Dedicated-thread offscreen Vulkan `wgpu` renderer host serving multiple independent
//! viewport sessions over one shared GPU map & actor scene.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use vibe_cs_source_assets::{Cs2AssetStore, NativeActorPack, NativeMapScene, NativeUtilitySprites};

use crate::{
    camera::CameraMode,
    engine::{NativeSceneEngine, RenderQuality},
    gpu::GpuError,
    host_present::PresentMailbox,
    replay_store::{NativeReplayStore, ReplayPlaybackControl},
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
    pub fsr3_available: bool,
    pub dlss_available: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CameraInput {
    Orbit {
        dx: f32,
        dy: f32,
    },
    Pan {
        dx: f32,
        dy: f32,
    },
    Zoom {
        delta: f32,
    },
    Move {
        forward: f32,
        right: f32,
        up: f32,
        dt: f32,
    },
    SetMode {
        mode: CameraMode,
    },
    Reset,
}

pub(crate) enum RenderCmd {
    CreateViewport {
        viewport_id: String,
        gamma: Option<f32>,
        on_models_ready: Option<Box<dyn Fn() + Send>>,
    },
    DestroyViewport {
        viewport_id: String,
    },
    AttachSurface {
        viewport_id: String,
        raw_hwnd: isize,
        width: u32,
        height: u32,
        reply: Sender<Result<(), String>>,
    },
    DetachSurface {
        viewport_id: String,
        reply: Sender<()>,
    },
    LoadMap {
        map_name: String,
        scene: Arc<NativeMapScene>,
        reply: Sender<f64>,
    },
    LoadActors {
        pack: Arc<NativeActorPack>,
        reply: Sender<f64>,
    },
    LoadUtilitySprites {
        sprites: Arc<NativeUtilitySprites>,
        reply: Sender<()>,
    },
    SetAssetStore {
        store: Arc<Cs2AssetStore>,
    },
    UnloadMap,
    SetSnapshot {
        viewport_id: String,
        snapshot: Box<SceneFrameSnapshot>,
    },
    LoadReplay {
        viewport_id: String,
        store: Arc<NativeReplayStore>,
    },
    SetReplayControl {
        viewport_id: String,
        control: ReplayPlaybackControl,
    },
    UnloadReplay {
        viewport_id: String,
    },
    SetSurfaceSize {
        viewport_id: String,
        size: Option<(u32, u32)>,
    },
    CameraInput {
        viewport_id: String,
        input: CameraInput,
    },
    SetQuality {
        viewport_id: String,
        quality: RenderQuality,
    },
    PickPlayer {
        viewport_id: String,
        u: f32,
        v: f32,
        reply: Sender<Option<String>>,
    },
    RenderFrame {
        viewport_id: String,
        width: u32,
        height: u32,
        reply: Sender<Vec<u8>>,
    },
    /// Wakes the render thread to drain the coalesced present mailbox.
    PresentWake,
    CosmeticsReady,
    GetInfo(Sender<RendererInfo>),
    #[cfg(all(test, windows))]
    ReplayTick(String, Sender<Option<f64>>),
    Shutdown,
}

/// Thread-safe handle to the dedicated offscreen `wgpu` render thread.
pub struct NativeViewportHost {
    tx: Sender<RenderCmd>,
    thread: Mutex<Option<JoinHandle<()>>>,
    info: Arc<Mutex<RendererInfo>>,
    actors_loaded: Arc<std::sync::atomic::AtomicBool>,
    sprites_loaded: Arc<std::sync::atomic::AtomicBool>,
    asset_store_set: Arc<std::sync::atomic::AtomicBool>,
    presents: Arc<PresentMailbox>,
}

impl std::fmt::Debug for NativeViewportHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeViewportHost")
            .field("info", &self.info.lock().ok())
            .finish_non_exhaustive()
    }
}

impl NativeViewportHost {
    /// Spawns the dedicated offscreen Vulkan/DX12/Metal render thread backed by the disk pipeline cache.
    pub fn new(cache_dir: Option<PathBuf>) -> Result<Self, GpuError> {
        let (tx, rx) = mpsc::channel::<RenderCmd>();
        let (init_tx, init_rx) = mpsc::channel::<Result<RendererInfo, GpuError>>();
        let presents = Arc::new(PresentMailbox::default());
        let worker_presents = Arc::clone(&presents);
        let wake = tx.clone();

        let handle = thread::Builder::new()
            .name("vibe-cs-wgpu-render".to_owned())
            .spawn(move || {
                let mut engine = match NativeSceneEngine::new_headless(cache_dir.as_deref()) {
                    Ok(engine) => engine,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
                engine.set_cosmetic_wake(move || {
                    let _ = wake.send(RenderCmd::CosmeticsReady);
                });
                let init_info = RendererInfo {
                    adapter_name: engine.gpu.adapter_name.clone(),
                    backend: format!("{:?}", engine.gpu.backend),
                    has_pipeline_cache: engine.gpu.pipeline_cache.is_some(),
                    pipeline_compile_ms: engine.pipelines.compile_ms,
                    loaded_map: None,
                    map_upload_ms: None,
                    fsr3_available: crate::upscaler_vk::fsr3_available(),
                    dlss_available: crate::upscaler_vk::dlss_available(),
                };
                let _ = init_tx.send(Ok(init_info));
                if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::host_worker::run_worker_loop(engine, &rx, &worker_presents);
                })) {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("non-string panic payload");
                    tracing::error!(panic = %msg, "native wgpu render thread panicked");
                }
            })
            .map_err(|e| GpuError::RenderThread(e.to_string()))?;

        let init_info = init_rx
            .recv()
            .map_err(|e| GpuError::RenderThread(e.to_string()))??;
        Ok(Self {
            tx,
            thread: Mutex::new(Some(handle)),
            info: Arc::new(Mutex::new(init_info)),
            actors_loaded: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            sprites_loaded: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            asset_store_set: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            presents,
        })
    }

    pub fn has_actors(&self) -> bool {
        self.actors_loaded
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn has_sprites(&self) -> bool {
        self.sprites_loaded
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn has_asset_store(&self) -> bool {
        self.asset_store_set
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn set_asset_store(&self, store: Arc<Cs2AssetStore>) {
        if self.tx.send(RenderCmd::SetAssetStore { store }).is_ok() {
            self.asset_store_set
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub fn load_utility_sprites(&self, sprites: Arc<NativeUtilitySprites>) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::LoadUtilitySprites { sprites, reply })
            .map_err(|_| "render thread stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "render thread dropped utility sprites reply".to_owned())?;
        self.sprites_loaded
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    pub fn create_viewport(
        &self,
        viewport_id: String,
        gamma: Option<f32>,
        on_models_ready: Option<Box<dyn Fn() + Send>>,
    ) {
        let _ = self.tx.send(RenderCmd::CreateViewport {
            viewport_id,
            gamma,
            on_models_ready,
        });
    }

    pub fn destroy_viewport(&self, viewport_id: String) {
        self.presents.forget(&viewport_id);
        let _ = self.tx.send(RenderCmd::DestroyViewport { viewport_id });
    }

    pub fn load_actors(&self, pack: Arc<NativeActorPack>) -> Result<f64, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::LoadActors { pack, reply })
            .map_err(|_| "render thread stopped".to_owned())?;
        let ms = rx
            .recv()
            .map_err(|_| "render thread dropped actor load reply".to_owned())?;
        self.actors_loaded
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(ms)
    }

    pub fn load_map(&self, map_name: String, scene: Arc<NativeMapScene>) -> Result<f64, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::LoadMap {
                map_name: map_name.clone(),
                scene,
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

    pub fn set_snapshot(&self, viewport_id: String, snapshot: SceneFrameSnapshot) {
        let _ = self.tx.send(RenderCmd::SetSnapshot {
            viewport_id,
            snapshot: Box::new(snapshot),
        });
    }

    pub fn load_replay(
        &self,
        viewport_id: String,
        store: Arc<NativeReplayStore>,
    ) -> Result<(), String> {
        self.send(RenderCmd::LoadReplay { viewport_id, store })
    }

    pub fn set_replay_control(
        &self,
        viewport_id: String,
        control: ReplayPlaybackControl,
    ) -> Result<(), String> {
        if !control.tick.is_finite() || !control.rate.is_finite() {
            return Err("invalid replay playback tick or rate".to_owned());
        }
        self.send(RenderCmd::SetReplayControl {
            viewport_id,
            control,
        })
    }

    pub fn unload_replay(&self, viewport_id: String) -> Result<(), String> {
        self.send(RenderCmd::UnloadReplay { viewport_id })
    }

    pub fn set_surface_size(&self, viewport_id: String, size: Option<(u32, u32)>) {
        let _ = self.send(RenderCmd::SetSurfaceSize { viewport_id, size });
    }

    fn send(&self, command: RenderCmd) -> Result<(), String> {
        self.tx
            .send(command)
            .map_err(|_| "render thread stopped".to_owned())
    }

    #[cfg(all(test, windows))]
    pub(crate) fn replay_tick(&self, viewport_id: String) -> Option<f64> {
        let (reply, rx) = mpsc::channel();
        self.send(RenderCmd::ReplayTick(viewport_id, reply)).ok()?;
        rx.recv_timeout(Duration::from_secs(5)).ok().flatten()
    }

    pub fn send_camera_input(&self, viewport_id: String, input: CameraInput) {
        let _ = self.tx.send(RenderCmd::CameraInput { viewport_id, input });
    }

    pub fn set_quality(&self, viewport_id: String, quality: RenderQuality) {
        let _ = self.tx.send(RenderCmd::SetQuality {
            viewport_id,
            quality,
        });
    }

    pub fn pick_player(&self, viewport_id: String, u: f32, v: f32) -> Option<String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::PickPlayer {
                viewport_id,
                u,
                v,
                reply,
            })
            .ok()?;
        rx.recv().ok().flatten()
    }

    /// Attaches a zero-readback native GPU swapchain surface to `viewport_id`.
    pub fn attach_surface(
        &self,
        viewport_id: String,
        raw_hwnd: isize,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.presents.forget(&viewport_id);
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::AttachSurface {
                viewport_id,
                raw_hwnd,
                width,
                height,
                reply,
            })
            .map_err(|_| "render thread stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "render thread dropped attach_surface reply".to_owned())?
    }

    /// Detaches and drops any native GPU swapchain surface bound to `viewport_id` synchronously.
    pub fn detach_surface(&self, viewport_id: String) {
        self.presents.forget(&viewport_id);
        let (reply, rx) = mpsc::channel();
        if self
            .tx
            .send(RenderCmd::DetachSurface { viewport_id, reply })
            .is_ok()
        {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }

    /// Posts a coalesced latest-request present for `viewport_id` and wakes the render thread
    /// without waiting for GPU submission or swapchain presentation. A newer request while one is
    /// still pending only overwrites the pending target dimensions (zero queue buildup).
    ///
    /// # Errors
    ///
    /// Returns the last asynchronous present failure for this viewport, or an error when the
    /// render thread has stopped.
    pub fn enqueue_present(
        &self,
        viewport_id: &str,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        if self.presents.post(viewport_id, width, height)? {
            self.tx
                .send(RenderCmd::PresentWake)
                .map_err(|_| "render thread stopped".to_owned())?;
        }
        Ok(())
    }

    /// Renders the latest scene state offscreen for `viewport_id` and returns
    /// `[width_u32_le, height_u32_le, ...rgba]`.
    pub fn render_frame(
        &self,
        viewport_id: String,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::RenderFrame {
                viewport_id,
                width,
                height,
                reply,
            })
            .map_err(|_| "render thread stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "render thread dropped frame reply".to_owned())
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
                fsr3_available: false,
                dlss_available: false,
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
