//! Real de_inferno FSR 3 Temporal Quality benchmark: native vs FSR 3 Quality at 1280x720 + luma parity.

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

/// Renders native and FSR 3 Quality (853x480 -> 1280x720, Temporal, MSAA auto-1x) overviews of
/// the same snapshot/camera; saves `verify_inferno_fsr3_quality.png` and prints timings + parity.
pub(super) fn run_inferno_fsr3_quality(
    engine: &mut NativeSceneEngine,
    overview_snap: &SceneFrameSnapshot,
    a_eye: Vec3,
    a_target: Vec3,
    out_dir: &Path,
) -> PathBuf {
    engine.set_snapshot(overview_snap.clone());
    let session = engine.session_mut(DEFAULT_VIEWPORT_ID);
    session.camera.mode = CameraMode::Free;
    session.camera.eye_override = Some(EyeOverride { eye: a_eye, target: a_target, up: Vec3::Y, fov_y_deg: 68.0 });
    let native_quality = session.quality;

    for _ in 0..3 {
        let _ = engine.render_frame_packet(1280, 720, 0.016);
    }
    let native_ms = steady_ms(engine, 10);
    let native_png = std::env::temp_dir().join("vibe_inferno_native_parity_ref.png");
    engine.render_headless_png(1280, 720, &native_png).expect("render native parity reference");

    let mut fsr = native_quality;
    fsr.fsr_mode = FsrMode::Quality;
    fsr.upscaler_method = UpscalerMethod::Temporal;
    engine.set_quality_for(DEFAULT_VIEWPORT_ID, fsr);
    let (rw, rh) = fsr.render_dims(1280, 720);
    let msaa = fsr.effective_msaa_samples();
    for _ in 0..3 {
        let _ = engine.render_frame_packet(1280, 720, 0.016);
    }
    // 20 Halton-jittered temporal frames through the official AMD FidelityFX upscaler, timed.
    let fsr_ms = steady_ms(engine, 20);
    eprintln!(
        "[INFERNO FSR3] official AMD FidelityFX provider version: {} (dispatches, resets)={:?}",
        crate::upscaler_vk::last_provider_version().unwrap_or_else(|| "NONE (FSR 1 fallback)".into()),
        crate::upscaler_vk::dispatch_stats()
    );
    let fsr_png = out_dir.join("verify_inferno_fsr3_quality.png");
    engine.render_headless_png(1280, 720, &fsr_png).expect("render verify_inferno_fsr3_quality.png");
    engine.set_quality_for(DEFAULT_VIEWPORT_ID, native_quality);

    let (n_mean, _, n_p50, _) = png_srgb_luma_stats(&native_png);
    let (f_mean, f_p10, f_p50, f_p90) = png_srgb_luma_stats(&fsr_png);
    let overview_png = out_dir.join("verify_inferno_overview.png");
    let (o_mean, _, o_p50, _) = png_srgb_luma_stats(&overview_png);
    eprintln!(
        "[INFERNO FSR3] render={rw}x{rh} -> 1280x720 msaa={msaa} native_steady={native_ms:.2}ms fsr3_quality_steady={fsr_ms:.2}ms speedup={:.2}x",
        native_ms / fsr_ms.max(1e-6)
    );
    eprintln!(
        "[INFERNO FSR3 LUMA] native mean={n_mean:.3} p50={n_p50:.3} | fsr3 mean={f_mean:.3} p10={f_p10:.3} p50={f_p50:.3} p90={f_p90:.3} | d_mean={:.3} d_p50={:.3} | vs overview.png mean={o_mean:.3} p50={o_p50:.3}",
        f_mean - n_mean,
        f_p50 - n_p50
    );
    assert_eq!((rw, rh), (853, 480), "FSR 3 Quality internal res");
    assert!(f_mean.is_finite() && f_mean > 0.02, "FSR 3 output looks black (mean {f_mean})");
    assert!((f_mean - n_mean).abs() < 0.12, "FSR 3 luma parity off: native {n_mean} vs fsr3 {f_mean}");
    fsr_png
}
