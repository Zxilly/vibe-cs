//! Real de_inferno FSR 3.1.6 & NVIDIA DLSS 4 Quality benchmarks at 1280x720 + PSNR / sharpness parity.

use std::{path::Path, path::PathBuf, time::Instant};

use glam::Vec3;

use super::inferno_bench::png_srgb_luma_stats;
use crate::{
    CameraMode, DEFAULT_VIEWPORT_ID, EyeOverride, NativeSceneEngine, SceneFrameSnapshot,
    engine::{FsrMode, UpscalerMethod},
};

fn steady_ms(engine: &mut NativeSceneEngine, frames: u32) -> f64 {
    let t = Instant::now();
    for _ in 0..frames {
        let packet = engine.render_frame_packet(1280, 720, 0.016);
        assert_eq!(packet.len(), 8 + 1280 * 720 * 4);
    }
    t.elapsed().as_secs_f64() * 1000.0 / f64::from(frames)
}

fn read_png_luma(path: &Path) -> (usize, usize, Vec<f32>) {
    let file = std::fs::File::open(path).expect("open png");
    let dec = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = dec.read_info().expect("png info");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("png buf")];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let stride = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        other => panic!("unexpected png color type {other:?}"),
    };
    let mut luma = Vec::with_capacity((info.width * info.height) as usize);
    for px in buf[..info.buffer_size()].chunks_exact(stride) {
        let l = (0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2]))
            / 255.0;
        luma.push(l);
    }
    (info.width as usize, info.height as usize, luma)
}

/// Returns `(psnr_db, lap_ratio)` comparing `cand_png` against `ref_png`.
fn psnr_and_laplacian_ratio(ref_png: &Path, cand_png: &Path) -> (f64, f64) {
    let (width, height, ref_luma) = read_png_luma(ref_png);
    let (w2, h2, cand_luma) = read_png_luma(cand_png);
    assert_eq!((width, height), (w2, h2));
    let mse = ref_luma
        .iter()
        .zip(&cand_luma)
        .map(|(&rx, &cx)| f64::from(rx - cx).powi(2))
        .sum::<f64>()
        / ref_luma.len() as f64;
    let psnr = 10.0 * (1.0 / mse.max(1e-12)).log10();
    let lap_energy = |img: &[f32]| -> f64 {
        let mut acc = 0.0f64;
        for y in 1..(height - 1) {
            for x in 1..(width - 1) {
                let center = img[y * width + x];
                let lap = 4.0 * center
                    - img[y * width + x - 1]
                    - img[y * width + x + 1]
                    - img[(y - 1) * width + x]
                    - img[(y + 1) * width + x];
                acc += f64::from(lap) * f64::from(lap);
            }
        }
        acc / ((width - 2) * (height - 2)) as f64
    };
    (
        psnr,
        lap_energy(&cand_luma) / lap_energy(&ref_luma).max(1e-12),
    )
}

/// Renders native, official AMD FSR 3.1.6 Quality, and official NVIDIA DLSS 4 Quality
/// (`853x480 -> 1280x720`) overviews of the same snapshot/camera; saves both PNGs and logs metrics.
pub(super) fn run_inferno_upscalers_quality(
    engine: &mut NativeSceneEngine,
    overview_snap: &SceneFrameSnapshot,
    a_eye: Vec3,
    a_target: Vec3,
    out_dir: &Path,
) -> (PathBuf, Option<PathBuf>) {
    engine.set_snapshot(overview_snap.clone());
    let session = engine.session_mut(DEFAULT_VIEWPORT_ID);
    session.camera.mode = CameraMode::Free;
    session.camera.eye_override = Some(EyeOverride {
        eye: a_eye,
        target: a_target,
        up: Vec3::Y,
        fov_y_deg: 68.0,
    });
    let native_quality = session.quality;

    for _ in 0..3 {
        let _ = engine.render_frame_packet(1280, 720, 0.016);
    }
    let native_ms = steady_ms(engine, 10);
    let native_png = std::env::temp_dir().join("vibe_inferno_native_parity_ref.png");
    engine
        .render_headless_png(1280, 720, &native_png)
        .expect("render native parity reference");
    let (n_mean, _, n_p50, _) = png_srgb_luma_stats(&native_png);

    // 1) Official AMD FidelityFX FSR 3.1.6 Quality
    let mut fsr = native_quality;
    fsr.fsr_mode = FsrMode::Quality;
    fsr.upscaler_method = UpscalerMethod::Temporal;
    engine.set_quality_for(DEFAULT_VIEWPORT_ID, fsr);
    let (rw, rh) = fsr.render_dims(1280, 720);
    let msaa = fsr.effective_msaa_samples();
    for _ in 0..4 {
        let _ = engine.render_frame_packet(1280, 720, 0.016);
    }
    let fsr_ms = steady_ms(engine, 20);
    let fsr_png = out_dir.join("verify_inferno_fsr3_quality.png");
    engine
        .render_headless_png(1280, 720, &fsr_png)
        .expect("render verify_inferno_fsr3_quality.png");
    let (f_mean, _, f_p50, _) = png_srgb_luma_stats(&fsr_png);
    let (f_psnr, f_lap) = psnr_and_laplacian_ratio(&native_png, &fsr_png);
    eprintln!(
        "[INFERNO FSR3] provider={} stats={:?} render={rw}x{rh}->1280x720 msaa={msaa} native={native_ms:.2}ms fsr3={fsr_ms:.2}ms speedup={:.2}x psnr={f_psnr:.2}dB lap_ratio={f_lap:.2} d_mean={:.3} d_p50={:.3}",
        crate::upscaler_vk::last_provider_version().unwrap_or_else(|| "NONE".into()),
        crate::upscaler_vk::dispatch_stats(),
        native_ms / fsr_ms.max(1e-6),
        f_mean - n_mean,
        f_p50 - n_p50,
    );
    assert_eq!((rw, rh), (853, 480), "FSR 3 Quality internal res");
    assert!(
        f_mean.is_finite() && f_mean > 0.02,
        "FSR 3 output looks black (mean {f_mean})"
    );
    assert!(
        (f_mean - n_mean).abs() < 0.12,
        "FSR 3 luma parity off: native {n_mean} vs fsr3 {f_mean}"
    );

    // 2) Official NVIDIA DLSS 4 (v310.9.16, Transformer Preset K) Quality
    let dlss_png = if crate::upscaler_vk::dlss_available() {
        let mut dlss = native_quality;
        dlss.fsr_mode = FsrMode::Quality;
        dlss.upscaler_method = UpscalerMethod::Dlss;
        engine.set_quality_for(DEFAULT_VIEWPORT_ID, dlss);
        for _ in 0..4 {
            let _ = engine.render_frame_packet(1280, 720, 0.016);
        }
        let dlss_ms = steady_ms(engine, 20);
        let path = out_dir.join("verify_inferno_dlss_quality.png");
        engine
            .render_headless_png(1280, 720, &path)
            .expect("render verify_inferno_dlss_quality.png");
        let (d_mean, _, d_p50, _) = png_srgb_luma_stats(&path);
        let (d_psnr, d_lap) = psnr_and_laplacian_ratio(&native_png, &path);
        let dlss_stats = crate::upscaler_vk::dlss_dispatch_stats();
        eprintln!(
            "[INFERNO DLSS4] info={} stats={dlss_stats:?} render={rw}x{rh}->1280x720 native={native_ms:.2}ms dlss4={dlss_ms:.2}ms speedup={:.2}x psnr={d_psnr:.2}dB lap_ratio={d_lap:.2} d_mean={:.3} d_p50={:.3}",
            crate::upscaler_vk::last_dlss_info().unwrap_or_else(|| "NONE".into()),
            native_ms / dlss_ms.max(1e-6),
            d_mean - n_mean,
            d_p50 - n_p50,
        );
        assert!(
            dlss_stats.0 >= 20,
            "DLSS 4 must have dispatched live: {dlss_stats:?}"
        );
        assert!(
            d_mean.is_finite() && d_mean > 0.02,
            "DLSS 4 output looks black (mean {d_mean})"
        );
        assert!(
            (d_mean - n_mean).abs() < 0.12,
            "DLSS 4 luma parity off: native {n_mean} vs dlss {d_mean}"
        );
        Some(path)
    } else {
        eprintln!("[INFERNO DLSS4] skipped (DLSS unavailable on this GPU/env)");
        None
    };

    engine.set_quality_for(DEFAULT_VIEWPORT_ID, native_quality);
    (fsr_png, dlss_png)
}
