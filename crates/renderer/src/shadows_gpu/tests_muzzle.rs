#[test]
fn standard_particle_lights_use_meter_attenuation_without_a_second_pov_light() {
    let shader = include_str!("../shaders/shadow_sample.wgsl");
    assert!(shader.contains("point_inverse_square: vec4<u32>"));
    assert!(shader.contains("max(d2, 1.0) * (0.0254 * 0.0254)"));
    assert!(shader.contains("if (shadow_u.point_inverse_square[i] != 0u)"));
    assert!(shader.contains("smoothstep(0.0, 1.0, (1.0 - sqrt(d2 / r2)) * 10.0)"));
    assert!(shader.contains("edge / distance_sq_m"));
    let stage = include_str!("../engine/vfx_stage.rs");
    assert!(!stage.contains("pov_muzzle_light("));
    assert!(!include_str!("types.rs").contains("fn muzzle_flash("));
}
