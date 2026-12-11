//! Dedicated-thread offscreen Vulkan `wgpu` renderer host serving binary RGBA8 frames on demand.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use vibe_cs_source_assets::{NativeActorPack, NativeMapScene};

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

enum RenderCmd {
    LoadMap {
        map_name: String,
        scene: Box<NativeMapScene>,
        reply: Sender<f64>,
    },
    LoadActors {
        pack: Box<NativeActorPack>,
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
    RenderFrame {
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
                };
                let _ = init_tx.send(Ok(init_info));

                let mut last_frame = Instant::now();
                let mut last_upload_ms: Option<f64> = None;

                while let Ok(first_cmd) = rx.recv() {
                    let mut pending_render: Option<(u32, u32, Sender<Vec<u8>>)> = None;
                    if !apply_cmd(
                        first_cmd,
                        &mut engine,
                        &mut last_upload_ms,
                        &mut pending_render,
                    ) {
                        break;
                    }
                    // Drain any queued state updates (camera drags, snapshots, quality tweaks)
                    // before rendering so interactive input is coalesced to the latest state.
                    while let Ok(next_cmd) = rx.try_recv() {
                        if !apply_cmd(
                            next_cmd,
                            &mut engine,
                            &mut last_upload_ms,
                            &mut pending_render,
                        ) {
                            return;
                        }
                    }
                    if let Some((width, height, reply)) = pending_render {
                        let now = Instant::now();
                        let dt = (now - last_frame).as_secs_f32().clamp(0.001, 0.1);
                        last_frame = now;
                        let packet = engine.render_frame_packet(width, height, dt);
                        let _ = reply.send(packet);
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
        })
    }

    pub fn has_actors(&self) -> bool {
        self.actors_loaded
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn load_actors(&self, pack: NativeActorPack) -> Result<f64, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::LoadActors {
                pack: Box::new(pack),
                reply,
            })
            .map_err(|_| "render thread stopped".to_owned())?;
        let ms = rx
            .recv()
            .map_err(|_| "render thread dropped actor load reply".to_owned())?;
        self.actors_loaded
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(ms)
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

    /// Renders the latest scene state offscreen and returns `[width_u32_le, height_u32_le, ...rgba]`.
    pub fn render_frame(&self, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(RenderCmd::RenderFrame {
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
    pending_render: &mut Option<(u32, u32, Sender<Vec<u8>>)>,
) -> bool {
    match cmd {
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
        RenderCmd::UnloadMap => {
            engine.unload_map();
            *last_upload_ms = None;
        }
        RenderCmd::SetSnapshot(snap) => {
            engine.set_snapshot(snap);
        }
        RenderCmd::CameraInput(input) => match input {
            CameraInput::Orbit { dx, dy } => engine.camera.orbit(dx, dy),
            CameraInput::Pan { dx, dy } => engine.camera.pan(dx, dy),
            CameraInput::Zoom { delta } => engine.camera.zoom(delta),
            CameraInput::Move {
                forward,
                right,
                up,
                dt,
            } => {
                engine.camera.move_local(forward, right, up, dt);
            }
            CameraInput::SetMode { mode } => engine.camera.mode = mode,
            CameraInput::Reset => {
                if let Some(map) = &engine.map {
                    engine.camera.frame_bounds(map.world_min, map.world_max);
                }
            }
        },
        RenderCmd::SetQuality(quality) => {
            engine.quality = quality;
        }
        RenderCmd::PickPlayer { u, v, reply } => {
            let _ = reply.send(engine.pick_player_at(u, v));
        }
        RenderCmd::RenderFrame {
            width,
            height,
            reply,
        } => {
            // If an earlier queued RenderFrame hasn't started yet, supersede it with the newest request.
            if let Some((_, _, stale_reply)) = pending_render.replace((width, height, reply)) {
                let _ = stale_reply.send(Vec::new());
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
            });
        }
        RenderCmd::Shutdown => return false,
    }
    true
}
