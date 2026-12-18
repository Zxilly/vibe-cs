const MAP: &str = include_str!("../shaders/map_full.wgsl");

#[test]
fn valve_glass_uses_cubemap_refraction_and_transmission_blending() {
    let glass = MAP
        .split_once("fn sample_glass_refraction(")
        .unwrap()
        .1
        .split_once("fn fs_main(")
        .unwrap()
        .0;
    for formula in [
        "refract(-v, n, 0.66)",
        "mix(mat.glass_params.z, 1.0, raw_r)",
        "lighting.ibl_flags.y * sqrt(r)",
        "0.4444444477558136 * (1.0 - geom_nov * geom_nov)",
        "mix(0.04, 1.0, pow(1.0 - no_v, 5.0))",
        "tint_tex.rgb * vertex_tint * select(vec3<f32>(1.0), in.tint.rgb, opaque)",
        "transmission * dust_color * pow(tint, vec3<f32>(1.6))",
        "1.0 - dot(transmission, LUMA)",
    ] {
        assert!(glass.contains(formula), "missing {formula}");
    }
    for stale in [
        "opaque_color",
        "opaque_depth",
        "g_thick",
        "glass_ior",
        "0.02, 1.0",
    ] {
        assert!(!glass.contains(stale), "unexpected {stale}");
    }
}

#[test]
fn rope_wgsl_parses_and_validates_with_naga() {
    use wgpu::naga;
    let rope = include_str!("../shaders/rope.wgsl");
    let source = format!("{rope}\n{}", crate::shadows_gpu::SHADOW_SAMPLE_WGSL);
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|err| panic!("{}", err.emit_to_string(&source)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|err| panic!("{err:?}"));
}
