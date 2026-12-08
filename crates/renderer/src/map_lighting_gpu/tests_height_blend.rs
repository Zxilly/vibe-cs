//! `hb.newBlending` weight math (968dc392 `mapSceneShaders.ts` `bandWeight` / `blendBand`) vs the
//! legacy smoothstep seam in `map_full.wgsl`.

const SHADER: &str = include_str!("../shaders/map_full.wgsl");
const CUTOFF: f32 = 0.05;

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn paint_remap(p: f32) -> f32 {
    clamp01(p * 1.1 - 0.05)
}

fn band_weight(diff: f32, pt: f32, raw_h: f32, soft: f32, mask_with_h: f32) -> f32 {
    let quarter = soft * 0.25;
    let edge = quarter + 0.02;
    let crossfade = clamp01(diff / (soft * 2.0) + 0.5);
    let high = clamp01((clamp01(pt + diff * 0.1 + 0.2) - (0.98 - quarter)) / edge);
    let cf1 = mix(crossfade, 1.0, high);
    let low = clamp01((edge - clamp01(pt + diff * 0.05 - 0.05)) / edge);
    let cf2 = mix(cf1, 0.0, low);
    clamp01(cf2 * mix(0.5, raw_h, mask_with_h) * 2.0)
}

/// Returns `(weight, signed_raw, signed_carry, under_height)`.
fn blend_band(prev: (f32, f32, f32, f32), pt: f32, raw_h: f32, band: [f32; 4], underlying: f32, soft: f32) -> (f32, f32, f32, f32) {
    let mut out = (0.0, 0.0, 0.0, prev.3);
    if pt > 0.0 {
        let sp = pt * 2.0 - 1.0;
        let h = (raw_h - band[1]) * band[0] + sp + prev.1.max(0.0);
        let diff = h - mix(prev.2, prev.3, underlying);
        let w = band_weight(diff, pt, raw_h, soft, band[3]);
        out.0 = w;
        out.1 = sp;
        if w > CUTOFF {
            out.2 = sp * w;
            out.3 = mix(prev.3, prev.3.max(h), w);
        }
    }
    out
}

fn legacy_weight(paint: f32, h0: f32, band0: [f32; 4], h1: f32, band1: [f32; 4], soft: f32) -> f32 {
    let h_bias = ((h1 - band1[1]) * band1[0] - (h0 - band0[1]) * band0[0]) * 0.5;
    let t = clamp01((paint + h_bias - 0.5) / soft + 0.5);
    if paint <= 0.001 || paint >= 0.999 {
        if paint >= 0.999 { 1.0 } else { 0.0 }
    } else {
        t * t * (3.0 - 2.0 * t)
    }
}

#[test]
fn new_blending_band_weight_matches_reference_math() {
    assert!(paint_remap(0.0).abs() < 1e-6);
    assert!((paint_remap(1.0) - 1.0).abs() < 1e-6);
    assert!((paint_remap(0.5) - 0.5).abs() < 1e-6);
    // Unpainted -> low clamp zeroes the band; fully painted -> high clamp saturates it.
    assert!(band_weight(0.0, 0.0, 0.5, 0.1, 0.0).abs() < 1e-6);
    assert!((band_weight(0.0, 1.0, 0.5, 0.1, 0.0) - 1.0).abs() < 1e-5);
    // Balanced seam crossfades to exactly one half.
    assert!((band_weight(0.0, 0.5, 0.5, 0.1, 0.0) - 0.5).abs() < 1e-6);
    // Weight grows monotonically with the height difference across the seam.
    let mut last = -1.0;
    for i in -10i16..=10 {
        let w = band_weight(f32::from(i) * 0.02, 0.5, 0.5, 0.1, 0.0);
        assert!(w >= last, "non-monotonic at {i}: {w} < {last}");
        last = w;
    }
}

#[test]
fn new_blending_vs_legacy_seam_weights() {
    let band0 = [1.0, 0.0, 0.1, 0.0];
    let band1 = [1.0, 0.0, 0.1, 0.0];
    // Same heights, half paint: both paths cross at 0.5.
    let base_under = (0.5 - band0[1]) * band0[0];
    let nb = blend_band((0.0, 0.0, 0.0, base_under), paint_remap(0.5), 0.5, band1, 0.0, 0.1);
    let lg = legacy_weight(0.5, 0.5, band0, 0.5, band1, 0.1);
    assert!((lg - 0.5).abs() < 1e-6);
    assert!(nb.0 > 0.0 && nb.0 <= 1.0);
    // mask_with_height scales new-blending weights by the raw layer height; legacy ignores it.
    let masked = [1.0, 0.0, 0.1, 1.0];
    let w_mask = band_weight(0.0, 0.5, 0.25, 0.1, masked[3]);
    assert!((w_mask - 0.25).abs() < 1e-6);
    assert!((legacy_weight(0.5, 0.25, band0, 0.25, masked, 0.1) - 0.5).abs() < 1e-6);
    // Third band carries the second band's under-height: a fully painted layer 2 raises the floor.
    let second = blend_band((0.0, 0.0, 0.0, base_under), 1.0, 0.9, band1, 1.0, 0.1);
    assert!(second.0 > CUTOFF);
    assert!(second.3 > base_under);
    let third_carried = blend_band(second, 0.5, 0.5, band1, 1.0, 0.1);
    let third_flat = blend_band((0.0, 0.0, 0.0, base_under), 0.5, 0.5, band1, 1.0, 0.1);
    assert!(third_carried.0 < third_flat.0, "{third_carried:?} vs {third_flat:?}");
}

#[test]
fn map_full_wgsl_ports_new_blending_branch() {
    for needle in [
        "const HB_PAINT_REMAP_SCALE: f32 = 1.1;",
        "const HB_PAINT_REMAP_BIAS: f32 = 0.05;",
        "const HB_HEIGHT_SOFTNESS_BIAS: f32 = 0.0125;",
        "const HB_HEIGHT_SOFTNESS_GAIN: f32 = 0.02;",
        "fn hb_band_weight(",
        "fn hb_blend_band(",
        "let new_blend = (flags0 & 16384u) != 0u;",
        "nb_band = hb_blend_band(nb_band, paint1, h1_s.r, mat.hband1, mat.hmeta1.z, soft_nb2);",
        "nb_band = hb_blend_band(nb_band, paint2, h2_s.r, mat.hband2, mat.hmeta2.z, soft_nb3);",
    ] {
        assert!(SHADER.contains(needle), "map_full.wgsl missing `{needle}`");
    }
}
