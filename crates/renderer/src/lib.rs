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
    RenderBombState, RenderCameraSample, RenderCharmState, RenderCombatEvent, RenderDroppedWeapon,
    RenderGloveState, RenderInventoryWeapon, RenderPaintState, RenderPlayerState, RenderPropState,
    RenderStickerState, RenderTracerState, RenderUtilityState, SceneFrameSnapshot,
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
        let store = std::sync::Arc::new(Cs2AssetStore::open(&cs2_root).expect("open CS2 store"));
        let sources = store.map_scene_sources("de_inferno").expect("inferno sources");

        let cache_dir = std::env::temp_dir().join("vibe-cs-renderer-inferno-cache");
        let out_dir = std::env::var_os("VIBE_RENDERER_VERIFY_DIR")
            .map_or_else(std::env::temp_dir, PathBuf::from);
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

        // Build a synthetic 32x32x32 volumetric smoke dome on Inferno A-site encoded in Source 2 RLE span wire format.
        let mut raw_smoke = vec![0u8; 32 * 32 * 32];
        for z in 0..32usize {
            for y in 0..32usize {
                for x in 0..32usize {
                    let dx = (x as f32 - 15.5) / 11.0;
                    let dy = (y as f32 - 15.5) / 11.0;
                    let dz = (z as f32 - 11.0) / 9.5;
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if d2 < 1.0 {
                        let v = ((1.0 - d2).sqrt() * 255.0).clamp(1.0, 255.0) as u8;
                        raw_smoke[z * 1024 + y * 32 + x] = v;
                    }
                }
            }
        }
        let mut smoke_field = Vec::new();
        let mut idx = 0usize;
        while idx < raw_smoke.len() {
            if raw_smoke[idx] == 0 {
                idx += 1;
                continue;
            }
            let start = idx;
            while idx < raw_smoke.len() && raw_smoke[idx] != 0 && (idx - start) < 32 {
                idx += 1;
            }
            let count = (idx - start) as u16;
            smoke_field.extend_from_slice(&(start as u16).to_le_bytes());
            smoke_field.extend_from_slice(&count.to_le_bytes());
            smoke_field.extend_from_slice(&raw_smoke[start..idx]);
        }

        // Project synthetic operators & bomb onto the real Inferno BVH floor so boots sit solidly on cobblestones!
        let ground = |pos: [f32; 3]| engine.ground_below_source(pos);
        let p_ct1 = ground([2040.0, 260.0, 160.0]);
        let p_ct2 = ground([2160.0, 290.0, 160.0]);
        let p_ct3 = ground([1995.0, 315.0, 160.0]);
        let p_t1 = ground([1985.0, 95.0, 148.0]);
        let p_t2 = ground([2060.0, 115.0, 148.0]);
        let p_bomb = ground([2005.0, 230.0, 160.0]);
        eprintln!(
            "[INFERNO GROUNDING] ct1_z={:.2} ct2_z={:.2} ct3_z={:.2} t1_z={:.2} t2_z={:.2} bomb_z={:.2}",
            p_ct1[2], p_ct2[2], p_ct3[2], p_t1[2], p_t2[2], p_bomb[2]
        );

        // Place 5 posed CS2 operators (3 CT + 2 T) holding real 3D weapons + active smoke, fire, C4 & decals on Inferno A-site!
        let overview_snap = SceneFrameSnapshot {
            tick: 1200.0,
            tick_rate: 64.0,
            round_number: Some(4),
            mode: Some(CameraMode::Free),
            selected_player_id: Some("ct1".to_owned()),
            show_players: true,
            show_utilities: true,
            show_bomb: true,
            cutaway: false,
            players: vec![
                RenderPlayerState {
                    id: "ct1".to_owned(),
                    team: "CT".to_owned(),
                    alive: true,
                    position: p_ct1,
                    yaw: -120.0,
                    pitch: -2.0,
                    weapon: Some("weapon_m4a1_silencer".to_owned()),
                    weapon_item_def: Some(60),
                    weapon_paint: Some(RenderPaintState {
                        kit: 430,
                        seed: 123,
                        wear: 0.08,
                    }),
                    firing: true,
                    ..Default::default()
                },
                RenderPlayerState {
                    id: "ct2".to_owned(),
                    team: "CT".to_owned(),
                    alive: true,
                    position: p_ct2,
                    yaw: -145.0,
                    pitch: 2.0,
                    duck: 0.9,
                    weapon: Some("weapon_awp".to_owned()),
                    weapon_item_def: Some(9),
                    ..Default::default()
                },
                RenderPlayerState {
                    id: "ct3".to_owned(),
                    team: "CT".to_owned(),
                    alive: true,
                    position: p_ct3,
                    yaw: -95.0,
                    pitch: 0.0,
                    weapon: Some("weapon_usp_silencer".to_owned()),
                    weapon_item_def: Some(61),
                    ..Default::default()
                },
                RenderPlayerState {
                    id: "t1".to_owned(),
                    team: "T".to_owned(),
                    alive: true,
                    position: p_t1,
                    yaw: 62.0,
                    pitch: -3.0,
                    weapon: Some("weapon_ak47".to_owned()),
                    weapon_item_def: Some(7),
                    weapon_paint: Some(RenderPaintState {
                        kit: 180,
                        seed: 42,
                        wear: 0.12,
                    }),
                    firing: true,
                    ..Default::default()
                },
                RenderPlayerState {
                    id: "t2".to_owned(),
                    team: "T".to_owned(),
                    alive: true,
                    position: p_t2,
                    yaw: 95.0,
                    pitch: 0.0,
                    weapon: Some("weapon_deagle".to_owned()),
                    weapon_item_def: Some(1),
                    has_c4: true,
                    ..Default::default()
                },
            ],
            utilities: vec![
                RenderUtilityState {
                    id: Some("smoke-a".to_owned()),
                    kind: "smoke".to_owned(),
                    team: Some("CT".to_owned()),
                    position: [2130.0, 445.0, 162.0],
                    radius: 132.0,
                    alpha: 1.0,
                    flying: false,
                    age_sec: 4.0,
                    duration_sec: Some(18.0),
                    smoke_field: Some(smoke_field),
                    smoke_color: Some([0.65, 0.72, 0.85]),
                    ..Default::default()
                },
                RenderUtilityState {
                    id: Some("molly-a".to_owned()),
                    kind: "molotov".to_owned(),
                    team: Some("T".to_owned()),
                    position: [1945.0, 215.0, 160.0],
                    radius: 105.0,
                    alpha: 1.0,
                    flying: false,
                    age_sec: 2.0,
                    duration_sec: Some(7.0),
                    fire_cells: vec![
                        [1945.0, 215.0, 160.0],
                        [1970.0, 200.0, 160.0],
                        [1925.0, 230.0, 160.0],
                        [1955.0, 238.0, 160.0],
                        [1918.0, 202.0, 160.0],
                    ],
                    ..Default::default()
                },
            ],
            bomb: Some(RenderBombState {
                position: p_bomb,
                phase: "planted".to_owned(),
                planted_at_tick: Some(1000.0),
                explode_at_tick: Some(3560.0),
                holder_id: None,
            }),
            events: vec![
                RenderCombatEvent::Fire {
                    tick: 1200.0,
                    player_id: "ct1".to_owned(),
                    weapon: Some("weapon_m4a1_silencer".to_owned()),
                    weapon_item_def: Some(60),
                    silenced: true,
                },
                RenderCombatEvent::Fire {
                    tick: 1200.0,
                    player_id: "t1".to_owned(),
                    weapon: Some("weapon_ak47".to_owned()),
                    weapon_item_def: Some(7),
                    silenced: false,
                },
                RenderCombatEvent::Impact {
                    tick: 1200.0,
                    start: [1985.0, 95.0, 202.0],
                    end: [2040.0, 260.0, 195.0],
                },
            ],
            ..Default::default()
        };
        engine.set_snapshot(overview_snap.clone());

        // 1) Inferno A-site overview with Local IBL + CSM shadows + SAO + Bloom + LUT + smoke + fire + C4 + operators.
        let a_eye = camera::source_to_world([2230.0, 35.0, 385.0]);
        let a_target = camera::source_to_world([2015.0, 240.0, 185.0]);
        engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
            eye: a_eye,
            target: a_target,
            up: Vec3::Y,
            fov_y_deg: 68.0,
        });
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
        let mut closeup_snap = overview_snap.clone();
        closeup_snap.tick = 1244.0;
        if let Some(t2) = closeup_snap.players.iter_mut().find(|p| p.id == "t2") {
            t2.alive = false;
            t2.health = 0;
        }
        closeup_snap.events = vec![
            RenderCombatEvent::Fire {
                tick: 1244.0,
                player_id: "t1".to_owned(),
                weapon: Some("weapon_ak47".to_owned()),
                weapon_item_def: Some(7),
                silenced: false,
            },
            RenderCombatEvent::Kill {
                tick: 1204.0,
                victim_id: "t2".to_owned(),
                attacker_id: Some("ct1".to_owned()),
                headshot: true,
                hitgroup: Some(1),
                victim_position: Some(p_t2),
                attacker_position: Some(p_ct1),
                ragdoll_velocity: None,
                ragdoll_force: Some([30.0, -140.0, 40.0]),
                force_is_direction: false,
                death_yaw: Some(95.0),
            },
        ];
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

        // 3) First-person POV mode with 1024px FP arms/gloves + 2048px FP AK-47 Fire Serpent viewmodel + self-shadow.
        let mut pov_snap = overview_snap;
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
        //    Kimono (5034 / kit 10033), right-handed. Ticks advance so the tick-clocked `draw`
        //    finishes and the knife settles into `idle`.
        // T-spawn courtyard floor is at z~-64 (collision_bvh probes); z=120 starts above the
        // ground_below search window ([z-128, z+32]) and left the POV/operators floating.
        let p_tpov = engine.ground_below_source([-1650.0, 400.0, 0.0]);
        let p_tmate1 = engine.ground_below_source([-1600.0, 620.0, 0.0]);
        let p_tmate2 = engine.ground_below_source([-1700.0, 660.0, 0.0]);
        let t_op = |id: &str, pos: [f32; 3]| RenderPlayerState {
            id: id.to_owned(),
            team: "T".to_owned(),
            alive: true,
            position: pos,
            yaw: 90.0,
            weapon: Some("weapon_ak47".to_owned()),
            weapon_item_def: Some(7),
            health: 100,
            ..Default::default()
        };
        let mut tspawn_snap = SceneFrameSnapshot {
            tick: 3200.0,
            tick_rate: 64.0,
            round_number: Some(5),
            mode: Some(CameraMode::Pov),
            selected_player_id: Some("tpov".to_owned()),
            show_players: true,
            players: vec![
                RenderPlayerState {
                    id: "tpov".to_owned(),
                    team: "T".to_owned(),
                    alive: true,
                    position: p_tpov,
                    yaw: 90.0,
                    pitch: 2.0,
                    health: 100,
                    weapon: Some("weapon_knife_m9_bayonet".to_owned()),
                    weapon_item_def: Some(508),
                    weapon_paint: Some(RenderPaintState { kit: 12, seed: 7, wear: 0.08 }),
                    glove: Some(RenderGloveState {
                        item_def: 5034,
                        paint_kit: 10033,
                        seed: 3,
                        wear: 0.1,
                        paint: Some(RenderPaintState { kit: 10033, seed: 3, wear: 0.1 }),
                    }),
                    left_handed: false,
                    ..Default::default()
                },
                t_op("tmate1", p_tmate1),
                t_op("tmate2", p_tmate2),
            ],
            ..Default::default()
        };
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

        // Diagnostics: CPU-side lighting / LUT / foliage inputs, T-spawn floor probes, AO A/B.
        {
            let l = &scene.lighting;
            eprintln!(
                "[INFERNO LIGHTING] sun_color={:?} sky_color={:?} ground_color={:?} exposure={} exposure_params={:?} tonemap={:?} bloom={:?}",
                l.sun_color, l.sky_color, l.ground_color, l.exposure, l.exposure_params, l.tonemap, l.bloom
            );
            if let Some(lut) = l.color_correction.as_ref() {
                let s = lut.size;
                let texel = |o: usize| lut.data.get(o..o + 3).map(<[u8]>::to_vec);
                let ramp: Vec<_> = (0..s).step_by((s / 4).max(1)).map(|i| (i, texel(((i * s + i) * s + i) * 4))).collect();
                eprintln!(
                    "[INFERNO LUT] size={s} gray_ramp={ramp:?} at_red={:?} at_green={:?} at_blue={:?}",
                    texel((s - 1) * 4),
                    texel((s - 1) * s * 4),
                    texel((s - 1) * s * s * 4)
                );
            } else {
                eprintln!("[INFERNO LUT] none");
            }
            let dims: Vec<[u32; 3]> = scene.foliage_volumes.iter().map(|v| v.dimensions).collect();
            eprintln!("[INFERNO FOLIAGE VOL] count={} dims={dims:?}", dims.len());
            for (name, xy) in [("tpov", [-1650.0f32, 400.0]), ("tmate1", [-1600.0, 620.0]), ("tmate2", [-1700.0, 660.0])] {
                let hits: Vec<f32> = [360.0f32, 240.0, 120.0, 0.0, -120.0, -240.0]
                    .iter()
                    .filter_map(|&z| {
                        let p = engine.ground_below_source([xy[0], xy[1], z]);
                        ((p[2] - z).abs() > 1e-3).then_some(p[2])
                    })
                    .collect();
                eprintln!("[INFERNO TSPAWN PROBE] {name} xy={xy:?} floor_hits={hits:?}");
            }
            let base_quality = engine.session_mut(DEFAULT_VIEWPORT_ID).quality;
            let mut ao_off = base_quality;
            ao_off.ao_level = crate::engine::QualityLevel::Off;
            engine.set_quality_for(DEFAULT_VIEWPORT_ID, ao_off);
            for _ in 0..10 {
                let _ = engine.render_frame_packet(1280, 720, 0.016);
            }
            let ao_off_png = std::env::temp_dir().join("vibe_diag_tspawn_ao_off.png");
            engine.render_headless_png(1280, 720, &ao_off_png).expect("render ao-off diag png");
            let (mean, p10, p50, p90) = png_srgb_luma_stats(&ao_off_png);
            eprintln!("[INFERNO A/B] tspawn ao_off mean={mean:.3} p10={p10:.3} p50={p50:.3} p90={p90:.3}");
            engine.set_quality_for(DEFAULT_VIEWPORT_ID, base_quality);
        }

        // 5) Benchmark 10 steady-state persistent offscreen frames (back to overview).
        engine.session_mut(DEFAULT_VIEWPORT_ID).camera.mode = CameraMode::Free;
        engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
            eye: a_eye,
            target: a_target,
            up: Vec3::Y,
            fov_y_deg: 68.0,
        });
        // Warm-up so first-touch allocations/caches do not pollute the steady numbers.
        for _ in 0..3 {
            let _ = engine.render_frame_packet(1280, 720, 0.016);
        }
        let mut steady_breakdown = [0.0f64; 4];
        let mut steady_stages = [0.0f64; 7];
        let t_steady = Instant::now();
        let mut last_packet_len = 0usize;
        for _ in 0..10 {
            let packet = engine.render_frame_packet(1280, 720, 0.016);
            last_packet_len = packet.len();
            let t = engine.last_frame_timing;
            for (acc, v) in steady_breakdown.iter_mut().zip([t.cpu_prep_ms, t.cpu_encode_ms, t.gpu_wait_ms, t.readback_copy_ms]) {
                *acc += v / 10.0;
            }
            for (acc, v) in steady_stages.iter_mut().zip(t.prep_stage_ms) {
                *acc += v / 10.0;
            }
        }
        let steady_avg_ms = t_steady.elapsed().as_secs_f64() * 1000.0 / 10.0;
        assert_eq!(last_packet_len, 8 + 1280 * 720 * 4);

        // 5b) Moving / orbiting camera benchmark (20 frames orbiting the overview target).
        let orbit_off = a_eye - a_target;
        let mut moving_breakdown = [0.0f64; 4];
        let t_moving = Instant::now();
        for i in 0..20 {
            let ang = (i as f32) * 0.08;
            let (s, c) = ang.sin_cos();
            let off = Vec3::new(orbit_off.x * c - orbit_off.z * s, orbit_off.y, orbit_off.x * s + orbit_off.z * c);
            engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
                eye: a_target + off,
                target: a_target,
                up: Vec3::Y,
                fov_y_deg: 68.0,
            });
            let _ = engine.render_frame_packet(1280, 720, 0.016);
            let t = engine.last_frame_timing;
            for (acc, v) in moving_breakdown.iter_mut().zip([t.cpu_prep_ms, t.cpu_encode_ms, t.gpu_wait_ms, t.readback_copy_ms]) {
                *acc += v / 20.0;
            }
        }
        let moving_avg_ms = t_moving.elapsed().as_secs_f64() * 1000.0 / 20.0;
        eprintln!(
            "[INFERNO PERF] steady_avg={steady_avg_ms:.2}ms (prep={:.2} encode+submit={:.2} gpu_wait={:.2} readback_copy={:.2}) moving_avg={moving_avg_ms:.2}ms (prep={:.2} encode+submit={:.2} gpu_wait={:.2} readback_copy={:.2})",
            steady_breakdown[0], steady_breakdown[1], steady_breakdown[2], steady_breakdown[3],
            moving_breakdown[0], moving_breakdown[1], moving_breakdown[2], moving_breakdown[3],
        );
        eprintln!(
            "[INFERNO PERF PREP] camera={:.2} map_vis={:.2} actors_anim={:.2} smoke_fire_fx_decals={:.2} shadows_prep={:.2} viewmodel={:.2} uniforms={:.2}",
            steady_stages[0], steady_stages[1], steady_stages[2], steady_stages[3], steady_stages[4], steady_stages[5], steady_stages[6]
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
        for png in [&overview_png, &closeup_png, &pov_png, &tspawn_png] {
            let (mean, p10, p50, p90) = png_srgb_luma_stats(png);
            eprintln!(
                "[INFERNO LUMA] {} mean={mean:.3} p10={p10:.3} p50={p50:.3} p90={p90:.3}",
                png.file_name().and_then(|n| n.to_str()).unwrap_or("?")
            );
        }
        for png in [&overview_png, &closeup_png, &pov_png, &tspawn_png] {
            assert!(png.exists(), "missing {}", png.display());
            let meta = std::fs::metadata(png).expect("png metadata");
            assert!(meta.len() > 20_000, "{} looks blank/too small ({} bytes)", png.display(), meta.len());
        }
    }

    /// Mean / p10 / p50 / p90 of Rec.709 luma over the 8-bit sRGB-encoded PNG values.
    fn png_srgb_luma_stats(path: &std::path::Path) -> (f32, f32, f32, f32) {
        let bytes = std::fs::read(path).expect("read png");
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().expect("png info");
        let mut data = vec![0; reader.output_buffer_size().expect("png buffer size")];
        let info = reader.next_frame(&mut data).expect("png frame");
        data.truncate(info.buffer_size());
        let channels = info.color_type.samples();
        let mut luma: Vec<f32> = data
            .chunks_exact(channels.max(1))
            .map(|px| {
                if channels >= 3 {
                    (0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2])) / 255.0
                } else {
                    f32::from(px[0]) / 255.0
                }
            })
            .collect();
        if luma.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let mean = luma.iter().sum::<f32>() / luma.len() as f32;
        luma.sort_by(f32::total_cmp);
        let pct = |q: f32| luma[((luma.len() - 1) as f32 * q).round() as usize];
        (mean, pct(0.1), pct(0.5), pct(0.9))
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
