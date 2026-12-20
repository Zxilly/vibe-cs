//! Wave 10D-1b contracts of `shaders/actor_pbr.wgsl`: baked local-light specular joins the
//! `_16324 * _10288 * _13436` composition tail, weapon sun cloth is 0, env specular AO is plain `_13436`.

const ACTOR_PBR: &str = include_str!("../shaders/actor_pbr.wgsl");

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
fn baked_local_light_specular_receives_the_composition_tail() {
    // w9c1_csgo_character_vrf.vfx:2342 `_15752 = .. + (_16324 * _10288) * _13436`; weapon :2251.
    let local = section(
        ACTOR_PBR,
        "fn eval_actor_local_lights(",
        "fn actor_fog_height_amount(",
    );
    assert!(local.contains(") -> ActorLocalLighting {"));
    assert!(
        local.contains("return ActorLocalLighting(base_diffuse * total_diffuse, total_specular);")
    );
    assert!(!local.contains("spec_scale"));
    assert!(ACTOR_PBR.contains("let spec_sum = direct_spec + dyn_pt_spec + local_lighting.spec;"));
    assert!(
        ACTOR_PBR.contains(
            "spec_sum * spec_tail + base_diffuse * dyn_pt_light + local_lighting.diffuse"
        )
    );
    assert!(ACTOR_PBR.contains(
        "let spec_tail = select(mix(spec_boost, vec3<f32>(1.0), vec3<f32>(cloth)), spec_boost, is_weapon) * indirect_ao;"
    ));
    // The uncited weapon-only AO scale on baked local-light specular is gone.
    assert!(!ACTOR_PBR.contains("select(1.0, ao, is_weapon)"));
}

#[test]
fn weapon_sun_specular_has_no_cloth_lobe() {
    // w9c1_csgo_weapon_vrf.vfx has no g_bClothShading: weapons never read cloth from rm.a.
    assert!(ACTOR_PBR.contains("let sun_cloth = select(cloth, 0.0, is_weapon);"));
    assert!(ACTOR_PBR.contains(
        "direct_cloth_lobe(sun_noh, ndotl, ndotv, dot(sun_axes, vec2<f32>(0.5))), sun_cloth);"
    ));
    let packed = section(
        ACTOR_PBR,
        "if ((flags & FLAG_PACKED_SURFACE) != 0u) {",
        "if ((flags & FLAG_HAS_NORMAL) != 0u)",
    );
    assert!(packed.contains("if (is_weapon) {\n                pearlescence_mask = rm.a;\n            } else {\n                cloth = rm.a;"));
    assert!(
        ACTOR_PBR.contains(
            "select(cloth, 0.0, is_weapon), dot(roughness_axes, vec2<f32>(0.5)), shade_n);"
        )
    );
}

#[test]
fn actor_env_specular_ao_is_plain_indirect_ao() {
    // w9c1_csgo_character_vrf.vfx:2347 / w9c1_csgo_weapon_vrf.vfx:2256: env `* _13436`, _13436 = _21713 * _17476.
    assert!(
        ACTOR_PBR
            .contains("sample_dynamic_ao(in.clip_pos, geom_n) * sample_screen_sao(in.clip_pos.xy)")
    );
    assert_eq!(
        ACTOR_PBR
            .matches("env_spec = indirect_fresnel * radiance;")
            .count(),
        1
    );
    assert_eq!(
        ACTOR_PBR
            .matches("indirect = indirect + env_spec * indirect_ao;")
            .count(),
        1
    );
    assert!(!ACTOR_PBR.contains("compute_specular_ao"));
    assert!(!ACTOR_PBR.contains("spec_occlusion"));
}

#[test]
fn sss_curvature_is_valve_no_stream_fwidth_ratio() {
    // csgo_character PS S_SUBSURFACE_SCATTERING=1, S_USE_PER_VERTEX_CURVATURE=0 (sid 4):
    // `_10476 = length(fwidth(input_3.xyz)) / length(fwidth(input_2.xyz))`, `_7515 = _10476 * scale * 0.3976.. - 0.0101..`.
    assert!(ACTOR_PBR.contains(
        "let derivative_curvature = length(fwidth(raw_n)) / length(fwidth(raw_actor_pos));"
    ));
    assert!(ACTOR_PBR.contains(
        "let skin_curvature = sss_curvature_raw * mat.skin_params.w * 0.3976777493953704833984375"
    ));
    assert!(!ACTOR_PBR.contains("let curv_raw = sqrt("));
}
