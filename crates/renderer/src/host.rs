//! Dedicated-thread offscreen Vulkan `wgpu` renderer host serving multiple independent
//! viewport sessions over one shared GPU map & actor scene.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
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

enum RenderCmd {
    CreateViewport {
        viewport_id: String,
    },
    DestroyViewport {
        viewport_id: String,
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
                let mut engine = match NativeSceneEngine::new_headless(cache_dir.as_deref()) {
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

                let mut last_frame_times: HashMap<String, Instant> = HashMap::new();
                let mut last_upload_ms: Option<f64> = None;

                while let Ok(first_cmd) = rx.recv() {
                    let mut pending_renders: HashMap<String, (u32, u32, Sender<Vec<u8>>)> =
                        HashMap::new();
                    let mut render_order: Vec<String> = Vec::new();
                    if !apply_cmd(
                        first_cmd,
                        &mut engine,
                        &mut last_upload_ms,
                        &mut last_frame_times,
                        &mut pending_renders,
                        &mut render_order,
                    ) {
                        break;
                    }
                    // Drain any queued state updates so per-viewport camera drags, snapshots, and
                    // quality tweaks coalesce to the latest state without cancelling other viewports.
                    while let Ok(next_cmd) = rx.try_recv() {
                        if !apply_cmd(
                            next_cmd,
                            &mut engine,
                            &mut last_upload_ms,
                            &mut last_frame_times,
                            &mut pending_renders,
                            &mut render_order,
                        ) {
                            return;
                        }
                    }
                    for viewport_id in render_order {
                        if let Some((width, height, reply)) = pending_renders.remove(&viewport_id) {
                            let now = Instant::now();
                            let dt = last_frame_times
                                .insert(viewport_id.clone(), now)
                                .map_or(0.016, |prev| (now - prev).as_secs_f32().clamp(0.001, 0.1));
                            let packet =
                                engine.render_frame_packet_for(&viewport_id, width, height, dt);
                            let _ = reply.send(packet);
                        }
                    }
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

fn apply_cmd(
    cmd: RenderCmd,
    engine: &mut NativeSceneEngine,
    last_upload_ms: &mut Option<f64>,
    last_frame_times: &mut HashMap<String, Instant>,
    pending_renders: &mut HashMap<String, (u32, u32, Sender<Vec<u8>>)>,
    render_order: &mut Vec<String>,
) -> bool {
    match cmd {
        RenderCmd::CreateViewport { viewport_id } => {
            engine.create_viewport(&viewport_id);
        }
        RenderCmd::DestroyViewport { viewport_id } => {
            engine.destroy_viewport(&viewport_id);
            last_frame_times.remove(&viewport_id);
            if let Some((_, _, stale_reply)) = pending_renders.remove(&viewport_id) {
                let _ = stale_reply.send(Vec::new());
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
        }
        RenderCmd::LoadActors { pack, reply } => {
            let ms = engine.load_actor_pack(&pack);
            let _ = reply.send(ms);
        }
        RenderCmd::LoadUtilitySprites { sprites, reply } => {
            engine.load_utility_sprites(sprites);
            let _ = reply.send(());
        }
        RenderCmd::SetAssetStore { store } => {
            engine.set_asset_store(store);
        }
        RenderCmd::UnloadMap => {
            engine.unload_map();
            *last_upload_ms = None;
        }
        RenderCmd::SetSnapshot {
            viewport_id,
            snapshot,
        } => {
            engine.set_snapshot_for(&viewport_id, *snapshot);
        }
        RenderCmd::CameraInput { viewport_id, input } => match input {
            CameraInput::Orbit { dx, dy } => engine.session_mut(&viewport_id).camera.orbit(dx, dy),
            CameraInput::Pan { dx, dy } => engine.session_mut(&viewport_id).camera.pan(dx, dy),
            CameraInput::Zoom { delta } => engine.session_mut(&viewport_id).camera.zoom(delta),
            CameraInput::Move {
                forward,
                right,
                up,
                dt,
            } => {
                engine
                    .session_mut(&viewport_id)
                    .camera
                    .move_local(forward, right, up, dt);
            }
            CameraInput::SetMode { mode } => {
                let session = engine.session_mut(&viewport_id);
                session.camera.mode = mode;
                if mode != CameraMode::Follow {
                    session.camera.followed_player_id = None;
                    session.camera.last_follow_pos = None;
                }
                if !matches!(mode, CameraMode::Camera | CameraMode::Pov) {
                    session.camera.eye_override = None;
                }
            }
            CameraInput::Reset => {
                engine.reset_camera_for(&viewport_id);
            }
        },
        RenderCmd::SetQuality {
            viewport_id,
            quality,
        } => {
            engine.set_quality_for(&viewport_id, quality);
        }
        RenderCmd::PickPlayer {
            viewport_id,
            u,
            v,
            reply,
        } => {
            let _ = reply.send(engine.pick_player_for(&viewport_id, u, v));
        }
        RenderCmd::RenderFrame {
            viewport_id,
            width,
            height,
            reply,
        } => {
            // Coalesce multiple queued renders for the SAME viewport only, never cancelling others.
            if let Some((_, _, stale_reply)) =
                pending_renders.insert(viewport_id.clone(), (width, height, reply))
            {
                let _ = stale_reply.send(Vec::new());
            } else {
                render_order.push(viewport_id);
            }
        }
        RenderCmd::GetInfo(reply) => {
            let _ = reply.send(RendererInfo {
                adapter_name: engine.gpu.adapter_name.clone(),
                backend: format!("{:?}", engine.gpu.backend),
                has_pipeline_cache: engine.gpu.pipeline_cache.is_some(),
                pipeline_compile_ms: engine.pipelines.compile_ms,
                loaded_map: engine.map_name.clone(),
                map_upload_ms: *last_upload_ms,
                fsr3_available: crate::upscaler_vk::fsr3_available(),
                dlss_available: crate::upscaler_vk::dlss_available(),
            });
        }
        RenderCmd::Shutdown => return false,
    }
    true
}
