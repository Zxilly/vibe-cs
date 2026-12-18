use std::{path::PathBuf, sync::Arc, time::Instant};

use glam::Vec3;
use vibe_cs_source_assets::{Cs2AssetStore, load_native_map_scene};

use crate::{
    CameraMode, DEFAULT_VIEWPORT_ID, EyeOverride, NativeSceneEngine, RenderQuality,
    replay_store::{
        NativeReplayData, NativeReplayStore, ReplayPlaybackControl, ReplaySupplements,
        ReplayViewControl,
    },
};

fn find_local_cs2_root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("VIBE_CS2_INSTALL") {
        let path = PathBuf::from(root);
        if path.exists() {
            return Some(path);
        }
    }
    for drive in ["E", "C", "D", "F", "G"] {
        for suffix in [
            r"SteamLibrary\steamapps\common\Counter-Strike Global Offensive",
            r"Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive",
        ] {
            let candidate = PathBuf::from(format!("{drive}:\\{suffix}"));
            if candidate
                .join("game")
                .join("csgo")
                .join("pak01_dir.vpk")
                .is_file()
            {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_inferno_arpl() -> Option<PathBuf> {
    let appdata = PathBuf::from(std::env::var_os("APPDATA")?);
    for dir in [
        r"app.vibecs.cameraqa17\replay-cache",
        r"app.vibecs.directqa17\replay-cache",
        r"app.vibecs.desktop\replay-cache",
    ] {
        let path = appdata.join(dir);
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("arpl")
                && let Ok(mut f) = std::fs::File::open(&p)
            {
                use std::io::Read;
                let mut hdr = [0u8; 8];
                if f.read_exact(&mut hdr).is_ok() && &hdr == b"ARPL\x11\0\x01\0" {
                    return Some(p);
                }
            }
        }
    }
    None
}

#[test]
#[ignore = "manual performance profiling harness"]
fn profile_real_inferno_startup_and_playback() {
    let Some(cs2_root) = find_local_cs2_root() else {
        eprintln!("[PERF] skipped: CS2 install not found");
        return;
    };

    // 1. Replay decode benchmark on real cached .arpl
    let mut replay_store: Option<Arc<NativeReplayStore>> = None;
    if let Some(arpl_path) = find_inferno_arpl() {
        let t_read = Instant::now();
        let bytes = std::fs::read(&arpl_path).expect("read arpl");
        let read_ms = t_read.elapsed().as_secs_f64() * 1000.0;

        let t_dec = Instant::now();
        let data = Arc::new(NativeReplayData::decode(&bytes).expect("decode arpl"));
        let decode_ms = t_dec.elapsed().as_secs_f64() * 1000.0;

        let t_store = Instant::now();
        let store = Arc::new(
            NativeReplayStore::new(Arc::clone(&data), ReplaySupplements::default())
                .expect("build replay store"),
        );
        let store_ms = t_store.elapsed().as_secs_f64() * 1000.0;
        let (s_tick, e_tick) = store.tick_bounds();
        eprintln!(
            "[PERF REPLAY] path={} bytes={} read={read_ms:.1}ms decode={decode_ms:.1}ms store_new={store_ms:.1}ms frames={} ticks={s_tick}..{e_tick}",
            arpl_path.display(),
            bytes.len(),
            store.frame_count(),
        );
        replay_store = Some(store);
    }

    // 2. Warm GPU + Pipeline init benchmark (prime cache first, then measure warm init)
    let cache_dir = std::env::temp_dir().join("vibe-cs-perf-profile-cache");
    {
        let _prime = NativeSceneEngine::new_headless(Some(&cache_dir)).expect("prime gpu");
    }

    let t_gpu = Instant::now();
    let gpu = crate::gpu::GpuContext::new(Some(&cache_dir)).expect("warm gpu");
    let gpu_ms = t_gpu.elapsed().as_secs_f64() * 1000.0;

    let t_from_gpu = Instant::now();
    let mut engine = NativeSceneEngine::from_gpu(gpu, wgpu::TextureFormat::Rgba8Unorm);
    let from_gpu_ms = t_from_gpu.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "[PERF INIT] warm_gpu={gpu_ms:.1}ms from_gpu={from_gpu_ms:.1}ms (pipelines={:.1}ms)",
        engine.pipelines.compile_ms
    );

    // 3. Load CS2 assets
    let t_store_open = Instant::now();
    let store = Arc::new(Cs2AssetStore::open(&cs2_root).expect("open CS2 store"));
    let store_open_ms = t_store_open.elapsed().as_secs_f64() * 1000.0;
    engine.set_asset_store(Arc::clone(&store));

    let sources = store.map_scene_sources("de_inferno").expect("inferno");
    let t_vpk_map = Instant::now();
    let scene = load_native_map_scene(&sources).expect("load inferno");
    let vpk_map_ms = t_vpk_map.elapsed().as_secs_f64() * 1000.0;

    let t_map_gpu = Instant::now();
    let map_upload_ms = engine.load_map_scene("de_inferno".to_owned(), &scene);
    let map_total_ms = t_map_gpu.elapsed().as_secs_f64() * 1000.0;

    let t_actors_vpk = Instant::now();
    let actor_pack = store.load_native_actor_pack().expect("actor pack");
    let actors_vpk_ms = t_actors_vpk.elapsed().as_secs_f64() * 1000.0;

    let t_actors_gpu = Instant::now();
    let actors_gpu_ms = engine.load_actor_pack(&actor_pack);
    let actors_total_ms = t_actors_gpu.elapsed().as_secs_f64() * 1000.0;

    let t_sprites_vpk = Instant::now();
    if let Ok(sprites) = store.load_native_utility_sprites() {
        engine.load_utility_sprites(Arc::new(sprites));
    }
    let sprites_ms = t_sprites_vpk.elapsed().as_secs_f64() * 1000.0;

    let t_vp = Instant::now();
    engine.create_viewport(DEFAULT_VIEWPORT_ID, None);
    let vp_ms = t_vp.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "[PERF LOAD] store_open={store_open_ms:.1}ms vpk_map={vpk_map_ms:.1}ms map_gpu={map_upload_ms:.1}ms(total={map_total_ms:.1}ms) actors_vpk={actors_vpk_ms:.1}ms actors_gpu={actors_gpu_ms:.1}ms(total={actors_total_ms:.1}ms) sprites={sprites_ms:.1}ms viewport_new={vp_ms:.1}ms"
    );

    if let Some(rstore) = replay_store {
        engine.load_replay_for(DEFAULT_VIEWPORT_ID, rstore);
        engine.set_replay_control_for(
            DEFAULT_VIEWPORT_ID,
            ReplayPlaybackControl {
                tick: 78_662.0,
                playing: false,
                rate: 1.0,
                seek_revision: 1,
                view: ReplayViewControl {
                    mode: Some(CameraMode::Pov),
                    show_players: true,
                    show_utilities: true,
                    show_bomb: true,
                    ..ReplayViewControl::default()
                },
            },
        );
    } else {
        engine.session_mut(DEFAULT_VIEWPORT_ID).camera.mode = CameraMode::Free;
        engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
            eye: crate::camera::source_to_world([2230.0, 35.0, 385.0]),
            target: crate::camera::source_to_world([2015.0, 240.0, 185.0]),
            up: Vec3::Y,
            fov_y_deg: 68.0,
        });
    }

    // Measure first frame (includes OffscreenTargets allocation + shader compile)
    let t_first = Instant::now();
    let _ = engine.render_frame_packet(1280, 720, 0.016);
    let first_ms = t_first.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "[PERF FIRST FRAME 720p 4x] total={first_ms:.1}ms timing={:?}",
        engine.last_frame_timing
    );

    // Measure steady playback at 720p (1x & 4x) and 1080p (1x & 4x)
    for (label, w, h, msaa) in [
        ("720p-1x", 1280u32, 720u32, 1u32),
        ("720p-4x", 1280u32, 720u32, 4u32),
        ("1080p-1x", 1920u32, 1080u32, 1u32),
        ("1080p-4x", 1920u32, 1080u32, 4u32),
    ] {
        engine.set_quality_for(
            DEFAULT_VIEWPORT_ID,
            RenderQuality {
                msaa_samples: msaa,
                ..RenderQuality::default()
            },
        );
        // Warm 3 frames (constant seek_revision so ragdolls & decals persist across continuous playback)
        for i in 0..3u32 {
            let tick = 78_662.0 + f64::from(i) * 2.0;
            engine.set_replay_control_for(
                DEFAULT_VIEWPORT_ID,
                ReplayPlaybackControl {
                    tick,
                    playing: false,
                    rate: 1.0,
                    seek_revision: 1,
                    view: ReplayViewControl {
                        mode: Some(CameraMode::Pov),
                        show_players: true,
                        show_utilities: true,
                        show_bomb: true,
                        ..ReplayViewControl::default()
                    },
                },
            );
            let _ = engine.render_frame_packet(w, h, 0.016);
        }
        let mut frame_ms = Vec::with_capacity(20);
        let mut acc = [0.0f64; 4];
        let mut prep_acc = [0.0f64; 7];
        for i in 0..20u32 {
            let tick = 78_668.0 + f64::from(i);
            engine.set_replay_control_for(
                DEFAULT_VIEWPORT_ID,
                ReplayPlaybackControl {
                    tick,
                    playing: false,
                    rate: 1.0,
                    seek_revision: 1,
                    view: ReplayViewControl {
                        mode: Some(CameraMode::Pov),
                        show_players: true,
                        show_utilities: true,
                        show_bomb: true,
                        ..ReplayViewControl::default()
                    },
                },
            );
            let f0 = Instant::now();
            let _ = engine.render_frame_packet(w, h, 0.016);
            frame_ms.push(f0.elapsed().as_secs_f64() * 1000.0);
            let t = engine.last_frame_timing;
            acc[0] += t.cpu_prep_ms / 20.0;
            acc[1] += t.cpu_encode_ms / 20.0;
            acc[2] += t.gpu_wait_ms / 20.0;
            acc[3] += t.readback_copy_ms / 20.0;
            for (a, b) in prep_acc.iter_mut().zip(t.prep_stage_ms) {
                *a += b / 20.0;
            }
        }
        frame_ms.sort_by(f64::total_cmp);
        let avg = frame_ms.iter().sum::<f64>() / frame_ms.len() as f64;
        let p50 = frame_ms[frame_ms.len() / 2];
        let p95 = frame_ms[(frame_ms.len() - 1) * 95 / 100];
        eprintln!(
            "[PERF PLAYBACK {label}] avg={avg:.2}ms ({:.1}fps) p50={p50:.2}ms p95={p95:.2}ms | prep={:.2} encode+submit={:.2} gpu_wait={:.2} readback={:.2} | prep_stages=[cam={:.2} vis={:.2} act={:.2} vm={:.2} vfx={:.2} shd={:.2} uni={:.2}]",
            1000.0 / avg,
            acc[0],
            acc[1],
            acc[2],
            acc[3],
            prep_acc[0],
            prep_acc[1],
            prep_acc[2],
            prep_acc[3],
            prep_acc[4],
            prep_acc[5],
            prep_acc[6],
        );
    }
}
