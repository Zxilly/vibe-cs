//! Contracts for the official `csgo_environment` `F_WETNESS` port in `map_full.wgsl`
//! (`w9c2b_env_wet_vrf.vfx:746-968`, V1 from `w9c2c_env_vs_vrf.vfx` `output_1`).

const SHADER: &str = include_str!("../shaders/map_full.wgsl");

/// The wetness block of `fs_main`.
fn wet_block() -> &'static str {
    let start = SHADER.find("    // 6. Environment Wetness: official csgo_environment F_WETNESS").expect("wetness block");
    let end = start + SHADER[start..].find("    // 7. Interior Parallax Windows").expect("parallax block");
    &SHADER[start..end]
}

#[test]
fn wetness_reads_vertex_paint_blend_params_as_v1() {
    let b = wet_block();
    assert!(b.contains("let wet_v1 = vec4<f32>(in.paint.xyz, max(min(in.paint.w, 1.0), 0.001));"));
    assert!(b.contains("if (has_wetness && (mat.wet_puddle.x + mat.wet_puddle.w) > 0.0 && wet_v1.z > 0.0) { // :746-774"));
}

#[test]
fn wetness_mask_height_and_slope_match_official_equations() {
    let b = wet_block();
    for eq in [
        "if (mat.wet_height_v.w > 0.5) { surf_h = max(0.0, surf_h); } // :479-484",
        "textureSampleBias(tex_wet_waves, samp_repeat, wp.xy * 0.006, wbias); // :776",
        "let horiz = pow(max(0.0, wn.z), 32.0); // :777-778",
        "let ww = min(min(wet_v1.z, saturate(lighting.wet_weather.x)), 1.0 - saturate(lighting.wet_weather.y - 0.5) * 2.0); // :782",
        "let wneg = saturate(ww * -10.0); // :788",
        "let w1 = w0 + 4.0 * (w0e * w0e); // :791",
        "let edge_lvl = w1 - mat.wet_rain.z; // :792",
        "let wgate = saturate(w1 * 20.0); // :793",
        "var lvl = max(0.0, (w1 * horiz) - mat.wet_rain.z); // :809",
        "let soft = max(0.001, mat.wet_puddle.y); // :811",
        "let puddle = wet_smoothstep(lvl + soft, lvl - (wet_v1.w + soft * 2.0), surf_h) * wgate; // :812",
        "let wet_edge = max(wet_smoothstep(w0, edge_lvl - 0.2 * w1, surf_h) * mat.wet_rain.w * wgate, puddle) * mat.wet_puddle.x; // :813",
        "let sed = saturate(sed_d + mat.wet_darkening.w) * mat.wet_sediment.w * puddle * mix(1.0, 0.25, wneg); // :815",
        "if (wetness > 0.5) { // :821",
    ] {
        assert!(b.contains(eq), "missing official wetness equation `{eq}`");
    }
}

#[test]
fn wetness_surface_outputs_match_official_equations() {
    let b = wet_block();
    for eq in [
        "let wet_amt = max(max(wetness * (1.0 - saturate(lighting.wet_weather.y * 2.0)), 0.0), wet_edge); // :948",
        "pow(albedo, vec3<f32>(1.3)) * 0.8",
        "ao = mix(ao, 1.0, wet_edge); // :951",
        "puddle_scatter = p_str * (0.2 + ((0.15 * pn.w) * pn.w) * pn.w); // :952",
        "reflectance = mix(reflectance, 0.035, wet_amt); // :953",
        "roughness = saturate(mix(roughness, mat.wet_puddle.z, wet_amt) + (ripple_rough + length(fwidth(n2)) * 0.5)); // :955",
        "shade_n = source_to_world_vec(normalize(mix(wns, pn.xyz, vec3<f32>(sed_v)))); // :956",
        "vec3<f32>(1.0 + rain_z), vec3<f32>(rain_z * 0.1));",
        "ripple_rough = ripple * (0.04 * (blur_c + blur_f)); // :866",
        "let rain = (mat.wet_rain.x * lighting.wet_weather.z) * lighting.wet_weather.z; // :876",
    ] {
        assert!(b.contains(eq), "missing official wetness output `{eq}`");
    }
    // The heuristic block this port replaced must not come back.
    for stale in [
        "puddle_lvl",
        "wet_edge * 0.8",
        "roughness * (1.0 - wet_edge * 0.35)",
        "puddle * 0.20",
        "clamp(mat.wet_puddle.z, 0.03, 0.35)",
        "mix(shade_n, base_n, puddle * 0.85)",
    ] {
        assert!(!SHADER.contains(stale), "map_full.wgsl still contains heuristic `{stale}`");
    }
}

#[test]
fn wet_smoothstep_keeps_glsl_reversed_edges() {
    assert!(SHADER.contains("let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);\n    return t * t * (3.0 - 2.0 * t);"));
}
