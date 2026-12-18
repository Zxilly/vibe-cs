//! Contracts for the official `csgo_environment` `F_WETNESS` port in `map_full.wgsl`
//! (`w9c2b_env_wet_vrf.vfx:746-968`, V1 from `w9c2c_env_vs_vrf.vfx` `output_1`).

const SHADER: &str = include_str!("../shaders/map_full.wgsl");

/// The wetness block of `fs_main`.
fn wet_block() -> &'static str {
    let start = SHADER
        .find("    // 6. Environment Wetness: official csgo_environment F_WETNESS")
        .expect("wetness block");
    let end = start
        + SHADER[start..]
            .find("    // 7. Interior Parallax Windows")
            .expect("parallax block");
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
        assert!(
            !SHADER.contains(stale),
            "map_full.wgsl still contains heuristic `{stale}`"
        );
    }
}

#[test]
fn wet_smoothstep_keeps_glsl_reversed_edges() {
    assert!(SHADER.contains(
        "let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);\n    return t * t * (3.0 - 2.0 * t);"
    ));
}

/// The `S_USE_NEW_BLENDING=1` blend branch (`w10a_env_blend_vrf.vfx:1051-1237`) inside the wetness block.
fn new_blend_block() -> &'static str {
    let b = wet_block();
    let start = b
        .find("if (has_wetness && nb_wet && wet_v1.z != 0.0)")
        .expect("new-blending wet branch");
    let end = start
        + b[start..]
            .find("} else if (has_wetness && (mat.wet_puddle.x")
            .expect("env branch");
    &b[start..end]
}

#[test]
fn new_blending_wetness_params_pack_into_the_uniform_tail() {
    use super::MapMaterialUniforms;
    let size = std::mem::size_of::<MapMaterialUniforms>();
    assert_eq!(size % 16, 0);
    assert_eq!(
        std::mem::offset_of!(MapMaterialUniforms, wet_blend),
        size - 16
    );
    let border = SHADER
        .find("border_flags: vec4<f32>,")
        .expect("border lane");
    let lane = SHADER
        .find("wet_blend: vec4<f32>,")
        .expect("wet_blend lane");
    assert!(
        border < lane,
        "wet_blend must trail border_flags like the Rust struct"
    );
    let features = include_str!("material_features.rs")
        .split_whitespace()
        .collect::<String>()
        .replace(",]", "]");
    assert!(features.contains(
        "state.u.wet_blend=[wet.puddle_height,wet.edge_softness,wet.horizontal_tolerance,wet.underlying_height_influence];"
    ));
    let mut u: MapMaterialUniforms = bytemuck::Zeroable::zeroed();
    u.wet_blend = [0.5, 0.2001, 32.0, 1.0];
    let tail: &[f32] = bytemuck::cast_slice(&bytemuck::bytes_of(&u)[size - 16..]);
    assert_eq!(tail, &[0.5, 0.2001, 32.0, 1.0]);
}

#[test]
fn new_blending_wetness_matches_official_blend_equations() {
    for eq in [
        "nb_wet_h = ((h0_s.r - mat.hband0.y) * mat.hband0.x) * mat.wet_blend.w + 0.5;",
        "nb_wet_h = mix(nb_wet_h, ((h1_s.r - mat.hband1.y) * mat.hband1.x) * mat.wet_blend.w + 0.5, w1);",
    ] {
        assert!(SHADER.contains(eq), "missing blend wet height `{eq}`");
    }
    let b = new_blend_block();
    for eq in [
        "let horiz = pow(max(0.0, wn.z), mat.wet_blend.z); // :1073",
        "let nb_lvl = ((w0 - wet_h) - 0.65) + mat.wet_blend.x; // :1085",
        "let puddle = (saturate((nb_lvl / mat.wet_puddle.y) + 0.5) * horiz) * wgate; // :1089",
        "(saturate(((nb_lvl + mat.wet_rain.z) / mat.wet_blend.y) + 0.5) * mat.wet_rain.w) * wgate); // :1090",
        "if (wet > 0.5) { // :1095",
        "if (ripple > 0.0 && puddle > 0.0) {",
        "sin(wet_h * 60.0) * 0.25",
        "let sed = vec3<f32>(puddle * (saturate(((nb_lvl * puddle) * mat.wet_sediment.w) * 12.0) * mix(1.0, 0.25, wneg))); // :1228",
        "let n2 = normalize(mix(wns, pn.xyz, vec3<f32>(puddle))); // :1229",
        "mix(mix(mat.wet_darkening.x, mat.wet_darkening.y, (w1 * (1.0 - w2)) * mat.hextra1.x), mat.wet_darkening.z, w2 * mat.hextra2.x)",
        "ao = mix(ao, 1.0, puddle); // :1232",
        "reflectance = mix(reflectance, 0.035, wet); // :1233",
        "max(puddle, (1.0 - pow(roughness, 2.0)) * wet)",
        "shade_n = source_to_world_vec(normalize(mix(wns, pn.xyz, sed))); // :1236",
        "dark * vec3<f32>(0.75, 0.62, 0.28), vec3<f32>(saturate((puddle * wneg) * 0.6))",
    ] {
        assert!(
            b.contains(eq),
            "missing official blend wetness equation `{eq}`"
        );
    }
    // Env-only (`w9c2b`) terms must not leak into the blend branch.
    for env_only in [
        "wet_smoothstep(",
        "pow(max(0.0, wn.z), 32.0)",
        "saturate(p_str * 4.0)",
        "wet_amount =",
        "puddle_n",
    ] {
        assert!(
            !b.contains(env_only),
            "env-only term `{env_only}` in the new-blending branch"
        );
    }
}

#[test]
fn wet_dual_normal_routes_n2_into_specular_only() {
    for eq in [
        "var wet_n2 = vec3<f32>(1.0);",
        "wet_n2 = source_to_world_vec(n2); // :954 _17121 = _13712",
        "wet_n2 = source_to_world_vec(n2); // :1234 _17133 = _7682",
        "let spec_n = select(wet_n2, shade_n, all(wet_n2 == vec3<f32>(1.0)));",
        "let ndoth = dot(half_vec, spec_n); // :1335 dot(H, n2)",
        "let env_nov = max(0.0, dot(view_dir, spec_n)); // :1670 dot(_12240 = -I, _7507 = n2)",
        "let spec_ray = specular_dominant_dir(spec_n, view_dir, roughness); // :1722",
        "let ndoth = dot(h, spec_normal); // :1621 dot(H, n2)",
        "let l_n2l = dot(spec_normal, light_dir); // :1611",
        // Diffuse / NdotL stay on the base shading normal (:1320, :1606).
        "let ndotl = max(dot(shade_n, sun_dir), 0.0);",
        "let ndotl = max(0.0, dot(normal, light_dir)); // :1606 _13812 (base normal)",
    ] {
        assert!(SHADER.contains(eq), "missing dual-normal wiring `{eq}`");
    }
}

#[test]
fn map_full_with_wet_branches_validates_with_naga() {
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

/// Wave 10D-1a: Valve sun/barn lobe, wet sheen diffuse, 3-layer new-blending wet height and dynamic-light n2.
#[test]
fn wave10d1a_valve_lobe_sheen_layer3_and_dynamic_spec_n() {
    let shadow = crate::shadows_gpu::SHADOW_SAMPLE_WGSL;
    for eq in [
        // `w9c2b_env_wet_vrf.vfx:1335-1342` (blend :1514, complex :1088): no Fresnel / Smith / clamps.
        "let ldoth = max(0.0, dot(sun_dir, half_vec)); // :1336",
        "let sun_d = ((ndoth * ndoth) * (sun_r4 - 1.0)) + 1.0; // :1340",
        "var sun_spec = f0 * (sun_r4 / (((sun_d * sun_d) * (ldoth * ldoth)) * ((roughness * 4.0) + 2.0)));",
        "var direct_diffuse = sun_diff * sun_light + local_out.diffuse; // :1363 _24880 (+ local _16324)",
        "let sun_gate = select(0.0, 1.0, (dot(sun_dir, shade_n) * sun_vis) > 0.0);",
        // Sheen diffuse :1323-1327 (sun) and :1609-1613 (barn lights).
        "sun_diff = mix(ndotl, (((0.5 + (ndotl * 0.5)) + pow(1.0 - saturate(sun_n2l), 4.0)) * saturate((sun_n2l + 0.2) * 4.0)) * saturate(mix(dot(mix(shade_n, spec_n, vec3<f32>(10.0)), sun_dir), 1.0, sun_s)), sun_s); // :1327",
        "l_diff = mix(ndotl, (((0.5 + (ndotl * 0.5)) + pow(1.0 - saturate(l_n2l), 4.0)) * saturate((l_n2l + 0.2) * 4.0)) * saturate(mix(dot(mix(normal, spec_normal, vec3<f32>(10.0)), light_dir), 1.0, l_s)), l_s); // :1613",
        "specular = specular + (f0 * (l_r4 / (((l_d * l_d) * (l_ldoth * l_ldoth)) * ((l_r * 4.0) + 2.0)))) * ndotl * rad; // :1627",
        "        spec_n,
        puddle_scatter,
",
        // `w10d1a_env_blend_l3_vrf.vfx:1491` layer-3 wet height.
        "nb_wet_h = mix(nb_wet_h, ((h2_s.r - mat.hband2.y) * mat.hband2.x) * mat.wet_blend.w + 0.5, w2);",
        // Wet n2 reaches the transient point lights' N.H.
        "evaluate_dynamic_point_lights_pbr(in.world_pos, shade_n, view_dir, roughness, f0, 1.0, 0.0, 0.0, spec_n);",
    ] {
        assert!(SHADER.contains(eq), "missing Wave 10D-1a equation `{eq}`");
    }
    for gone in ["fres_sun", "a_prime", "let dist_g", "let vis_g"] {
        assert!(
            !SHADER.contains(gone),
            "non-Valve residual `{gone}` still in map_full.wgsl"
        );
    }
    assert!(shadow.contains("let ndoth = clamp(dot(spec_normal, half_vec), 0.0, 1.0);"));
}
