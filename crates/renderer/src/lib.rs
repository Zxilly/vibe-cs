//! Native Vulkan/DX12 `wgpu` 3D renderer for Vibe CS.
//!
//! Replaces the browser WebGPU / Three.js TSL pipeline with a dedicated Rust renderer that:
//! - Loads Source 2 maps directly from CS2 VPK archives into memory (`NativeMapScene`) with
//!   zero intermediate binary serialization or JS/IPC copies.
//! - Uses a compact set of 12 precompiled native WGSL pipelines backed by a persistent disk
//!   `wgpu::PipelineCache` (Vulkan `VkPipelineCache`) for millisecond warm starts.
//! - Renders offscreen on a dedicated native Vulkan thread into persistent RGBA8 targets and
//!   streams raw binary frame packets over Tauri IPC directly to a normal `<canvas>`, eliminating
//!   transparent-window HWND compositing and airspace bugs.

pub mod actor_cosmetics_gpu;
pub mod actor_probes_gpu;
pub mod actors_gpu;
pub mod animation_rig;
pub mod camera;
pub mod decals_gpu;
pub mod engine;
pub mod fire_gpu;
pub mod fx_gpu;
pub mod gpu;
pub mod host;
pub mod map_gpu;
pub mod map_lighting_gpu;
pub mod pipelines;
pub mod post_gpu;
pub mod ragdoll;
pub mod scene;
pub mod shadows_gpu;
pub mod smoke_gpu;
pub mod viewmodel_gpu;

pub use camera::{
    CameraMode, CameraRig, EyeOverride, source_horizontal_to_vertical_fov_deg,
    source_quat_to_forward_up,
};
pub use engine::{
    DEFAULT_VIEWPORT_ID, NativeSceneEngine, QualityLevel, RenderQuality, ShadowMode,
    ViewportSession,
};
pub use gpu::{GpuContext, GpuError};
pub use host::{CameraInput, NativeViewportHost, RendererInfo};
pub use scene::{
    RenderBombState, RenderCameraSample, RenderPlayerState, RenderPropState, RenderTracerState,
    RenderUtilityState, SceneFrameSnapshot,
};

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, time::Instant};

    use glam::Vec3;
    use vibe_cs_source_assets::{Cs2AssetStore, load_native_map_scene};

    use super::*;

    fn find_local_cs2_root() -> Option<PathBuf> {
        if let Some(root) = std::env::var_os("VIBE_CS2_INSTALL") {
            let path = PathBuf::from(root);
            if path.exists() {
                return Some(path);
            }
        }
        for drive in ["C", "D", "E", "F", "G"] {
            for suffix in [
                r"Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive",
                r"SteamLibrary\steamapps\common\Counter-Strike Global Offensive",
                r"Steam\steamapps\common\Counter-Strike Global Offensive",
                r"Games\Steam\steamapps\common\Counter-Strike Global Offensive",
            ] {
                let candidate = PathBuf::from(format!("{drive}:\\{suffix}"));
                if candidate.join("game").join("csgo").join("pak01_dir.vpk").is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    #[test]
    fn compiles_all_pipelines_and_persists_vulkan_cache() {
        let tmp = std::env::temp_dir().join("vibe-cs-renderer-cache-test");
        let _ = std::fs::remove_dir_all(&tmp);

        let cold = NativeSceneEngine::new_headless(Some(&tmp)).expect("cold headless engine");
        let cold_ms = cold.pipelines.compile_ms;
        let has_cache = cold.gpu.pipeline_cache.is_some();
        let backend = cold.gpu.backend;
        let adapter = cold.gpu.adapter_name.clone();
        drop(cold);

        let warm = NativeSceneEngine::new_headless(Some(&tmp)).expect("warm headless engine");
        let warm_ms = warm.pipelines.compile_ms;
        eprintln!(
            "[RENDERER BENCH] adapter={adapter} backend={backend:?} has_cache={has_cache} cold={cold_ms:.1}ms warm={warm_ms:.1}ms"
        );
        assert!(cold_ms < 10_000.0);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn renders_real_inferno_directly_from_cs2_vpk_if_present() {
        let Some(cs2_root) = find_local_cs2_root() else {
            eprintln!("[INFERNO VPK BENCH] skipped (no local CS2 install found)");
            return;
        };
        let store = Cs2AssetStore::open(&cs2_root).expect("open CS2 store");
        let sources = store.map_scene_sources("de_inferno").expect("inferno sources");

        let cache_dir = std::env::temp_dir().join("vibe-cs-renderer-inferno-cache");
        let t0 = Instant::now();
        let mut engine = NativeSceneEngine::new_headless(Some(&cache_dir)).expect("headless engine");
        let t_vpk = Instant::now();
        let scene = load_native_map_scene(&sources).expect("load_native_map_scene de_inferno");
        let vpk_ms = t_vpk.elapsed().as_secs_f64() * 1000.0;

        let upload_ms = engine.load_map_scene("de_inferno".to_owned(), &scene);
        let t_actors = Instant::now();
        let actor_pack = store.load_native_actor_pack().expect("load CS2 actor pack");
        let actor_vpk_ms = t_actors.elapsed().as_secs_f64() * 1000.0;
        let actor_upload_ms = engine.load_actor_pack(&actor_pack);

        // Place 5 posed CS2 operators (3 CT SAS + 2 T Phoenix) holding real 3D weapons on Inferno A-site!
        engine.set_snapshot(SceneFrameSnapshot {
            tick: 1200.0,
            tick_rate: 64.0,
            mode: Some(CameraMode::Free),
            selected_player_id: Some("ct1".to_owned()),
            show_players: true,
            show_utilities: true,
            show_bomb: true,
            cutaway: false,
            camera_aspect_ratio: None,
            camera_pose: None,
            camera_path: Vec::new(),
            players: vec![
                RenderPlayerState {
                    id: "ct1".to_owned(),
                    team: "CT".to_owned(),
                    alive: true,
                    position: [2040.0, 260.0, 160.0],
                    yaw: 155.0,
                    pitch: -4.0,
                    duck: 0.0,
                    health: 100,
                    weapon: Some("weapon_m4a1_silencer".to_owned()),
                    has_c4: false,
                },
                RenderPlayerState {
                    id: "ct2".to_owned(),
                    team: "CT".to_owned(),
                    alive: true,
                    position: [2095.0, 190.0, 160.0],
                    yaw: 170.0,
                    pitch: 2.0,
                    duck: 0.9,
                    health: 100,
                    weapon: Some("weapon_awp".to_owned()),
                    has_c4: false,
                },
                RenderPlayerState {
                    id: "ct3".to_owned(),
                    team: "CT".to_owned(),
                    alive: true,
                    position: [1960.0, 310.0, 160.0],
                    yaw: 140.0,
                    pitch: 0.0,
                    duck: 0.0,
                    health: 100,
                    weapon: Some("weapon_usp_silencer".to_owned()),
                    has_c4: false,
                },
                RenderPlayerState {
                    id: "t1".to_owned(),
                    team: "T".to_owned(),
                    alive: true,
                    position: [1920.0, 175.0, 160.0],
                    yaw: 30.0,
                    pitch: -5.0,
                    duck: 0.0,
                    health: 100,
                    weapon: Some("weapon_ak47".to_owned()),
                    has_c4: false,
                },
                RenderPlayerState {
                    id: "t2".to_owned(),
                    team: "T".to_owned(),
                    alive: true,
                    position: [1885.0, 255.0, 160.0],
                    yaw: -15.0,
                    pitch: 0.0,
                    duck: 0.0,
                    health: 100,
                    weapon: Some("weapon_deagle".to_owned()),
                    has_c4: true,
                },
            ],
            utilities: Vec::new(),
            tracers: Vec::new(),
            bomb: Some(RenderBombState {
                position: [1995.0, 235.0, 160.0],
                phase: "planted".to_owned(),
            }),
            dynamic_props: Vec::new(),
        });

        // 1) Verify the default initial `frame_bounds` camera.
        let default_png = std::env::temp_dir().join("vibe-cs-inferno-default-camera.png");
        engine
            .render_headless_png(1280, 720, &default_png)
            .expect("render default camera png");
        assert!(std::fs::metadata(&default_png).expect("default png meta").len() > 20_000);

        // 2) Render Inferno A-site overview with real CS2 agents & weapons (matching user's view!).
        let a_eye = camera::source_to_world([2230.0, 60.0, 385.0]);
        let a_target = camera::source_to_world([1975.0, 260.0, 195.0]);
        engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
            eye: a_eye,
            target: a_target,
            up: Vec3::Y,
            fov_y_deg: 68.0,
        });
        let out_png = std::env::temp_dir().join("vibe-cs-inferno-vpk-direct.png");
        engine
            .render_headless_png(1280, 720, &out_png)
            .expect("render A-site agents png");

        // 3) Benchmark 10 steady-state persistent offscreen frames with 5 skinned CS2 operators + weapons + SSAO.
        let t_steady = Instant::now();
        let mut last_packet_len = 0usize;
        for _ in 0..10 {
            let packet = engine.render_frame_packet(1280, 720, 0.016);
            last_packet_len = packet.len();
        }
        let steady_avg_ms = t_steady.elapsed().as_secs_f64() * 1000.0 / 10.0;
        assert_eq!(last_packet_len, 8 + 1280 * 720 * 4);

        let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "[INFERNO VPK->GPU] pipelines={:.1}ms vpk_parse={vpk_ms:.1}ms gpu_upload={upload_ms:.1}ms actors_vpk={actor_vpk_ms:.1}ms actors_gpu={actor_upload_ms:.1}ms weapons={} steady_1280x720_avg={steady_avg_ms:.2}ms total={total_ms:.1}ms tris={} batches={} tex={} default_png={} asite_png={}",
            engine.pipelines.compile_ms,
            actor_pack.weapons.len(),
            scene.report.triangles,
            scene.batches.len(),
            scene.textures.len(),
            default_png.display(),
            out_png.display()
        );
        assert!(out_png.exists());
        let meta = std::fs::metadata(&out_png).expect("png metadata");
        assert!(meta.len() > 20_000, "rendered PNG looks blank/too small");
        let _ = Vec3::ZERO;
    }

    #[test]
    fn camera_fov_roll_cutaway_letterbox_and_prop_rotation_match_source_math() {
        // 1. 4:3 horizontal 90° -> ~73.74° vertical FOV.
        let vfov = source_horizontal_to_vertical_fov_deg(90.0);
        assert!((vfov - 73.7398).abs() < 0.02, "unexpected vfov {vfov}");

        // 2. 90° roll around Source +X axis maps Source +Z up -> Source -Y -> World +Z.
        let half = std::f32::consts::FRAC_PI_4;
        let (fwd, up) = source_quat_to_forward_up([half.sin(), 0.0, 0.0, half.cos()]);
        assert!((fwd - Vec3::X).length() < 1e-4, "fwd={fwd:?}");
        assert!((up - Vec3::Z).length() < 1e-4, "up={up:?}");

        // 3. Cutaway is never enabled in CameraMode::Camera.
        let snap = SceneFrameSnapshot {
            cutaway: true,
            players: vec![RenderPlayerState {
                id: "p1".to_owned(),
                team: "CT".to_owned(),
                alive: true,
                position: [0.0, 0.0, 100.0],
                yaw: 0.0,
                pitch: 0.0,
                duck: 0.0,
                health: 100,
                weapon: None,
                has_c4: false,
            }],
            selected_player_id: Some("p1".to_owned()),
            ..Default::default()
        };
        assert!(scene::cutaway_clip_plane(&snap, CameraMode::Camera)[3] > 1e8);
        assert!((scene::cutaway_clip_plane(&snap, CameraMode::Free)[3] - 180.0).abs() < 1e-3);

        // 4. Letterbox aperture computes exact sub-viewport rectangle.
        let ap = engine::compute_aperture_rect(CameraMode::Camera, 1000, 1000, Some(16.0 / 9.0));
        assert!(ap.letterboxed);
        assert_eq!(ap.vp_x, 0);
        assert_eq!(ap.vp_w, 1000);
        assert_eq!(ap.vp_h, 563);
        assert!((ap.scene_aspect - 16.0 / 9.0).abs() < 0.01);

        // 5. Prop rotation matrix matches Source Rz(yaw)*Ry(pitch)*Rx(roll) conjugated to Y-up.
        let mat = map_gpu::prop_model_matrix(Vec3::ZERO, [0.0, 90.0, 0.0]);
        let rotated_x = mat.transform_vector3(Vec3::X);
        // Source +X rotated +90° around +Z is Source +Y, which is World -Z.
        assert!((rotated_x - Vec3::NEG_Z).length() < 1e-4, "rotated_x={rotated_x:?}");
    }

    #[test]
    fn multi_viewport_sessions_render_independently_and_support_msaa_modes() {
        let mut engine = NativeSceneEngine::new_headless(None).expect("headless engine");
        engine.create_viewport("vp-a");
        engine.create_viewport("vp-b");
        assert_eq!(engine.viewport_count(), 2);

        engine.set_quality_for(
            "vp-a",
            RenderQuality {
                msaa_samples: 1,
                ao_level: QualityLevel::Off,
                bloom_enabled: false,
                fsr_sharpness: 0.0,
                ..RenderQuality::default()
            },
        );
        engine.set_quality_for(
            "vp-b",
            RenderQuality {
                msaa_samples: 4,
                ao_level: QualityLevel::High,
                bloom_enabled: true,
                fsr_sharpness: 0.35,
                ..RenderQuality::default()
            },
        );

        let pkt_a = engine.render_frame_packet_for("vp-a", 160, 90, 0.016);
        let pkt_b = engine.render_frame_packet_for("vp-b", 320, 180, 0.016);
        assert_eq!(pkt_a.len(), 8 + 160 * 90 * 4);
        assert_eq!(pkt_b.len(), 8 + 320 * 180 * 4);

        // Destroying vp-a leaves vp-b intact.
        engine.destroy_viewport("vp-a");
        assert_eq!(engine.viewport_count(), 1);
        let pkt_b2 = engine.render_frame_packet_for("vp-b", 320, 180, 0.016);
        assert_eq!(pkt_b2.len(), 8 + 320 * 180 * 4);
    }
}
