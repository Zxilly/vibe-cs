//! Dedicated render-thread command pump and coalesced frame/surface execution loop.

use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{Receiver, Sender},
    time::Instant,
};

use crate::{
    camera::CameraMode,
    engine::NativeSceneEngine,
};

use super::host::{CameraInput, RenderCmd, RendererInfo};
use super::host_present::PresentMailbox;

enum PendingRender {
    Readback {
        width: u32,
        height: u32,
        reply: Sender<Vec<u8>>,
    },
    Present {
        width: u32,
        height: u32,
    },
}

pub(crate) fn run_worker_loop(
    mut engine: NativeSceneEngine,
    rx: &Receiver<RenderCmd>,
    presents: &PresentMailbox,
) {
    let mut last_frame_times: HashMap<String, Instant> = HashMap::new();
    let mut logged_first_present: HashSet<String> = HashSet::new();
    let mut last_upload_ms: Option<f64> = None;
    let mut posted: Vec<(String, u32, u32)> = Vec::new();

    while let Ok(first_cmd) = rx.recv() {
        let mut pending_renders: HashMap<String, PendingRender> = HashMap::new();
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
        // Drain queued state updates and fold the coalesced present mailbox until BOTH are empty.
        // Looping guarantees a `PresentWake` consumed by `drain_queued` after `take_all` can never
        // strand an entry inside `presents` with no future wake, while snapshots sent before a
        // mailbox post are always applied before that present renders.
        loop {
            if !drain_queued(
                rx,
                &mut engine,
                &mut last_upload_ms,
                &mut last_frame_times,
                &mut pending_renders,
                &mut render_order,
            ) {
                return;
            }
            presents.take_all(&mut posted);
            if posted.is_empty() {
                break;
            }
            for (viewport_id, width, height) in posted.drain(..) {
                queue_present(&mut pending_renders, &mut render_order, viewport_id, width, height);
            }
        }
        for viewport_id in render_order {
            if let Some(req) = pending_renders.remove(&viewport_id) {
                let now = Instant::now();
                let dt = last_frame_times
                    .insert(viewport_id.clone(), now)
                    .map_or(0.016, |prev| (now - prev).as_secs_f32().clamp(0.001, 0.1));
                match req {
                    PendingRender::Readback {
                        width,
                        height,
                        reply,
                    } => {
                        let packet =
                            engine.render_frame_packet_for(&viewport_id, width, height, dt);
                        let _ = reply.send(packet);
                    }
                    PendingRender::Present { width, height } => {
                        let res =
                            engine.render_frame_to_surface_for(&viewport_id, width, height, dt);
                        match &res {
                            Ok(()) => {
                                if logged_first_present.insert(viewport_id.clone()) {
                                    tracing::info!(
                                        viewport_id = %viewport_id,
                                        width,
                                        height,
                                        "presented first native swapchain frame"
                                    );
                                }
                            }
                            Err(err) => {
                                logged_first_present.remove(&viewport_id);
                                tracing::warn!(
                                    viewport_id = %viewport_id,
                                    width,
                                    height,
                                    error = %err,
                                    "native swapchain present failed"
                                );
                            }
                        }
                        presents.report(&viewport_id, res);
                    }
                }
            }
        }
    }
}

fn reply_stale(stale: PendingRender) {
    match stale {
        PendingRender::Readback { reply, .. } => {
            let _ = reply.send(Vec::new());
        }
        PendingRender::Present { .. } => {}
    }
}

fn apply_cmd(
    cmd: RenderCmd,
    engine: &mut NativeSceneEngine,
    last_upload_ms: &mut Option<f64>,
    last_frame_times: &mut HashMap<String, Instant>,
    pending_renders: &mut HashMap<String, PendingRender>,
    render_order: &mut Vec<String>,
) -> bool {
    match cmd {
        RenderCmd::CreateViewport { viewport_id } => {
            engine.create_viewport(&viewport_id);
        }
        RenderCmd::DestroyViewport { viewport_id } => {
            engine.destroy_viewport(&viewport_id);
            last_frame_times.remove(&viewport_id);
            if let Some(stale) = pending_renders.remove(&viewport_id) {
                reply_stale(stale);
            }
        }
        RenderCmd::AttachSurface {
            viewport_id,
            raw_hwnd,
            width,
            height,
            reply,
        } => {
            let res = engine.attach_surface_for(&viewport_id, raw_hwnd, width, height);
            let _ = reply.send(res);
        }
        RenderCmd::DetachSurface { viewport_id, reply } => {
            engine.detach_surface_for(&viewport_id);
            if let Some(stale) = pending_renders.remove(&viewport_id) {
                reply_stale(stale);
            }
            let _ = reply.send(());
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
            arrived,
        } => {
            engine.ingest_snapshot(&viewport_id, *snapshot, arrived);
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
            if let Some(stale) = pending_renders.insert(
                viewport_id.clone(),
                PendingRender::Readback {
                    width,
                    height,
                    reply,
                },
            ) {
                reply_stale(stale);
            } else {
                render_order.push(viewport_id);
            }
        }
        RenderCmd::PresentWake => {}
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

/// Applies every already-queued command without blocking; returns `false` on shutdown.
fn drain_queued(
    rx: &Receiver<RenderCmd>,
    engine: &mut NativeSceneEngine,
    last_upload_ms: &mut Option<f64>,
    last_frame_times: &mut HashMap<String, Instant>,
    pending_renders: &mut HashMap<String, PendingRender>,
    render_order: &mut Vec<String>,
) -> bool {
    while let Ok(next_cmd) = rx.try_recv() {
        if !apply_cmd(
            next_cmd,
            engine,
            last_upload_ms,
            last_frame_times,
            pending_renders,
            render_order,
        ) {
            return false;
        }
    }
    true
}

/// Queues a coalesced mailbox present. An explicit readback request for the same viewport always
/// wins so `scene3d_render_frame` stays synchronous and deterministic.
fn queue_present(
    pending_renders: &mut HashMap<String, PendingRender>,
    render_order: &mut Vec<String>,
    viewport_id: String,
    width: u32,
    height: u32,
) {
    match pending_renders.get_mut(&viewport_id) {
        Some(PendingRender::Readback { .. }) => {}
        Some(slot) => *slot = PendingRender::Present { width, height },
        None => {
            render_order.push(viewport_id.clone());
            pending_renders.insert(viewport_id, PendingRender::Present { width, height });
        }
    }
}
