//! Source-level contracts of `shaders/actor_pbr.wgsl`: authored-tangent priority and
//! Barn / Rect / Tube representative-point specular parity with `map_full.wgsl`.

use super::geometry::compute_vertex_tangents;
use super::geometry::resolve_vertex_tangents;

#[test]
fn authored_skinned_tangents_reach_the_vertex_stream_unchanged() {
    // UVs put dP/du along +X; the authored tangent says +Y with a negative bitangent sign.
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let normals = [[0.0, 0.0, 1.0]; 3];
    let uvs = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let indices = [0, 1, 2];
    let authored = [[0.0, 1.0, 0.0, -1.0]; 3];
    let resolved = resolve_vertex_tangents(&positions, &normals, &uvs, &indices, &authored);
    assert_eq!(
        resolved,
        authored.to_vec(),
        "UV derivation must not overwrite authored tangents"
    );
    // A vertex without an authored tangent (zero) is the only one filled from UVs.
    let mixed = [[0.0, 1.0, 0.0, -1.0], [0.0; 4], [0.0, 1.0, 0.0, -1.0]];
    let resolved = resolve_vertex_tangents(&positions, &normals, &uvs, &indices, &mixed);
    assert_eq!(resolved[0], mixed[0]);
    assert_eq!(resolved[2], mixed[2]);
    assert_eq!(resolved[1], [1.0, 0.0, 0.0, 1.0]);
    // No authored stream at all: plain UV derivation.
    let derived = resolve_vertex_tangents(&positions, &normals, &uvs, &indices, &[]);
    assert_eq!(
        derived,
        compute_vertex_tangents(&positions, &normals, &uvs, &indices)
    );
}

#[test]
fn map_full_authored_tangent_takes_priority_over_cotangent_frame() {
    let tbn = section(MAP_FULL, "fn build_tbn(", "fn remap_environment_ao(");
    let authored = tbn
        .find("if (dot(tangent.xyz, tangent.xyz) > 0.01)")
        .expect("authored branch");
    let cotangent = tbn
        .find("let dp1 = dpdx(world_pos);")
        .expect("cotangent fallback");
    assert!(
        authored < cotangent,
        "cotangent frame must only be the fallback"
    );
    assert!(tbn.contains("let authored_t = tangent.xyz - base_n * dot(tangent.xyz, base_n);"));
    assert!(tbn.contains("let ab = cross(base_n, at) * select(1.0, -1.0, tangent.w < 0.0);"));
    assert!(MAP_FULL.contains("@location(9) tangent: vec4<f32>,"));
    assert!(MAP_FULL.contains("out.tangent = vec4<f32>(model_basis * in.tangent.xyz,"));
    for line in MAP_FULL
        .lines()
        .filter(|line| line.contains("build_tbn(") && !line.starts_with("fn "))
    {
        assert!(
            ["authored_tangent)", ", tangent)", ", in.tangent)"]
                .iter()
                .any(|arg| line.contains(arg)),
            "missing mesh tangent in {line}",
        );
    }
}

#[test]
fn environment_height_is_a_blend_weight_and_keeps_its_authored_uvs() {
    for index in 0..3 {
        assert!(MAP_FULL.contains(&format!(
            "let uv{index} = eval_affine(mat.l{index}_u, mat.l{index}_v,"
        )));
        assert!(MAP_FULL.contains(&format!(
            "let n{index}_uv = eval_affine(mat.n{index}_u, mat.n{index}_v,"
        )));
        assert!(MAP_FULL.contains(&format!(
            "textureSampleBias(tex_normal{index}, samp_repeat, n{index}_uv,"
        )));
        assert!(MAP_FULL.contains(&format!(
            "textureSampleBias(tex_height{index}, samp_repeat, uv{index},"
        )));
    }
    assert!(MAP_FULL.contains("let ao_uv = eval_affine(mat.ao0_u, mat.ao0_v,"));
}

const ACTOR_PBR: &str = include_str!("../shaders/actor_pbr.wgsl");

#[test]
fn pearlescent_weapon_paint_uses_masked_linear_colour_before_the_metal_split() {
    let pearl = section(ACTOR_PBR, "fn pearlescent_albedo(", "struct CharacterHair");
    assert!(pearl.contains("let angle = scale * (1.0 - ndotv) * mask;"));
    assert!(pearl.contains("rgb * c + cross(k, rgb) * sin(angle)"));
    assert!(pearl.contains("dot(rgb, LUMA_REC709)), rotated, pow(saturation, 0.125)"));
    assert!(!pearl.contains("srgb"));
    let fs = section(ACTOR_PBR, "fn fs_main(", "var base_diffuse:");
    assert!(
        fs.contains("if (is_weapon && mat.material_extras.x != 0.0 && pearlescence_mask > 0.0)")
    );
    assert!(fs.contains("pearlescent_albedo(albedo, dot(view_dir, shade_n), mat.material_extras.x, pearlescence_mask)"));
}

#[test]
fn actor_roughness_uses_material_axes_and_applies_the_sun_floor_only_to_direct_light() {
    let surface = section(ACTOR_PBR, "let has_aniso =", "var probe_pos =");
    assert!(surface.contains("roughness_axes = textureSampleBias(tex_aniso,"));
    assert!(surface.contains("roughness_axes = max(roughness_axes, vec2<f32>(geom_r));"));
    assert!(surface.contains("roughness = dot(roughness_axes, vec2<f32>(0.5));"));
    assert!(!surface.contains("frame.sun_dir.w"));
    assert!(ACTOR_PBR.contains("let sun_axes = max(roughness_axes, vec2<f32>(frame.sun_dir.w));"));
    assert!(ACTOR_PBR.contains("csgo_sun_ggx(sun_axes.x, sun_noh, ndotl, ndotv)"));
    assert!(ACTOR_PBR.contains("csgo_character_aniso_ndf_vis(hdot, sun_axes, ndotl, ndotv)"));
}
const MAP_FULL: &str = include_str!("../shaders/map_full.wgsl");

fn section<'a>(src: &'a str, start: &str, end: &str) -> &'a str {
    let s = src
        .find(start)
        .unwrap_or_else(|| panic!("missing `{start}`"));
    let e = s + src[s..]
        .find(end)
        .unwrap_or_else(|| panic!("missing `{end}`"));
    &src[s..e]
}

#[test]
fn authored_vertex_tangent_takes_priority_over_cotangent_frame() {
    let frame = section(ACTOR_PBR, "let authored_t =", "let world_pos =");
    let authored = frame
        .find("if (has_authored_tangent)")
        .expect("authored branch");
    let cotangent = frame.find("let cot_det").expect("cotangent fallback");
    assert!(
        authored < cotangent,
        "cotangent frame must only be the fallback"
    );
    assert!(frame.contains("dot(in.world_tangent.xyz, in.world_tangent.xyz) > 0.01"));
    assert!(frame.contains("frame_t = normalize(authored_proj);"));
    assert!(frame.contains("authored_t - geom_n * dot(authored_t, geom_n)"));
    assert!(frame.contains("frame_b = cross(geom_n, frame_t) * tangent_sign;"));
    // The vertex stage must not invent a tangent for vertices that have none.
    let vs = section(ACTOR_PBR, "fn vs_main(", "fn vs_depth_only(");
    assert!(vs.contains("let wt = (skin * vec4<f32>(in.tangent.xyz, 0.0)).xyz;"));
    assert!(vs.contains("select(in.tangent.w, -in.tangent.w, frame.eye_pos.w < 0.0)"));
    assert!(!vs.contains("in.tangent.xyz, 0.0)).xyz + vec3"));
    // Normal mapping uses the shared frame only.
    let fs = section(ACTOR_PBR, "fn fs_main(", "let world_pos =");
    assert!(fs.contains("let is_viewmodel = abs(frame.eye_pos.w) > 0.5;"));
    assert!(fs.contains("frame.eye_pos.w < 0.0 && (flags & FLAG_TWO_SIDED) != 0u;"));
    assert!(fs.contains("let front_facing = raster_front != mirrored_double;"));
    assert!(
        fs.contains(
            "shade_n = normalize(frame_t * ts_n.x + frame_b * shade_ty + geom_n * ts_n.z);"
        )
    );
}

#[test]
fn local_light_representative_point_specular_matches_map_full() {
    let actor = section(
        ACTOR_PBR,
        "fn eval_actor_local_lights(",
        "fn actor_fog_height_amount(",
    );
    let map = section(
        MAP_FULL,
        "fn eval_baked_local_lights(",
        "return LocalLightsOut(",
    );
    for needle in [
        "if ((kind == 0 || kind == 2) && lt.right_half_w.w > 0.0 && lt.up_half_h.w > 0.0) {",
        "let t_hit = select(length(l_center), dot(l_center, lt.dir_kind.xyz) / denom_p, abs(denom_p) > 1e-4);",
        "let rep = l_center + lt.right_half_w.xyz * rx + lt.up_half_h.xyz * ry;",
        "let area_r = sqrt(lt.right_half_w.w * lt.up_half_h.w);",
        "let a_prime = clamp(a_base + area_r / max(2.0 * sqrt(max(rep_len2, 1.0)), 1.0), 0.04, 1.0);",
        "spec_norm = (a_base / a_prime) * (a_base / a_prime);",
        "} else if (lt.proj_seg.w > 0.0) {",
        "let t_seg = clamp((dot(refl, l0) * r_dot_ld - dot(l0, ld)) / max(dot(ld, ld) - r_dot_ld * r_dot_ld, 1e-5), 0.0, 1.0);",
        "let spec_ndotl = clamp(dot(normal, spec_dir), 0.0, 1.0);",
    ] {
        assert!(actor.contains(needle), "actor_pbr lacks: {needle}");
    }
    assert!(actor.contains("rad * spec_ndotl * fres * (k * k * smith * spec_norm)"));
    // Wave 10D-1a: map_full now uses Valve's barn-light lobe (`w9c2b_env_wet_vrf.vfx:1619-1627`), no representative point.
    assert!(map.contains("((l_r * 4.0) + 2.0)"));
    assert!(!map.contains("a_prime"));
}

#[test]
fn degenerate_uvs_yield_no_authored_tangent() {
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let normals = [[0.0, 0.0, 1.0]; 3];
    let indices = [0, 1, 2];
    let mapped = compute_vertex_tangents(
        &positions,
        &normals,
        &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        &indices,
    );
    for t in &mapped {
        let len2 = t[0] * t[0] + t[1] * t[1] + t[2] * t[2];
        assert!((len2 - 1.0).abs() < 1e-4, "unit authored tangent {t:?}");
        assert_eq!(t[3], 1.0);
    }
    let collapsed = compute_vertex_tangents(&positions, &normals, &[[0.5, 0.5]; 3], &indices);
    assert!(
        collapsed.iter().all(|t| t[..3] == [0.0, 0.0, 0.0]),
        "{collapsed:?}"
    );
}

#[test]
fn sun_visibility_and_cloth_lobe_match_official_csgo_character_ps() {
    // Wave 9C-1: csgo_character/csgo_weapon PS (VRF-decompiled) use Schlick-Smith k = (r+1)^2/8.
    let vis = section(
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL,
        "fn csgo_sun_ggx(",
        "fn csgo_sun_fresnel(",
    );
    assert!(vis.contains("let k1 = roughness + 1.0;"));
    assert!(vis.contains("let k = (k1 * k1) * 0.125;"));
    assert!(vis.contains("(4.0 * (nol * ik + k)) * (nov * ik + k)"));
    assert!(ACTOR_PBR.contains("let sun_noh = dot(shade_n, half_vec);"));
    assert!(ACTOR_PBR.contains("csgo_sun_fresnel(f0, dot(sun_dir, half_vec))"));
    // g_bClothShading lobe: no V_Neubelt clamp, official 0.124999918 scale and NdotV + 0.001 bias.
    let cloth = section(ACTOR_PBR, "fn direct_cloth_lobe(", "fn sticker_fit(");
    assert!(cloth.contains("0.124999918 * ndotl"));
    assert!(cloth.contains("ndotv + 0.001"));
    assert!(!cloth.contains("0.00001532"));
    assert!(ACTOR_PBR.contains("dot(roughness_axes, vec2<f32>(0.5))"));
}

#[test]
fn skin_sss_matches_official_csgo_character_sss_combo() {
    // w9c1_csgo_character_sss_vrf.vfx:900-913: the sun falloff uses the soft normal.
    // The probe variant uses its own per-channel normal in Wave 10G-2.
    assert!(!ACTOR_PBR.contains("let sss_n = shade_n;"));
    assert!(ACTOR_PBR.contains(
        "csgo_character_sss_diffuse(shade_n, sss_n, sun_dir, skin_curvature, skin_mask)"
    ));
    assert!(
        ACTOR_PBR.contains("character_probe_normal(shade_n, geom_n, mat.skin_params.x, skin_mask)")
    );
    assert!(
        ACTOR_PBR.contains("character_probe_normal(shade_n, geom_n, mat.skin_params.y, skin_mask)")
    );
    assert!(
        ACTOR_PBR.contains("character_probe_normal(shade_n, geom_n, mat.skin_params.z, skin_mask)")
    );
    assert!(ACTOR_PBR.contains("return normalize(mix(shade_n, geom_n, softness * skin_mask));"));
    assert!(ACTOR_PBR.contains("select(pos, neg, axis < vec3<f32>(0.0)) * (axis * axis)"));
    assert!(ACTOR_PBR.contains("dot(raw_actor_pos, forward) + 1.0 - 16.0"));
    assert!(ACTOR_PBR.contains("world_pos - forward * max(plane_distance, 0.0)"));
    assert!(ACTOR_PBR.contains("sample_actor_local_ibl(probe_pos,"));
    assert!(ACTOR_PBR.contains("let visibility = probe.a * world_csm;"));
    assert!(ACTOR_PBR.contains("(q - center) * 0.8500000238418579 + center, is_viewmodel"));
    assert!(ACTOR_PBR.contains("falloff * 0.5 - vec3<f32>(0.25)"));
}

#[test]
fn wave10b_official_character_sss_local_lights_and_bitangent_sign() {
    // w9c1_csgo_character_sss_vrf.vfx:903-913 (sun) == :1250-1253 (local lights): one helper.
    let sss = section(
        ACTOR_PBR,
        "fn csgo_character_sss_diffuse(",
        "fn eval_actor_local_lights(",
    );
    assert!(sss.contains("let nol = max(0.0, dot(n, l));"));
    assert!(sss.contains("let s = soft + sat2 * (vec3<f32>(1.0) - soft);"));
    assert!(sss.contains("vec2<f32>(soft_nol * 0.5 + 0.5, curvature)"));
    assert!(sss.contains("falloff * 0.5 - vec3<f32>(0.25)"));
    assert!(sss.contains("return mix(vec3<f32>(nol), sss, vec3<f32>(mask));"));
    let local = section(
        ACTOR_PBR,
        "fn eval_actor_local_lights(",
        "fn actor_fog_height_amount(",
    );
    assert!(local.contains("if (ndotl <= 0.0 && !has_sss) { continue; }"));
    assert!(local.contains(
        "csgo_character_sss_diffuse(normal, sss_n, light_dir, skin_curvature, skin_mask)"
    ));
    assert!(local.contains("total_diffuse = total_diffuse + rad * light_diffuse;"));
    assert_eq!(ACTOR_PBR.matches("csgo_character_sss_diffuse(").count(), 3);
    // :901 curvature remap verbatim (unclamped; g_sTrilinearClamp clamps).
    assert!(ACTOR_PBR.contains(
        "mat.skin_params.w * 0.3976777493953704833984375 + (-0.0101010091602802276611328125)"
    ));
    // :445-467 bitangent sign: y flip on front faces only; `_16113` never flips y, uses input_3.
    assert!(ACTOR_PBR.contains("let shade_ty = select(-ts_n.y, ts_n.y, front_facing);"));
    assert!(ACTOR_PBR.contains(
        "sss_n = normalize(frame_t * ts_n.x - frame_b * ts_n.y + select(-geom_n, geom_n, front_facing) * ts_n.z);"
    ));
}

#[test]
fn csgo_character_wave_10b2_horizon_wet_and_decode_are_verbatim() {
    // `_22996` / `_22997` (w9c1_csgo_character_sss_vrf.vfx:961, :1293) behind `_20061` = PVC._m2.w (:954-955).
    let horizon = section(
        ACTOR_PBR,
        "fn csgo_character_horizon_term(",
        "fn csgo_character_wet_skin_diffuse(",
    );
    assert!(ACTOR_PBR.contains(
        "select(1.0, csgo_character_horizon_term(normal, light_dir, surface_ao), is_character)"
    ));
    assert!(
        ACTOR_PBR
            .contains("select(1.0, csgo_character_horizon_term(shade_n, sun_dir, ao), !is_weapon)")
    );
    assert!(horizon.contains(
        "smoothstep(0.0, 1.0, clamp(dot(n, l) / sqrt(max(1.0 - ao, 9.9999997473787516355514526367188e-06)), 0.0, 1.0))"
    ));
    assert!(
        ACTOR_PBR
            .contains("let rad = lt.color_shadow.rgb * cookie * (atten * weight * vis * horizon);")
    );
    assert!(ACTOR_PBR.contains("* sun_energy * sun_horizon;"));
    // `_6616 > 0` wet-skin branch (:915-920 sun, :1255-1260 local); dry `_6616 = 0` (:509).
    let wet = section(
        ACTOR_PBR,
        "fn csgo_character_wet_skin_diffuse(",
        "fn eval_actor_local_lights(",
    );
    assert!(wet.contains("((0.5 + nol * 0.5) + pow(1.0 - clamp(d, 0.0, 1.0), 4.0)) * clamp((d + 0.20000000298023223876953125) * 4.0, 0.0, 1.0)"));
    assert!(wet.contains("clamp(mix(dot(mix(n, wet_n, vec3<f32>(10.0)), l), 1.0, w), 0.0, 1.0)"));
    assert!(wet.contains("return mix(sss, vec3<f32>(rim * wrap), vec3<f32>(w));"));
    assert_eq!(
        ACTOR_PBR
            .matches("csgo_character_wet_skin_diffuse(")
            .count(),
        3
    );
    // :424-426 normal decode has no z floor; :407-408 AO is the raw sample.
    assert!(ACTOR_PBR.contains(
        "let z = (1.0 - abs(xy.x)) - abs(xy.y);\n    return normalize(vec3<f32>(xy, z));"
    ));
}

#[test]
fn wave_10b_uncited_actor_constants_are_gone() {
    for banned in [
        "max(z, 0.001)",
        "0.15, 1.0)",
        "max(roughness, 0.24)",
        "* 0.88",
        "* ao * 0.45",
        "dyn_pt_spec * 0.18",
        "point_spec_weight",
    ] {
        assert!(
            !ACTOR_PBR.contains(banned),
            "uncited constant still present: {banned}"
        );
    }
    assert!(ACTOR_PBR.contains("evaluate_dynamic_point_lights_pbr(world_pos, shade_n, view_dir, roughness, f0, 1.0, select(cloth, 0.0, is_weapon), dot(roughness_axes, vec2<f32>(0.5)), shade_n)"));
}

#[test]
fn wave_10b4_sun_gate_tail_and_cloth_point_lights_are_verbatim() {
    // Sun gate: w9c1_csgo_character_vrf.vfx:1549 + :1717 `dot(L, N) * shadow > 0`.
    assert!(ACTOR_PBR.contains("if (has_sss || dot(sun_dir, shade_n) * visibility > 0.0) {"));
    assert!(ACTOR_PBR.contains("w9c1_csgo_character_sss_vrf.vfx:900-913"));
    assert!(!ACTOR_PBR.contains(
        "    if (visibility > 0.0) {
        let fresnel"
    ));
    // Composition tail: character vfx:2132-2146 / :2342, weapon vfx:2251.
    for needle in [
        "let rough_sum = roughness_axes.x + roughness_axes.y;",
        "let spec_boost = vec3<f32>(1.0) + f0 * ((0.125 * (rough_sum_sq * rough_sum_sq)) * clamp(dot(shade_n, view_dir), 0.0, 1.0));",
        "let spec_tail = select(mix(spec_boost, vec3<f32>(1.0), vec3<f32>(cloth)), spec_boost, is_weapon) * indirect_ao;",
        "let spec_sum = direct_spec + dyn_pt_spec + local_lighting.spec;",
        "spec_sum * spec_tail",
        "w9c1_csgo_weapon_vrf.vfx:2251",
    ] {
        assert!(ACTOR_PBR.contains(needle), "missing `{needle}`");
    }
    // No viewmodel-weapon-only AO on point lights (Valve: diffuse has no AO, spec AO is `_13436`).
    assert!(!ACTOR_PBR.contains("dyn_pt_light = dyn_pt_light * ao"));
    assert!(!ACTOR_PBR.contains("dyn_pt_spec = dyn_pt_spec * ao"));
    // Cloth lobe on dynamic point lights: w9c1_csgo_character_sss_vrf.vfx:1278-1289.
    let shadow = include_str!("../shaders/shadow_sample.wgsl");
    let pt = section(
        shadow,
        "fn evaluate_dynamic_point_lights_pbr(",
        "return light;",
    );
    assert!(pt.contains(
        "    cloth: f32,
    cloth_roughness: f32,"
    ));
    assert!(pt.contains("let a = max(cloth_roughness * cloth_roughness, 9.9999997e-6);"));
    assert!(pt.contains("let v = clamp(ndotv + 0.001, 0.0, 1.0);"));
    assert!(pt.contains(
        "lobe = mix(lobe, sheen / ((ndotl + v) - ndotl * v) * 0.124999918 * ndotl, cloth);"
    ));
}

#[test]
fn wave_10b3_env_normalization_matches_official_composite() {
    // w9c1_csgo_character_vrf.vfx:2347 / w9c1_csgo_weapon_vrf.vfx:2256:
    // min(lum(ambientSH) / dot(vec4(N,1), normSH/acc), max(r*_m4.x + _m4.y, 1.0)).
    let norm = section(
        ACTOR_PBR,
        "fn sample_actor_local_ibl(",
        "fn select_channel(",
    );
    assert!(norm.contains("let initial_weight = 0.00999999977648258209228515625;"));
    assert!(norm.contains("mix(projected, ray, roughness)"));
    assert!(norm.contains("result = result + tile_col * w;"));
    assert!(norm.contains("normalization_sh = normalization_sh + pr.normalization * w;"));
    assert!(norm.contains("if (native_weight > 0.9900000095367431640625)"));
    assert!(norm.contains(
        "dot(vec4<f32>(world_to_source(env_normal), 1.0), normalization_sh / native_weight)"
    ));
    assert!(norm.contains("return radiance * min(ambient_luma / captured_luma, norm_cap);"));
    let composite = section(ACTOR_PBR, "var env_spec =", "// Third-person probe rim");
    assert!(!composite.contains("is_weapon"));
    assert_eq!(composite.matches("sample_actor_local_ibl(").count(), 1);
    assert!(composite.contains("sample_actor_sky_env(ray, roughness)"));
    assert!(ACTOR_PBR.contains("w9c1_csgo_character_vrf.vfx:2347"));
    for banned in [
        "ENV_NORMALIZATION_ROUGHNESS_BEGIN",
        "ENV_NORMALIZATION_MAX",
        "mix(1.0, ENV_NORMALIZATION",
    ] {
        assert!(
            !ACTOR_PBR.contains(banned),
            "unverified env-normalization ramp still present: {banned}"
        );
    }
}

/// CPU mirror of `csgo_character_probe_rim` (w10g2_character_vrf.vfx:2014-2025, lobe B of `_10306`).
fn probe_rim(irradiance: f32, n: [f32; 3], v: [f32; 3], gradient: [f32; 3]) -> f32 {
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let normalize = |a: [f32; 3]| {
        let l = dot(a, a).sqrt();
        [a[0] / l, a[1] / l, a[2] / l]
    };
    let h = normalize([n[0] + v[0], n[1] + v[1], n[2] + v[2]]);
    let nh = dot(h, n);
    let grazing = (1.0 - nh * nh).max(0.0);
    let nv = (dot(v, n).max(0.0) + 0.001).clamp(0.0, 1.0);
    let dir = if dot(gradient, gradient) == 0.0 {
        [0.0, 0.0, 1.0]
    } else {
        gradient
    };
    let g = dot(n, normalize(dir)).max(0.0);
    irradiance * ((grazing.powf(2.170_138_8) / ((g + nv) - g * nv)) * 0.792_534_1) * g
}

#[test]
fn third_person_probe_rim_lobe_matches_official_character_ps() {
    // Facing the camera there is no rim.
    assert_eq!(
        probe_rim(1.0, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]),
        0.0
    );
    // Grazing view along the probe gradient: (1 - 0.5)^2.170139 * 0.7925341 / (1 + 0.001 - 0.001).
    let grazing = probe_rim(2.0, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.0, 3.0]);
    assert!(
        (grazing - 2.0 * 0.5_f32.powf(2.170_138_8) * 0.792_534_1).abs() < 1e-5,
        "{grazing}"
    );
    // A zero gradient falls back to +Z; a normal facing away from the gradient gets nothing.
    assert_eq!(
        probe_rim(1.0, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0; 3]),
        grazing / 2.0
    );
    assert_eq!(
        probe_rim(1.0, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        0.0
    );

    let rim = section(
        ACTOR_PBR,
        "fn csgo_character_probe_rim(",
        "fn pearlescent_albedo(",
    );
    assert!(rim.contains("let nv = clamp(max(0.0, dot(v, n)) + 0.001, 0.0, 1.0);"));
    assert!(rim.contains(
        "let dir = select(gradient, vec3<f32>(0.0, 0.0, 1.0), length(gradient) == 0.0);"
    ));
    assert!(rim.contains(
        "irradiance * (((pow(grazing, 2.170138835906982421875) / ((g + nv) - (g * nv))) * 0.7925341129302978515625) * g)"
    ));
    let gradient = section(
        ACTOR_PBR,
        "fn probe_face_gradient(",
        "fn sample_actor_probe_box_gradient(",
    );
    assert!(gradient.contains("return vec3<f32>(neg.x - pos.x, neg.y - pos.y, pos.z - neg.z);"));

    // The rim replaces env specular through a per-channel max before `* _13436`, third-person only,
    // and is never multiplied by albedo.
    let fs = section(ACTOR_PBR, "fn fs_main(", "return vec4<f32>(max(outgoing");
    let gate = fs
        .find("if (!is_viewmodel && !is_weapon && !is_hair) {")
        .expect("third-person rim gate");
    let max = fs
        .find("env_spec = max(rim * (rim_mask * ao_mask * rim_edge), env_spec);")
        .expect("rim max");
    let add = fs
        .find("indirect = indirect + env_spec * indirect_ao;")
        .expect("env add");
    assert!(gate < max && max < add);
    assert!(fs.contains(
        "let rim_mask = select(1.0, rim_mask_sample, (flags & FLAG_HAS_RIM_MASK) != 0u);"
    ));
    assert!(
        fs.contains(
            "let ao_mask = clamp(ao - ao_masking, 0.0, 1.0) / max(1.0 - ao_masking, 1e-4);"
        )
    );
    assert!(fs.contains("let rim = csgo_character_probe_rim(probe.rgb, world_to_source(shade_n), world_to_source(view_dir), rim_gradient);"));
    assert!(fs.contains("pow(clamp(rim_dg, 0.0, 1.0), 0.333000004291534423828125), rim_dn)"));
    assert!(!fs.contains("indirect_fresnel * radiance * indirect_ao"));
}
