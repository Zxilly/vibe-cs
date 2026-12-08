//! Regression guards for 968dc392 parity of interior parallax windows and the
//! `hasNormalOrWet` / `specularWeight` gate in `map_full.wgsl`.

const MAP_FULL: &str = include_str!("../src/shaders/map_full.wgsl");
const MAP_LIGHTING: &str = include_str!("../src/map_lighting_gpu/material_features.rs");

/// CPU mirror of `map_full.wgsl::map_specular_weight`.
fn map_specular_weight(n: [bool; 3], wet: bool, w1: f32, w2: f32) -> f32 {
    if !(n[0] || n[1] || n[2] || wet) {
        return 0.0;
    }
    if !(n[0] || n[1] || n[2]) {
        return 1.0;
    }
    let l = [(1.0 - w1) * (1.0 - w2), w1 * (1.0 - w2), w2];
    (0..3).filter(|&i| n[i]).map(|i| l[i]).sum::<f32>().clamp(0.0, 1.0)
}

#[test]
fn parallax_mask_is_not_bound_as_base_albedo() {
    // Binding the mask into tex_base shaded windows with raw mask channels (neon red).
    assert!(!MAP_LIGHTING.contains("get_tex(px.mask, false) { state.tex_base = v; }"));
    assert!(!MAP_LIGHTING.contains("get_tex(px.mask, false) { tex_base = v; }"));
    assert!(MAP_LIGHTING.contains("get_tex(px.mask, false) { state.tex_height2 = v; }"));
    assert!(MAP_FULL.contains("let mask = textureSampleBias(tex_height2, samp_repeat, uv, frame.wind_dir_extra.z).r;"));
    // Baseline: color = mix(mix(b, a.rgb, a.a), outside, mask); uv = mapUv + shift * shape.x.
    assert!(MAP_FULL.contains("r.color = mix(mix(b, a.rgb, a.a), outside, mask);"));
    assert!(MAP_FULL.contains("uv + shift * mat.parallax_l0.x"));
    assert!(MAP_FULL.contains("pow(clamp(no_v, 0.025, 1.0), -0.3)"));
}

#[test]
fn specular_weight_matches_baseline_gate() {
    // No normal map and no wetness: pure diffuse, no IBL energy loss.
    assert_eq!(map_specular_weight([false; 3], false, 0.3, 0.2), 0.0);
    // Wet without normals: baseline specularWeight starts at 1.
    assert_eq!(map_specular_weight([false; 3], true, 0.0, 0.0), 1.0);
    // Single normal-mapped layer.
    assert!((map_specular_weight([true, false, false], false, 0.0, 0.0) - 1.0).abs() < 1e-6);
    // Only layer 1 normal-mapped at 50% blend.
    assert!((map_specular_weight([false, true, false], false, 0.5, 0.0) - 0.5).abs() < 1e-6);
    // All layers normal-mapped sums to 1.
    assert!((map_specular_weight([true; 3], false, 0.4, 0.3) - 1.0).abs() < 1e-6);
    assert!(MAP_FULL.contains("let sun_spec = sun_spec_raw * spec_w;"));
    assert!(MAP_FULL.contains("max(map_specular_weight(has_normal0, has_normal1, has_normal2, has_wetness, w1, w2), wet_amount)"));
    assert!(MAP_FULL.contains("brdf.single = brdf.single * spec_w;"));
    assert!(MAP_FULL.contains("brdf.multi = brdf.multi * spec_w;"));
}
