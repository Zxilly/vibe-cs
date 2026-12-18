//! Diagnostics, benchmarks, CS2 install discovery, and PNG luma stats for Inferno verification.

use std::{path::PathBuf, time::Instant};

use glam::Vec3;
use vibe_cs_source_assets::NativeMapScene;

use crate::{CameraMode, DEFAULT_VIEWPORT_ID, EyeOverride, NativeSceneEngine};

pub(super) fn find_local_cs2_root() -> Option<PathBuf> {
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

pub(super) fn log_inferno_diagnostics(engine: &mut NativeSceneEngine, scene: &NativeMapScene) {
    let l = &scene.lighting;
    eprintln!(
        "[INFERNO LIGHTING] sun_color={:?} sky_color={:?} ground_color={:?} exposure={} exposure_params={:?} tonemap={:?} bloom={:?}",
        l.sun_color, l.sky_color, l.ground_color, l.exposure, l.exposure_params, l.tonemap, l.bloom
    );
    if let Some(lut) = l.color_correction.as_ref() {
        let s = lut.size;
        let texel = |o: usize| lut.data.get(o..o + 3).map(<[u8]>::to_vec);
        let ramp: Vec<_> = (0..s)
            .step_by((s / 4).max(1))
            .map(|i| (i, texel(((i * s + i) * s + i) * 4)))
            .collect();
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
    let probes = scene.lighting.actor_probes.as_ref();
    let mats = &scene.materials;
    let cand: Vec<_> = scene
        .batches
        .iter()
        .filter(|b| {
            let m = &mats[b.material];
            m.foliage.is_some()
                || m.transmissive.is_some()
                || (m.two_sided && !m.dont_flip_backface_normals)
        })
        .collect();
    let no_lm: Vec<_> = cand.iter().filter(|b| !b.has_lightmap).collect();
    let vl: Vec<_> = no_lm.iter().filter(|b| !b.vlight.is_empty()).collect();
    let opaque = vl
        .iter()
        .filter(|b| mats[b.material].alpha == vibe_cs_source_assets::NativeAlphaMode::Opaque)
        .count();
    let unlit = scene
        .batches
        .iter()
        .filter(|b| !b.has_lightmap && b.vlight.is_empty())
        .count();
    eprintln!(
        "[INFERNO ACTOR PROBES] boxes={} grid={} cand={} no_lm={} vlight={} opaque={} no_lm_no_vlight={}",
        probes.map_or(0, |p| p.volumes.len()),
        probes.is_some_and(|p| p.grid.is_some()),
        cand.len(),
        no_lm.len(),
        vl.len(),
        opaque,
        unlit,
    );
    for (name, xy) in [
        ("tpov", [-1650.0f32, 400.0]),
        ("tmate1", [-1600.0, 620.0]),
        ("tmate2", [-1700.0, 660.0]),
    ] {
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
    engine
        .render_headless_png(1280, 720, &ao_off_png)
        .expect("render ao-off diag png");
    let (mean, p10, p50, p90) = png_srgb_luma_stats(&ao_off_png);
    eprintln!("[INFERNO A/B] tspawn ao_off mean={mean:.3} p10={p10:.3} p50={p50:.3} p90={p90:.3}");
    engine.set_quality_for(DEFAULT_VIEWPORT_ID, base_quality);
}

pub(super) fn run_inferno_benchmarks(
    engine: &mut NativeSceneEngine,
    a_eye: Vec3,
    a_target: Vec3,
) -> f64 {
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
        for (acc, v) in steady_breakdown.iter_mut().zip([
            t.cpu_prep_ms,
            t.cpu_encode_ms,
            t.gpu_wait_ms,
            t.readback_copy_ms,
        ]) {
            *acc += v / 10.0;
        }
        for (acc, v) in steady_stages.iter_mut().zip(t.prep_stage_ms) {
            *acc += v / 10.0;
        }
    }
    let steady_avg_ms = t_steady.elapsed().as_secs_f64() * 1000.0 / 10.0;
    assert_eq!(last_packet_len, 8 + 1280 * 720 * 4);

    // 5b) Moving / orbiting camera benchmark (30 frames orbiting the overview target) with P50/P95/P99.
    let orbit_off = a_eye - a_target;
    let mut moving_breakdown = [0.0f64; 4];
    let mut moving_frame_ms = Vec::with_capacity(30);
    let t_moving = Instant::now();
    for i in 0..30 {
        let ang = (i as f32) * 0.08;
        let (s, c) = ang.sin_cos();
        let off = Vec3::new(
            orbit_off.x * c - orbit_off.z * s,
            orbit_off.y,
            orbit_off.x * s + orbit_off.z * c,
        );
        engine.session_mut(DEFAULT_VIEWPORT_ID).camera.eye_override = Some(EyeOverride {
            eye: a_target + off,
            target: a_target,
            up: Vec3::Y,
            fov_y_deg: 68.0,
        });
        let f0 = Instant::now();
        let _ = engine.render_frame_packet(1280, 720, 0.016);
        moving_frame_ms.push(f0.elapsed().as_secs_f64() * 1000.0);
        let t = engine.last_frame_timing;
        for (acc, v) in moving_breakdown.iter_mut().zip([
            t.cpu_prep_ms,
            t.cpu_encode_ms,
            t.gpu_wait_ms,
            t.readback_copy_ms,
        ]) {
            *acc += v / 30.0;
        }
    }
    let moving_avg_ms = t_moving.elapsed().as_secs_f64() * 1000.0 / 30.0;
    moving_frame_ms.sort_by(f64::total_cmp);
    let pct_ms = |q: f64| {
        let idx = ((moving_frame_ms.len() - 1) as f64 * q).round() as usize;
        moving_frame_ms[idx]
    };
    eprintln!(
        "[INFERNO PERF] steady_avg={steady_avg_ms:.2}ms (prep={:.2} encode+submit={:.2} gpu_wait={:.2} readback_copy={:.2}) moving_avg={moving_avg_ms:.2}ms (prep={:.2} encode+submit={:.2} gpu_wait={:.2} readback_copy={:.2}) moving_p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms",
        steady_breakdown[0],
        steady_breakdown[1],
        steady_breakdown[2],
        steady_breakdown[3],
        moving_breakdown[0],
        moving_breakdown[1],
        moving_breakdown[2],
        moving_breakdown[3],
        pct_ms(0.50),
        pct_ms(0.95),
        pct_ms(0.99),
        moving_frame_ms.last().copied().unwrap_or(0.0),
    );
    eprintln!(
        "[INFERNO PERF PREP] camera={:.2} map_vis={:.2} actors_anim={:.2} viewmodel={:.2} smoke_fire_fx_decals={:.2} shadows_prep={:.2} uniforms={:.2}",
        steady_stages[0],
        steady_stages[1],
        steady_stages[2],
        steady_stages[3],
        steady_stages[4],
        steady_stages[5],
        steady_stages[6]
    );
    steady_avg_ms
}

/// Mean / p10 / p50 / p90 of Rec.709 luma over the 8-bit sRGB-encoded PNG values.
pub(super) fn png_srgb_luma_stats(path: &std::path::Path) -> (f32, f32, f32, f32) {
    let bytes = std::fs::read(path).expect("read png");
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .expect("png info");
    let mut data = vec![0; reader.output_buffer_size().expect("png buffer size")];
    let info = reader.next_frame(&mut data).expect("png frame");
    data.truncate(info.buffer_size());
    let channels = info.color_type.samples();
    let mut luma: Vec<f32> = data
        .chunks_exact(channels.max(1))
        .map(|px| {
            if channels >= 3 {
                (0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2]))
                    / 255.0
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
