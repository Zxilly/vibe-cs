//! FSR 3 temporal upscaler unit tests: Halton jitter, phase count, projection sign, camera cuts, policy.

use glam::{Mat4, Vec3, Vec4};

use crate::engine::{
    FsrMode, RenderQuality, UpscalerMethod,
    jitter::{HistoryKey, halton, is_camera_cut, jitter_offset, jitter_phase_count, jitter_projection},
};

#[test]
fn halton_2_3_sequence_matches_reference() {
    let b2: Vec<f32> = (1..=4).map(|i| halton(i, 2)).collect();
    let b3: Vec<f32> = (1..=4).map(|i| halton(i, 3)).collect();
    assert_eq!(b2, vec![0.5, 0.25, 0.75, 0.125]);
    for (a, b) in b3.iter().zip([1.0 / 3.0, 2.0 / 3.0, 1.0 / 9.0, 4.0 / 9.0]) {
        assert!((a - b).abs() < 1e-6);
    }
    for i in 0..64 {
        let [jx, jy] = jitter_offset(i, 32);
        assert!((-0.5..=0.5).contains(&jx) && (-0.5..=0.5).contains(&jy));
    }
    assert_eq!(jitter_offset(3, 8), jitter_offset(11, 8));
}

#[test]
fn adaptive_phase_count_follows_ratio() {
    assert_eq!(jitter_phase_count(1.0), 8);
    assert_eq!(jitter_phase_count(1.3), 14);
    assert_eq!(jitter_phase_count(1.5), 18);
    assert_eq!(jitter_phase_count(1.7), 24);
    assert_eq!(jitter_phase_count(2.0), 32);
    assert_eq!(jitter_phase_count(3.0), 32);
}

#[test]
#[allow(clippy::many_single_char_names)]
fn jitter_projection_shifts_by_exact_render_pixels() {
    let (w, h) = (1280_u32, 720_u32);
    let (f, a, n, z) = (1.0 / 0.6_f32.tan(), w as f32 / h as f32, 4.0_f32, 24_000.0_f32);
    let proj = Mat4::from_cols(
        Vec4::new(f / a, 0.0, 0.0, 0.0),
        Vec4::new(0.0, f, 0.0, 0.0),
        Vec4::new(0.0, 0.0, z / (n - z), -1.0),
        Vec4::new(0.0, 0.0, n * z / (n - z), 0.0),
    );
    let p = Vec4::new(30.0, -12.0, -500.0, 1.0);
    let to_px = |m: Mat4| {
        let c = m * p;
        let ndc = c.truncate() / c.w;
        ((ndc.x * 0.5 + 0.5) * w as f32, (0.5 - ndc.y * 0.5) * h as f32)
    };
    let (x0, y0) = to_px(proj);
    let (x1, y1) = to_px(jitter_projection(proj, [0.25, -0.375], w, h));
    assert!((x1 - x0 - 0.25).abs() < 1e-3, "x shift {}", x1 - x0);
    assert!((y1 - y0 + 0.375).abs() < 1e-3, "y shift {}", y1 - y0);
}

#[test]
fn camera_cut_detection() {
    let base = HistoryKey { eye: Vec3::ZERO, forward: Vec3::X, dims: [853, 480, 1280, 720], map_generation: 1 };
    assert!(is_camera_cut(None, &base));
    assert!(!is_camera_cut(Some(&base), &HistoryKey { eye: Vec3::new(10.0, 0.0, 0.0), ..base }));
    assert!(is_camera_cut(Some(&base), &HistoryKey { eye: Vec3::new(300.0, 0.0, 0.0), ..base }));
    assert!(is_camera_cut(Some(&base), &HistoryKey { forward: Vec3::Y, ..base }));
    assert!(is_camera_cut(Some(&base), &HistoryKey { dims: [640, 360, 1280, 720], ..base }));
    assert!(is_camera_cut(Some(&base), &HistoryKey { map_generation: 2, ..base }));
}

#[test]
fn fsr_policy_render_dims_and_msaa() {
    let mut q = RenderQuality::default();
    assert_eq!(q.fsr_mode, FsrMode::Off);
    assert_eq!(q.render_dims(1920, 1080), (1920, 1080));
    q.fsr_mode = FsrMode::Quality;
    assert_eq!(q.render_dims(1920, 1080), (1280, 720));
    assert_eq!(q.effective_msaa_samples(), 1);
    q.upscaler_method = UpscalerMethod::Spatial;
    assert_eq!(q.effective_msaa_samples(), q.msaa_samples);
    q.fsr_mode = FsrMode::Performance;
    assert_eq!(q.render_dims(1920, 1080), (960, 540));
    let parsed: RenderQuality =
        serde_json::from_str(r#"{"fsrMode":"ultra-quality","upscalerMethod":"spatial"}"#).expect("parse");
    assert_eq!(parsed.fsr_mode, FsrMode::UltraQuality);
    assert_eq!(parsed.upscaler_method, UpscalerMethod::Spatial);
}
