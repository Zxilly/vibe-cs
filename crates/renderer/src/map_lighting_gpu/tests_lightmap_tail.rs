//! Wave 10D-1a2 contract: `map_full.wgsl` ends in Valve's `D_BAKED_LIGHTING_FROM_LIGHTMAP=1` tail, transcribed from
//! `csgo_environment` (`w10d1a2_env_lm_vrf.vfx:1662-1722`), `csgo_environment_blend` (`w10a_env_blend_vrf.vfx:1814-1874`)
//! and `csgo_complex` (`w10d1a2_complex_lm_vrf.vfx:907-932`), which are identical.

const SHADER: &str = include_str!("../shaders/map_full.wgsl");

#[test]
fn lightmap_hash_recovers_unscaled_vertex_codes_on_both_axes() {
    use super::lighting::lightmap_hash_scale;

    // The Mirage atlas spans 7 * 8192 codes. Exercise a different V scale
    // too, so a single scale applied to both components cannot pass.
    let max = f32::from(u16::MAX);
    let scales = [max / (7.0 * 8192.0), 0.75];
    let unpack = lightmap_hash_scale(scales);
    for (scale, factor) in scales.into_iter().zip(unpack) {
        for code in 0..=u16::MAX {
            let raw = f32::from(code) / max;
            let atlas_uv = raw * scale;
            let recovered = (atlas_uv * factor).round() / max;
            assert_eq!(raw.to_bits(), recovered.to_bits(), "{scale} at {code}");
        }
    }
}

#[test]
fn baked_shadows_keep_small_atlases_and_collapsed_charts_on_the_plain_tap() {
    for term in [
        "@interpolate(perspective, centroid) lm_uv: vec4<f32>",
        "round(uv * lighting.wet_extra.zw)",
        "vec4<f32>(in.lm_uv, lightmap_vertex_hash(in.lm_uv))",
        "let lm_hash_width = fwidth(in.lm_uv.zw);",
        "sample_lightmap_shadows(in.lm_uv.xy, lm_dx, lm_dy, lm_hash_width)",
        "dims.x <= 4096u || min(hash_width.x, hash_width.y) <= 0.1",
        "return textureSampleGrad(lm_shadows, samp_clamp, uv, dx, dy);",
    ] {
        assert!(SHADER.contains(term), "missing {term}");
    }
}

#[test]
fn map_full_with_lightmap_tail_validates_with_naga() {
    use wgpu::naga;
    let src = format!("{SHADER}\n{}", crate::shadows_gpu::SHADOW_SAMPLE_WGSL);
    let module =
        naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{e:?}"));
}

#[test]
fn map_full_uses_valve_lightmap_combo_ibl_ao_tail_verbatim() {
    for eq in [
        // :1363 / :1362 direct accumulators (sun + clustered lights), :1675 `_20418`.
        "var direct_diffuse = sun_diff * sun_light + local_out.diffuse;",
        "var direct_spec = sun_spec * ndotl * sun_light + local_out.specular;",
        "let lm_ao = screen_sao * ao;",
        // :1668-1672 analytic env BRDF.
        "let env_c = (vec4<f32>(-1.0, -0.0275, -0.572, 0.022) * roughness) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);",
        "let env_nov = max(0.0, dot(view_dir, spec_n));",
        "let env_ab = (vec2<f32>(-1.04, 1.04) * ((min(env_c.x * env_c.x, exp2(-9.28 * env_nov)) * env_c.x) + env_c.y)) + env_c.zw;",
        "let env_brdf = mix(vec3<f32>(env_ab.y), vec3<f32>(env_ab.x + env_ab.y), f0);",
        // :1722 dominant direction, cubemap normalisation and composition.
        "let s = saturate(1.0 - r2);",
        "return normalize(mix(n, reflect(-view, n), vec3<f32>(s * (sqrt(s) + r2))));",
        "let lit_d = direct_diffuse + indirect_light;",
        "let env_norm = (normalize(lit_d + vec3<f32>(0.001)) * clamp(length(lit_d), 0.0, 1.75))",
        "* (vec3<f32>(1.0) + (normalize(indirect_light + vec3<f32>(0.001)) * 0.5));",
        "var color = (direct_diffuse + indirect_diffuse * lm_ao) * diffuse_albedo",
        "+ select(vec3<f32>(0.0), direct_spec, direct_specular) * lm_ao",
        "env_spec = env_brdf * env_cube * env_norm;",
        "+ env_spec * lm_ao;",
        // Dynamic point lights ride the clustered accumulators (diffuse un-occluded, spec x AO).
        "direct_diffuse = direct_diffuse + dyn_pt.diffuse;",
        "direct_spec = direct_spec + dyn_pt.specular;",
        // Glass returns from its own shading path before this world-material tail.
        "return shade_glass(in, base_n, view_dir, sun_dir, backface_flip);",
    ] {
        assert!(
            SHADER.contains(eq),
            "map_full.wgsl missing Valve LM tail term `{eq}`"
        );
    }
    for stale in [
        "energy_keep",
        "spec_ao",
        "compute_specular_ao",
        "eval_env_brdf",
        "BrdfSplitSum",
        "brdf.multi",
        "ibl_spec",
        "diffuse_albedo * sun_diff",
        "(sun_vis * ao * sun_gate)",
    ] {
        assert!(
            !SHADER.contains(stale),
            "map_full.wgsl still contains non-Valve `{stale}`"
        );
    }
}

/// CPU mirror of `w10d1a2_env_lm_vrf.vfx:1668-1672` (scalar F0).
fn valve_env_brdf(f0: f32, nov: f32, r: f32) -> f32 {
    let c = [
        -r + 1.0,
        -0.0275 * r + 0.0425,
        -0.572 * r + 1.04,
        0.022 * r - 0.04,
    ];
    let a004 = (c[0] * c[0]).min((-9.28 * nov.max(0.0)).exp2()) * c[0] + c[1];
    let ab = [-1.04 * a004 + c[2], 1.04 * a004 + c[3]];
    let (lo, hi) = (ab[1], ab[0] + ab[1]); // :1672 _11427
    lo + (hi - lo) * f0
}

#[test]
fn valve_env_brdf_matches_known_points() {
    // Smooth dielectric at normal incidence: c = (1, 0.0425, 1.04, -0.04), a004 = 2^-9.28 + 0.0425.
    let a004 = (-9.28_f32).exp2() + 0.0425;
    let expect = (1.04 * a004 - 0.04) + (-1.04 * a004 + 1.04) * 0.04;
    assert!((valve_env_brdf(0.04, 1.0, 0.0) - expect).abs() < 1e-6);
    // F0 = 1 returns AB.x + AB.y; grazing increases dielectric reflectance.
    assert!(valve_env_brdf(0.04, 0.05, 0.2) > valve_env_brdf(0.04, 1.0, 0.2));
    assert!(valve_env_brdf(1.0, 1.0, 0.0) > 0.9);
}

#[test]
fn cubemap_normalisation_clamps_lit_length_to_1_75() {
    // `normalize(D + 0.001) * clamp(length(D), 0, 1.75)` caps bright lit pixels, keeps dim ones.
    let norm = |d: [f32; 3]| {
        let e = [d[0] + 0.001, d[1] + 0.001, d[2] + 0.001];
        let el = (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
        let dl = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2])
            .sqrt()
            .clamp(0.0, 1.75);
        [e[0] / el * dl, e[1] / el * dl, e[2] / el * dl]
    };
    let bright = norm([10.0, 10.0, 10.0]);
    let len = (bright[0] * bright[0] + bright[1] * bright[1] + bright[2] * bright[2]).sqrt();
    assert!((len - 1.75).abs() < 1e-4, "{len}");
    let dim = norm([0.1, 0.2, 0.3]);
    assert!((dim[2] - 0.3).abs() < 2e-3, "{dim:?}");
}

#[test]
fn generic_combos_use_authored_specular_and_directional_irradiance() {
    for equation in [
        "let max_xy = 0.996190845966339111328125;",
        "let t = saturate((curvature - 0.1) / (0.01 - 0.1));",
        "z * mix(1.0, mix(0.1, 2.0, saturate((1.0 - z) * 1.5)), weight)",
        "let ambient = irradiance * saturate(packed.z);",
        "((irradiance - ambient) / direction.z) * max(0.0, dot(direction, tangent_n))",
        "irr = generic_directional_irradiance(lm_irr, lm_dir, tangent_n, curvature);",
        "if (!is_generic && has_vlight)",
        "sun_vis = in.vlight.a;",
        "sun_vis = select(min(sun_vis, csm), sun_vis * csm, is_generic);",
        "ao = min(mix(1.0, 2.0 * ao, mat.generic_ao_scale.x), 1.0);",
        "(flags1 & (1u << 27u)) != 0u",
        "(flags1 & (1u << 28u)) != 0u",
        "spec_weight = spec_single + spec_multiple;",
        "indirect_diffuse = indirect_light * (vec3<f32>(1.0) - spec_weight);",
        "min(ambient_luma / captured, csgo_env_normalization_cap(roughness))",
    ] {
        assert!(SHADER.contains(equation), "missing {equation}");
    }
}
