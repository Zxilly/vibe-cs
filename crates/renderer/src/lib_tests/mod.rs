//! Root-level renderer integration & Inferno VPK verification tests.

mod inferno_bench;
mod inferno_forensics;
mod inferno_fsr3;
mod inferno_helpers;
mod mirage_ao;
mod overlay_contrast;
#[cfg(windows)]
mod surface_present;

use std::{path::PathBuf, time::Instant};

use glam::Vec3;
use vibe_cs_source_assets::{Cs2AssetStore, load_native_map_scene};

use self::{
    inferno_bench::{
        find_local_cs2_root, log_inferno_diagnostics, png_srgb_luma_stats, run_inferno_benchmarks,
    },
    inferno_helpers::{
        build_inferno_closeup_snapshot, build_inferno_overview_snapshot,
        build_inferno_tspawn_snapshot, build_synthetic_smoke_field, ground_inferno_site_positions,
    },
};
use super::*;

#[test]
fn compiles_all_pipelines_and_persists_vulkan_cache() {
    let tmp = std::env::temp_dir().join("vibe-cs-renderer-cache-test");
    let _ = std::fs::remove_dir_all(&tmp);

    let cold = NativeSceneEngine::new_headless(Some(&tmp)).expect("cold headless engine");
    let samples = cold
        .gpu
        .resolve_sample_count(RenderQuality::default().effective_msaa_samples());
    // A missing count would silently fall back to the only available variant.
    let set = &cold.pipelines;
    assert_eq!(
        std::ptr::eq(set.variant(1), set.variant(samples)),
        samples == 1
    );
    assert_eq!(
        std::ptr::eq(set.map_full.variant(1), set.map_full.variant(samples)),
        samples == 1
    );
    assert_eq!(
        std::ptr::eq(set.actor_pbr.variant(1), set.actor_pbr.variant(samples)),
        samples == 1
    );
    let hardware = cold.gpu.adapter.get_info().device_type != wgpu::DeviceType::Cpu;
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
    if hardware {
        assert!(cold_ms < 10_000.0);
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn renders_real_inferno_directly_from_cs2_vpk_if_present() {
    let Some(cs2_root) = find_local_cs2_root() else {
        eprintln!("[INFERNO VPK BENCH] skipped (no local CS2 install found)");
        return;
    };
    let store = std::sync::Arc::new(Cs2AssetStore::open(&cs2_root).expect("open CS2 store"));
    let sources = store
        .map_scene_sources("de_inferno")
        .expect("inferno sources");

    let cache_dir = std::env::temp_dir().join("vibe-cs-renderer-inferno-cache");
    let out_dir =
        std::env::var_os("VIBE_RENDERER_VERIFY_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let _ = std::fs::create_dir_all(&out_dir);

    let t0 = Instant::now();
    let mut engine = NativeSceneEngine::new_headless(Some(&cache_dir)).expect("headless engine");
    engine.set_asset_store(std::sync::Arc::clone(&store));

    let t_vpk = Instant::now();
    let scene = load_native_map_scene(&sources).expect("load_native_map_scene de_inferno");
    let vpk_ms = t_vpk.elapsed().as_secs_f64() * 1000.0;

    let upload_ms = engine.load_map_scene("de_inferno".to_owned(), &scene);
    let t_actors = Instant::now();
    let actor_pack = store.load_native_actor_pack().expect("load CS2 actor pack");
    let actor_vpk_ms = t_actors.elapsed().as_secs_f64() * 1000.0;
    let actor_upload_ms = engine.load_actor_pack(&actor_pack);
    if let Ok(sprites) = store.load_native_utility_sprites() {
        engine.load_utility_sprites(std::sync::Arc::new(sprites));
    }

    let smoke_field = build_synthetic_smoke_field();
    let site_pos = ground_inferno_site_positions(&engine);
    let overview_snap = build_inferno_overview_snapshot(&site_pos, smoke_field);
    engine.set_snapshot(overview_snap.clone());

    // 1) Inferno A-site overview with Local IBL + CSM shadows + SAO + Bloom + LUT + smoke + fire + C4 + operators.
    // Exercise 1x MSAA (the live desktop default with read-only Pass-3 depth sharing) before 4x captures.
    engine.set_quality_for(
        DEFAULT_VIEWPORT_ID,
        RenderQuality {
            msaa_samples: 1,
            ..RenderQuality::default()
        },
    );
    let a_eye = camera::source_to_world([2230.0, 35.0, 385.0]);
    let a_target = camera::source_to_world([2015.0, 240.0, 185.0]);
    engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
        eye: a_eye,
        target: a_target,
        up: Vec3::Y,
        fov_y_deg: 68.0,
    });
    let pkt_1x = engine.render_frame_packet(1280, 720, 0.016);
    assert_eq!(
        pkt_1x.len(),
        8 + 1280 * 720 * 4,
        "1x MSAA Inferno overview frame"
    );
    engine.set_quality_for(DEFAULT_VIEWPORT_ID, RenderQuality::default());

    let overview_png = out_dir.join("verify_inferno_overview.png");
    // Warm 2 frames so auto-exposure & temporal animations settle cleanly.
    let _ = engine.render_frame_packet(1280, 720, 0.016);
    engine
        .render_headless_png(1280, 720, &overview_png)
        .expect("render verify_inferno_overview.png");
    eprintln!(
        "[INFERNO EXPOSURE] overview gpu_adapted={:?}",
        engine.read_adapted_exposure(DEFAULT_VIEWPORT_ID)
    );

    // 2) Close-up on CT/T operators in combat (muzzle flash, settled ragdoll corpse, skinned weapons, probe lighting, shadows).
    let closeup_snap = build_inferno_closeup_snapshot(&overview_snap, &site_pos);
    engine.set_snapshot(closeup_snap);
    let c_eye = camera::source_to_world([2145.0, 15.0, 212.0]);
    let c_target = camera::source_to_world([2025.0, 185.0, 178.0]);
    engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
        eye: c_eye,
        target: c_target,
        up: Vec3::Y,
        fov_y_deg: 58.0,
    });
    let _ = engine.render_frame_packet(1280, 720, 0.016);
    let closeup_png = out_dir.join("verify_inferno_closeup.png");
    engine
        .render_headless_png(1280, 720, &closeup_png)
        .expect("render verify_inferno_closeup.png");
    eprintln!(
        "[INFERNO EXPOSURE] closeup gpu_adapted={:?}",
        engine.read_adapted_exposure(DEFAULT_VIEWPORT_ID)
    );

    // 3) First-person POV mode with 1024px FP arms/gloves + 2048px FP AK-47 Fire Serpent viewmodel.
    let mut pov_snap = overview_snap.clone();
    pov_snap.tick = 1245.0;
    pov_snap.mode = Some(CameraMode::Pov);
    pov_snap.selected_player_id = Some("t1".to_owned());
    pov_snap.events.clear();
    engine.set_snapshot(pov_snap);
    let _ = engine.render_frame_packet(1280, 720, 0.016);
    let pov_png = out_dir.join("verify_inferno_pov.png");
    engine
        .render_headless_png(1280, 720, &pov_png)
        .expect("render verify_inferno_pov.png");
    eprintln!(
        "[INFERNO EXPOSURE] pov gpu_adapted={:?}",
        engine.read_adapted_exposure(DEFAULT_VIEWPORT_ID)
    );

    // 4) Inferno T-spawn POV: shaded courtyard facing the B archway with T operators ahead,
    //    first-person M9 Bayonet | Crimson Web (508 / kit 12) + Specialist Gloves | Crimson
    //    Kimono (5034 / kit 10033), right-handed.
    let p_tpov = engine.ground_below_source([-1650.0, 400.0, 0.0]);
    let p_tmate1 = engine.ground_below_source([-1600.0, 620.0, 0.0]);
    let p_tmate2 = engine.ground_below_source([-1700.0, 660.0, 0.0]);
    let mut tspawn_snap = build_inferno_tspawn_snapshot(p_tpov, p_tmate1, p_tmate2);
    for step in 0..10 {
        tspawn_snap.tick = 3200.0 + f64::from(step) * 16.0;
        engine.set_snapshot(tspawn_snap.clone());
        let _ = engine.render_frame_packet(1280, 720, 0.016);
    }
    let tspawn_png = out_dir.join("verify_inferno_tspawn_pov.png");
    engine
        .render_headless_png(1280, 720, &tspawn_png)
        .expect("render verify_inferno_tspawn_pov.png");
    eprintln!(
        "[INFERNO EXPOSURE] tspawn_pov gpu_adapted={:?}",
        engine.read_adapted_exposure(DEFAULT_VIEWPORT_ID)
    );

    // 5) T-spawn arcade (RUSTICANELLA approximation): free camera behind the POV slot, raised pitch so
    //    shaded walls, vaulted ceiling and the two T operators share the frame; yawed right so the
    //    left sky strip stays out of frame (RUSTICANELLA doors, planter, van, bells ceiling).
    let mut rust_snap = tspawn_snap.clone();
    rust_snap.mode = Some(CameraMode::Free);
    engine.set_snapshot(rust_snap);
    engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
        eye: camera::source_to_world([p_tpov[0], p_tpov[1] - 140.0, p_tpov[2] + 64.0]),
        target: camera::source_to_world([p_tpov[0] - 60.0, p_tpov[1] + 260.0, p_tpov[2] + 140.0]),
        up: Vec3::Y,
        fov_y_deg: 68.0,
    });
    for _ in 0..6 {
        let _ = engine.render_frame_packet(1280, 720, 0.016);
    }
    let rust_png = out_dir.join("verify_inferno_tspawn_rusticanella.png");
    engine
        .render_headless_png(1280, 720, &rust_png)
        .expect("render verify_inferno_tspawn_rusticanella.png");
    eprintln!(
        "[INFERNO EXPOSURE] tspawn_rusticanella gpu_adapted={:?}",
        engine.read_adapted_exposure(DEFAULT_VIEWPORT_ID)
    );

    log_inferno_diagnostics(&mut engine, &scene);
    let steady_avg_ms = run_inferno_benchmarks(&mut engine, a_eye, a_target);
    let (fsr3_png, dlss_png) = inferno_fsr3::run_inferno_upscalers_quality(
        &mut engine,
        &overview_snap,
        a_eye,
        a_target,
        &out_dir,
    );

    let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "[INFERNO VPK->GPU] pipelines={:.1}ms vpk_parse={vpk_ms:.1}ms gpu_upload={upload_ms:.1}ms actors_vpk={actor_vpk_ms:.1}ms actors_gpu={actor_upload_ms:.1}ms weapons={} steady_1280x720_avg={steady_avg_ms:.2}ms total={total_ms:.1}ms tris={} batches={} tex={} overview_png={} closeup_png={} pov_png={}",
        engine.pipelines.compile_ms,
        actor_pack.weapons.len(),
        scene.report.triangles,
        scene.batches.len(),
        scene.textures.len(),
        overview_png.display(),
        closeup_png.display(),
        pov_png.display()
    );
    eprintln!("[INFERNO POV GROUND] tpov={p_tpov:?} tmate1={p_tmate1:?} tmate2={p_tmate2:?}");
    for png in [
        &overview_png,
        &closeup_png,
        &pov_png,
        &tspawn_png,
        &rust_png,
    ] {
        let (mean, p10, p50, p90) = png_srgb_luma_stats(png);
        eprintln!(
            "[INFERNO LUMA] {} mean={mean:.3} p10={p10:.3} p50={p50:.3} p90={p90:.3}",
            png.file_name().and_then(|n| n.to_str()).unwrap_or("?")
        );
    }
    for png in [
        &overview_png,
        &closeup_png,
        &pov_png,
        &tspawn_png,
        &rust_png,
        &fsr3_png,
    ]
    .into_iter()
    .chain(dlss_png.as_ref())
    {
        assert!(png.exists(), "missing {}", png.display());
        let meta = std::fs::metadata(png).expect("png metadata");
        assert!(
            meta.len() > 20_000,
            "{} looks blank/too small ({} bytes)",
            png.display(),
            meta.len()
        );
    }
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
            ..Default::default()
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
    assert!(
        (rotated_x - Vec3::NEG_Z).length() < 1e-4,
        "rotated_x={rotated_x:?}"
    );
}

#[test]
fn multi_viewport_sessions_render_independently_and_support_msaa_modes() {
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless engine");
    engine.create_viewport("vp-a", None);
    engine.create_viewport("vp-b", None);
    assert_eq!(engine.viewport_count(), 2);

    engine.set_quality_for(
        "vp-a",
        RenderQuality {
            msaa_samples: 1,
            ao_level: QualityLevel::Off,
            bloom_enabled: false,
            fsr_sharpness: 0.0,
            fsr_mode: crate::FsrMode::default(),
            upscaler_method: crate::UpscalerMethod::default(),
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
            fsr_mode: crate::FsrMode::default(),
            upscaler_method: crate::UpscalerMethod::default(),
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
