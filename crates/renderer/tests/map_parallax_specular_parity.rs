//! Regression guards for 968dc392 parity of interior parallax windows and for the VRF / CS2
//! specular contract of `map_full.wgsl`: every lit surface is specular, with no normal-map gate.
//!
//! VRF references: `pbr.slang:49-57` (`D_GGX`, no 1/pi), `:79-85` (`G_SchlickSmithGGX`),
//! `:108-111` (`F_Schlick`), `:209` (alpha = roughness^2), `:297` (ndfVis * NoL * F),
//! `:421-422` (diffuse = NoL, no 1/pi); `csgo_environment.frag.slang:60,113` (reflectance 0.04);
//! `surface_height_layers.slang:244-245` (DiffuseColor / SpecularColor).

const MAP_FULL: &str = include_str!("../src/shaders/map_full.wgsl");
const MAP_LIGHTING: &str = include_str!("../src/map_lighting_gpu/material_features.rs");

/// CPU mirror of the `map_full.wgsl` sun lobe: `D_GGX * G_SchlickSmithGGX * NoL * F_Schlick`.
fn vrf_sun_specular(f0: f32, roughness: f32, ndotl: f32, ndotv: f32, ndoth: f32, vdoth: f32) -> f32 {
    let alpha = (roughness * roughness).max(1e-4);
    let a = ndoth * alpha;
    let k = (alpha / ((1.0 - ndoth * ndoth) + a * a).max(1e-6)).min(453.5);
    let vis_rough = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let vis = 0.25
        / ((ndotl * (1.0 - vis_rough) + vis_rough) * (ndotv * (1.0 - vis_rough) + vis_rough)).max(1e-4);
    let fresnel = f0 + (1.0 - f0) * (1.0 - vdoth).powi(5);
    k * k * vis * fresnel * ndotl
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
fn every_lit_surface_keeps_vrf_specular_without_normal_map_gate() {
    // The TS-port gate zeroed sun GGX and IBL on normal-less plaster, wood and paint.
    assert!(!MAP_FULL.contains("map_specular_weight"));
    assert!(!MAP_FULL.contains("* spec_w"));
    assert!(MAP_FULL.contains("let sun_spec = dist_g * dist_g * vis_g * fres_sun;"));
    assert!(MAP_FULL.contains("let brdf = eval_env_brdf(f0, ndotv, roughness);"));
    assert!(MAP_FULL.contains("let f0 = mix(vec3<f32>(reflectance), albedo, metalness);"));
    assert!(MAP_FULL.contains("let diffuse_albedo = albedo * (1.0 - metalness);"));
    assert!(MAP_FULL.contains("evaluate_dynamic_point_lights_pbr(in.world_pos, shade_n, view_dir, roughness, f0, 1.0)"));
    // Glass alone keeps the 968dc392 pane-roughness blend.
    assert!(MAP_FULL.contains("let glass_r = clamp(mix(mat.glass_params.z, roughness, glass_w), 0.0, 1.0);"));
}

#[test]
fn sun_lobe_matches_vrf_pbr_without_pi() {
    // A normal-less dielectric (F0 = 0.04) still reflects the sun.
    let spec = vrf_sun_specular(0.04, 0.5, 1.0, 1.0, 1.0, 1.0);
    // alpha = 0.25, k = 0.25 / 0.0625 = 4, D = 16; VisRough = 2.25 / 8, Vis = 0.25; F = 0.04.
    assert!((spec - 16.0 * 0.25 * 0.04).abs() < 1e-5, "{spec}");
    // Grazing light still has a Fresnel-raised, non-zero lobe.
    assert!(vrf_sun_specular(0.04, 0.6, 0.2, 0.3, 0.8, 0.4) > 0.0);
    // The WGSL keeps the same terms (D_GGX without 1/pi, clamp 453.5, Schlick-Smith 1/8).
    assert!(MAP_FULL.contains("let dist_g = min(alpha_r / max(denom, 1e-6), 453.5);"));
    assert!(MAP_FULL.contains("let smith = (roughness + 1.0) * (roughness + 1.0) * 0.125;"));
    assert!(MAP_FULL.contains("let fres_sun = mix(f0, vec3<f32>(1.0), pow(1.0 - vdoth, 5.0));"));
    // Sun diffuse is albedo * NoL * sun (no 1/pi), the lightmap's E/pi convention.
    assert!(MAP_FULL.contains("+ (diffuse_albedo + sun_spec) * frame.sun_color.rgb * (ndotl * sun_vis * ao);"));
}
