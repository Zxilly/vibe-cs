//! Contracts for the csgo_character hair, eye, and curvature shader combos.

const ACTOR_PBR: &str = include_str!("../shaders/actor_pbr.wgsl");

fn section(start: &str, end: &str) -> &'static str {
    let tail = ACTOR_PBR.split_once(start).expect("section start").1;
    tail.split_once(end).expect("section end").0
}

#[test]
fn actor_pbr_validates_as_production_wgsl() {
    use wgpu::naga;

    let src = format!("{ACTOR_PBR}\n{}", crate::shadows_gpu::SHADOW_SAMPLE_WGSL);
    let module =
        naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
}

#[test]
fn hair_sun_and_local_lights_share_valves_shifted_tangent_ggx() {
    // Hair PS sid 8193 :929-984 and :1300-1355.
    let direct = section("fn csgo_character_hair_specular(", "fn env_fresnel(");
    for expression in [
        "let h = normalize(l + v);",
        "let axes = max(hair.axes, vec2<f32>(min_roughness));",
        "let ratio = hair.axes / hair.axes.yx;",
        "shifted_hdot.y = dot(h, normalize((hair.b + n * mat.material_extras.y)",
        "shifted_hdot.x = dot(h, normalize((hair.t + n * mat.material_extras.y)",
        "clamp(axes * mat.material_extras.z, vec2<f32>(0.0), vec2<f32>(1.0))",
        "let edge = 1.0 - max(0.0, dot(l, h));",
        "mix(regular_fresnel * regular_lobe, shifted_fresnel * shifted_ndf_vis,",
        "vec3<f32>(hair.transmission)) * ndotl;",
        "let k = k1 * (k1 * 0.125);",
    ] {
        assert!(direct.contains(expression), "missing {expression}");
    }
    let local = section("fn eval_actor_local_lights(", "fn actor_fog_height_amount(");
    let hair_local = local.split_once("if (hair.enabled)").unwrap().1;
    let (hair_local, _) = hair_local.split_once("continue;").unwrap();
    assert!(hair_local.contains("total_specular += rad * csgo_character_hair_specular("));
    assert!(hair_local.contains("hair, normal, view_dir, light_dir, lt.cone_rough.w, f0, cloth,"));
    assert!(ACTOR_PBR.contains(
        "csgo_character_hair_specular(hair, shade_n, view_dir, sun_dir, frame.sun_dir.w, f0, sun_cloth)"
    ));
    assert!(ACTOR_PBR.contains(
        "dyn_pt = evaluate_hair_point_lights(world_pos, shade_n, view_dir, hair, f0, cloth);"
    ));
}

#[test]
fn hair_dielectric_is_masked_before_both_direct_fresnel_terms() {
    // Hair PS :469-487. _9186 feeds both _15626 (_17118 on the dry path) and _13051.
    for expression in [
        "mask = textureSample(tex_skin_mask, samp_sss_mask, in.uv).rg;",
        "let hair_mask = select(0.0, mask.x, is_hair);",
        "let hair_trans = mat.material_extras.w * hair_mask;",
        "let hair_dielectric = mix(mat.surface_params.z, 0.0460000000894069671630859375, hair_mask);",
        "dielectric = mix(vec3<f32>(select(0.04, hair_dielectric, is_hair)), sheen, cloth);",
        "let f0 = mix(dielectric, albedo, metalness);",
        "hair.f0 = normalize(albedo + vec3<f32>(0.001000000047497451305389404296875)) * hair_dielectric;",
    ] {
        assert!(ACTOR_PBR.contains(expression), "missing {expression}");
    }
}

#[test]
fn hair_ibl_bends_the_two_normals_and_blends_radiance_before_brdf_and_ao() {
    // Hair PS :1399-1426, :1461, :1573-1575, :1607 and :1719-1771.
    assert!(
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL.contains("max(roughness * slope + intercept, 1.0)")
    );
    for expression in [
        "let axis = mix(hair.t, hair.b, step(ratio.y, ratio.x));",
        "normalize(cross(cross(view_dir, axis), axis))",
        "spec_t = normalize(cross(sph, shade_n));",
        "spec_b = normalize(cross(shade_n, spec_t));",
        "hair.t = spec_t;",
        "hair.b = spec_b;",
        "(1.0 - min(ratio.x, ratio.y)) * 0.5",
        "normalize(shade_n - shift_axis * mat.material_extras.y)",
        "normalize(mix(shifted, bent, bend))",
        "clamp(roughness * mat.material_extras.z, 0.0, 1.0)",
        "let mip_roughness = sqrt(roughness);",
        "env_normals = array(env_n, hair_env_n);",
        "env_roughness.y = hair_env_roughness;",
        "normalization_sh = normalization_sh + pr.normalization * w;",
        "let norm_cap = csgo_env_normalization_cap(roughness);",
        "min(ambient_luma / captured_luma, norm_cap)",
        "let env_f0 = f0 * mix(vec3<f32>(1.0),",
        "normalize(albedo + vec3<f32>(0.001000000047497451305389404296875)), vec3<f32>(hair_trans))",
        "var single = mix(vec3<f32>(endpoints.x), vec3<f32>(endpoints.y), env_f0);",
        "let radiance = mix(sampled[0], sampled[1], vec3<f32>(hair_trans));",
        "env_spec = indirect_fresnel * radiance;",
        "indirect = indirect + env_spec * indirect_ao;",
    ] {
        assert!(ACTOR_PBR.contains(expression), "missing {expression}");
    }
}

#[test]
fn sss_uses_the_interpolated_curvature_even_when_the_authored_sample_is_zero() {
    let input = section("struct VertexOutput {", "fn decode_hemi_oct_normal(");
    assert!(input.contains("@location(8) sss_curvature: f32"));
    assert!(input.contains("@location(9) @interpolate(flat) has_sss_curvature: f32"));
    assert!(ACTOR_PBR.contains("out.sss_curvature = in.sss_curvature.x;"));
    assert!(ACTOR_PBR.contains("out.has_sss_curvature = in.sss_curvature.y;"));
    assert!(
        ACTOR_PBR.contains(
            "select(derivative_curvature, in.sss_curvature, in.has_sss_curvature != 0.0)"
        )
    );
}

#[test]
fn eyeball_uses_the_valve_sphere_hit_and_diffuse_coverage() {
    // Eye PS sid 32 :538-593. The standalone eyeball sampler specifies Mirror + Aniso 8.
    let eye = section(
        "var eye_cov = 0.0;",
        "// Roughness + Source 2 geometric roughness floor.",
    );
    assert!(eye.contains("let hit_t = proj - sqrt(max(disc, 0.0));"));
    assert!(eye.contains(
        "let iris = mix(iris_raw * (2.0 - mat.eye_shape.y), iris_raw, vec2<f32>(iris_len));"
    ));
    assert!(eye.contains("textureSampleBias(tex_eye_mask, samp_repeat, in.uv, -0.5).r"));
    assert!(eye.contains("textureSampleBias(tex_eye_albedo, samp_eye_mirror, iris_uv, -0.5)"));
    assert!(eye.contains("smoothstep(mat.eye_shape.z, mat.eye_shape.z + 0.02999999932944774627685546875, iris_len) * facing"));
    assert!(eye.contains("eye_cov = eye_mask * smoothstep(0.100000001490116119384765625, 0.300000011920928955078125, facing);"));
    assert!(
        ACTOR_PBR.contains(
            "base_diffuse = mix(albedo * (1.0 - metalness), eye_iris, vec3<f32>(eye_cov));"
        )
    );
    assert!(ACTOR_PBR.contains("roughness_axes = mix(roughness_axes, vec2<f32>(0.100000001490116119384765625), vec2<f32>(eye_cov));"));
}
