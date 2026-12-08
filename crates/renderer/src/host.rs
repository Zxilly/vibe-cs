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
    Orbit { dx: f32, dy: f32 },
    Pan { dx: f32, dy: f32 },
    Zoom { delta: f32 },
    Move { forward: f32, right: f32, up: f32, dt: f32 },
    SetMode { mode: CameraMode },
    Reset,
}

pub(crate) enum RenderCmd {
    CreateViewport {
        viewport_id: String,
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
    PresentFrame {
        viewport_id: String,
        width: u32,
        height: u32,
        reply: Sender<Result<(), String>>,
    },
    GetInfo(Sender<RendererInfo>),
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

        let handle = thread::Builder::new()
            .name("vibe-cs-wgpu-render".to_owned())
            .spawn(move || {
                let engine = match NativeSceneEngine::new_headless(cache_dir.as_deref()) {
                    Ok(engine) => engine,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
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
                crate::host_worker::run_worker_loop(engine, &rx);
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
        })
    }

    pub fn has_actors(&self) -> bool {
        self.actors_loaded.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn has_sprites(&self) -> bool {
        self.sprites_loaded.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn has_asset_store(&self) -> bool {
        self.asset_store_set.load(std::sync::atomic::Ordering::Acquire)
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

    pub fn create_viewport(&self, viewport_id: String) {
        let _ = self.tx.send(RenderCmd::CreateViewport { viewport_id });
    }

    pub fn destroy_viewport(&self, viewport_id: String) {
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
        let (reply, rx) = mpsc::channel();
        if self
            .tx
            .send(RenderCmd::DetachSurface { viewport_id, reply })
            .is_ok()
        {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }

    /// Renders and presents the latest scene state directly to `viewport_id`'s native swapchain
    /// with ZERO CPU readback and ZERO pixel copy.
    pub fn present_frame(
        &self,
        viewport_id: String,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::PresentFrame {
                viewport_id,
                width,
                height,
                reply,
            })
            .map_err(|_| "render thread stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "render thread dropped present_frame reply".to_owned())?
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
