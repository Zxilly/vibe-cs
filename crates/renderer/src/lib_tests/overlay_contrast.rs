//! `blend_color_overlay` contrast math (968dc392 `mapSceneShaders.ts`) mirrored in Rust and
//! pinned against the WGSL source so the shader cannot regress to the old `albedo *= ov_col` multiply.

const MAP_FULL_WGSL: &str = include_str!("../shaders/map_full.wgsl");

fn overlay_amount(t_mask: f32, m_str: f32, l_str: f32, share: f32) -> f32 {
    let m = if m_str > 0.0 { t_mask } else { 1.0 - t_mask };
    (1.0 + (m - 1.0) * m_str.abs()) * l_str * share
}

fn overlay_factor(ov: f32, darkness: f32, brightness: f32) -> f32 {
    let overlay = ov * 2.0 - 1.0;
    let bright = (1.0 - (1.0 - overlay.max(0.0)).max(1e-9).powf(brightness)) * brightness;
    let dark = ((1.0 + overlay.min(0.0)).max(1e-9).powf(darkness) - 1.0) * darkness;
    (1.0 + bright + dark).max(0.0)
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
fn overlay_contrast_matches_reference_math() {
    // Mid-grey linear overlay (0.5) is neutral regardless of contrast settings.
    assert!((overlay_factor(0.5, 1.0, 1.0) - 1.0).abs() < 1e-6);
    // Zero darkness/brightness leaves albedo untouched even for a dark overlay.
    assert!((overlay_factor(srgb_to_linear(0.5), 0.0, 0.0) - 1.0).abs() < 1e-6);
    // White overlay brightens by `brightness`, black darkens by `darkness`.
    assert!((overlay_factor(1.0, 0.3, 0.7) - 1.7).abs() < 1e-5);
    assert!((overlay_factor(0.0, 0.4, 0.2) - 0.6).abs() < 1e-3);
    // Old shader multiplied albedo by the sRGB-decoded sample (~0.214 for 50% grey).
    let grey = srgb_to_linear(0.5);
    assert!(grey < 0.22);
    let new = overlay_factor(grey, 0.5, 0.5);
    assert!(
        new > grey * (1.0 + 0.5 - 0.5) * 2.0,
        "new factor {new} must not crush to the raw sample"
    );
    // ovAmt: positive mask strength follows the tint mask, negative inverts it, |m|=0 ignores it.
    assert!((overlay_amount(0.25, 1.0, 1.0, 1.0) - 0.25).abs() < 1e-6);
    assert!((overlay_amount(0.25, -1.0, 1.0, 1.0) - 0.75).abs() < 1e-6);
    assert!((overlay_amount(0.25, 0.0, 0.8, 0.5) - 0.4).abs() < 1e-6);
}

#[test]
fn map_full_overlay_uses_reference_contrast_formula() {
    for needle in [
        "fn hb_overlay_amount(t_mask: f32, m_str: f32, l_str: f32, share: f32) -> f32",
        "return mix(1.0, m, abs(m_str)) * l_str * share;",
        "let overlay = ov_col * 2.0 - vec3<f32>(1.0);",
        "return max(vec3<f32>(0.0), vec3<f32>(1.0) + bright_term + dark_term);",
        "hb_overlay_factor(ov_col, mat.mask_border.w, mat.mask_border_tint.w)",
    ] {
        assert!(
            MAP_FULL_WGSL.contains(needle),
            "map_full.wgsl missing `{needle}`"
        );
    }
    assert!(!MAP_FULL_WGSL.contains("ov_col * (1.0 + mat.mask_border_tint.w - mat.mask_border.w)"));
}
