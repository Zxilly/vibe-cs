//! Lightmapped detail modulation and standard-material detail overlay.

const SHADER: &str = include_str!("../shaders/map_full.wgsl");

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn detail_overlay(albedo: f32, detail: f32, gamma22: bool) -> f32 {
    let safe = albedo.max(0.0);
    let enc = if gamma22 {
        safe.powf(1.0 / 2.2)
    } else {
        linear_to_srgb(safe)
    };
    let c = detail * 0.9961;
    let ov = (if enc >= 0.5 {
        1.0 - (1.0 - c) * (1.0 - enc) * 2.0
    } else {
        c * enc * 2.0
    })
    .max(0.0);
    if gamma22 {
        ov.powf(2.2)
    } else {
        srgb_to_linear(ov)
    }
}

fn detail_amount(blend_factor: f32, blend_to_full: f32, mask: f32) -> f32 {
    blend_factor * mask.max(blend_to_full)
}

#[test]
fn detail_overlay_is_neutral_at_mid_grey_in_encoded_space() {
    for albedo in [0.05_f32, 0.2, 0.5, 0.8] {
        // A 0.5/0.9961 detail texel leaves the sRGB-encoded albedo unchanged.
        let out = detail_overlay(albedo, 0.5 / 0.9961, false);
        assert!((out - albedo).abs() < 2e-3, "{albedo} -> {out}");
        let out22 = detail_overlay(albedo, 0.5 / 0.9961, true);
        assert!((out22 - albedo).abs() < 2e-3, "{albedo} -> {out22}");
    }
    // Brighter detail brightens, darker darkens.
    assert!(detail_overlay(0.2, 0.8, false) > 0.2);
    assert!(detail_overlay(0.2, 0.2, false) < 0.2);
}

#[test]
fn detail_amount_uses_blend_to_full_floor() {
    assert!((detail_amount(0.8, 0.0, 0.25) - 0.2).abs() < 1e-6);
    assert!((detail_amount(0.8, 0.5, 0.25) - 0.4).abs() < 1e-6);
    assert!((detail_amount(1.0, 0.0, 1.0) - 1.0).abs() < 1e-6);
}

#[test]
fn lightmapped_detail_modulates_the_blended_albedo_in_linear_space() {
    // csgo_lightmappedgeneric PS, S_DETAILTEXTURE=1, with and without S_LAYERS.
    let modulate = |base: f32, detail: f32, tint: f32, blend: f32| {
        base * (1.0 + (detail * tint * 2.0 - 1.0) * blend)
    };
    for blend in [0.0, 0.25, 0.65, 1.0, 1.4] {
        assert_eq!(modulate(0.4, 0.5, 1.0, blend), 0.4);
    }
    assert!((modulate(0.4, 0.75, 0.5, 0.25) - 0.375).abs() < 1e-6);
    assert!((modulate(0.4, 0.75, 1.0, 1.4) - 0.68).abs() < 1e-6);
    assert!(SHADER.contains(
        "albedo = albedo * mix(vec3<f32>(1.0), d_raw * mat.detail_tint.rgb * 2.0, mat.detail_params.y);"
    ));
    assert!(!SHADER.contains("detail_srgb_to_linear(d_raw)"));
}

#[test]
fn map_full_wgsl_uses_reference_detail_overlay() {
    for needle in [
        "fn detail_overlay(albedo: vec3<f32>, detail: vec3<f32>, gamma22: bool) -> vec3<f32>",
        "let c = detail * 0.9961;",
        "mat.detail_params.y * max(d_mask_tex, mat.detail_params.z)",
        "d_target = detail_overlay(albedo, d_raw, d_gamma22);",
    ] {
        assert!(SHADER.contains(needle), "map_full.wgsl missing `{needle}`");
    }
    assert!(
        !SHADER.contains("ov * mat.detail_tint.rgb"),
        "overlay detail must not apply the lightmapped-only tint"
    );
    // Reference loads detail colour with `loadTexture(index, false)`: sampled values stay encoded.
    let features = include_str!("material_features.rs");
    assert!(
        features.contains("get_tex(ci, false)"),
        "detail colour must bind a non-sRGB view"
    );
}

#[test]
fn fancy_water_depth_cap_is_authored_in_metres() {
    // `g_flWaterMaxDepth = 0.5` caps the measured Source-unit column at 50 units, not 1.
    let cap = |measured: f32, max_depth_m: f32| measured.min(max_depth_m * 100.0);
    assert!((cap(40.0, 0.5) - 40.0).abs() < 1e-6);
    assert!((cap(400.0, 0.5) - 50.0).abs() < 1e-6);
    let fog = |depth_units: f32, strength: f32| 1.0 - (-depth_units * strength * 0.01).exp();
    assert!(fog(cap(400.0, 0.5), 0.5) > 0.2, "deep water must absorb");
}

#[test]
fn flow_water_column_is_vertical_along_pixel_ray() {
    // Eye at y=100 looking 45 degrees down; surface hit at y=0, bed 1.5x further on the ray.
    let (eye_y, surf_y, surf_z, bed_z) = (100.0_f32, 0.0_f32, 141.42_f32, 212.13_f32);
    let column = (surf_y - eye_y) * (1.0 - bed_z / surf_z);
    assert!((column - 50.0).abs() < 0.05, "{column}");
}

#[test]
fn map_full_wgsl_water_follows_reference() {
    for needle in [
        "water_depth = min(measured, mat.water_column.y * 100.0);",
        "column = (in.world_pos.y - frame.eye_pos.y) * (1.0 - bed_z / max(surf_z, 1e-4));",
        "col = clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));",
    ] {
        assert!(SHADER.contains(needle), "map_full.wgsl missing `{needle}`");
    }
    assert!(!SHADER.contains("max(mat.water_column.y, 1.0))"));
}

#[test]
fn map_full_wgsl_parses_and_validates_with_naga() {
    use wgpu::naga;
    let src = format!("{SHADER}\n{}", crate::shadows_gpu::SHADOW_SAMPLE_WGSL);
    let module =
        naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{e:?}"));
}

/// The `fs_main` body from the lightmap branch to the end of the indirect selection.
fn indirect_block() -> &'static str {
    let start = SHADER
        .find("    if (use_lm) {\n        let lm_irr")
        .expect("lightmap branch");
    let end = start
        + SHADER[start..]
            .find("    // 968dc392 pixelProbes")
            .expect("probe override");
    &SHADER[start..end]
}

#[test]
fn map_full_wgsl_indirect_diffuse_follows_vrf_radiometry() {
    let block = indirect_block();
    // Lightmap irradiance is used as baked (VRF lighting.slang:583-601); it already carries the
    // 1/pi of the diffuse BRDF (lighting.slang:563), so no pi or hemisphere fill is applied.
    assert!(block.contains("var irr = lm_irr;"));
    assert!(
        block.contains(
            "irr = generic_directional_irradiance(lm_irr, lm_dir, tangent_n, curvature);"
        )
    );
    assert!(!block.contains("frame.sky_color.rgb, shade_n"));
    assert!(!block.contains("hemi"));
    assert!(!block.contains("3.14159"));
    // No baked light at all: the environment at roughness 1 (VRF lighting.slang:693-713) and full
    // sun visibility before the shadow map, not `hemi * 0.55` / `0.85`.
    assert!(block.contains("indirect_light = sample_local_ibl_detailed(in.world_pos, shade_n, 1.0, IBL_STANDARD).color;"));
    assert!(block.contains("sun_vis = select(1.0, 0.45, is_sky);"));
    assert!(!SHADER.contains("indirect_light = hemi * 0.55;"));
    // Valve LM tail (w10d1a2_env_lm_vrf.vfx:1363,1675-1677): material AO reaches sun specular via `_20418`,
    // never sun diffuse.
    assert!(
        SHADER.contains("var direct_spec = sun_spec * ndotl * sun_light + local_out.specular;")
    );
    assert!(!SHADER.contains("frame.sun_color.rgb * (ndotl * sun_vis * ao)"));
    // Geometric specular AA applies to every surface (surface_height_layers.slang:242).
    assert!(SHADER.contains("roughness = max(roughness, geom_r);"));
}

#[test]
fn static_shadow_cascades_refine_both_baked_visibility_sources() {
    let from_vertex = SHADER.find("sun_vis = in.vlight.a;").unwrap();
    let near = SHADER
        .find("sun_vis = resolve_baked_sun_shadow(sun_vis, in.world_pos, base_n);")
        .unwrap();
    let probe = SHADER.find("sun_vis = sampled.a;").unwrap();
    let dynamic = SHADER.find("let csm = sample_sun_shadow_csm(").unwrap();
    assert!(from_vertex < near && near < probe && probe < dynamic);
    assert!(
        SHADER[from_vertex..near]
            .contains("frame.sky_color.w > 0.5 && !is_dynamic_prop && (use_lm || has_vlight)")
    );
}

#[test]
fn generic_lut_tail_shares_the_map_shader_without_the_old_heuristics() {
    // The low-quality lightmap tail has no energy split. The quality-one generic tail
    // takes it only from Valve's BRDF LUT when S_SPECULAR_INDIRECT is enabled.
    assert!(SHADER.contains("if (is_generic && lighting.ibl_flags.z > 0.5) {"));
    assert!(SHADER.contains("indirect_diffuse = indirect_light * (vec3<f32>(1.0) - spec_weight);"));
    for stale in [
        "energy_keep",
        "brdf.multi",
        "fn eval_env_brdf",
        "BrdfSplitSum",
        "compute_specular_ao",
        "spec_ao",
    ] {
        assert!(
            !SHADER.contains(stale),
            "map_full.wgsl still contains `{stale}`"
        );
    }
}

#[test]
fn decal_blend_keeps_base_normal_metalness_and_detail_mask_uv_layer() {
    let decal = SHADER
        .find("} else if (blend_kind == 5u) {")
        .expect("decal branch");
    let two_tex = SHADER[decal..]
        .find("} else if (has_two_texture) {")
        .expect("two-texture branch")
        + decal;
    let body = &SHADER[decal..two_tex];
    for needle in [
        "textureSampleBias(tex_metalness",
        "textureSampleBias(tex_normal0",
        "decode_hemi_oct_normal(dnr0.rg)",
    ] {
        assert!(
            body.contains(needle),
            "decal blend must evaluate `{needle}`"
        );
    }
    for needle in [
        "let d_mask_uv = select(in.uv, in.uv2, mat.detail_v.w > 1.5);",
        "textureSampleBias(tex_aux, samp_repeat, d_mask_uv,",
        "d_layer_w = select(select(d_share1, d_share2, mat.detail_params.w > 0.5), w2, mat.detail_params.w > 1.5);",
    ] {
        assert!(SHADER.contains(needle), "map_full.wgsl missing `{needle}`");
    }
    // Composed-module naga validation: `map_gpu::tests_tangent::map_full_wgsl_with_tangent_attribute_validates_with_naga`.
}
