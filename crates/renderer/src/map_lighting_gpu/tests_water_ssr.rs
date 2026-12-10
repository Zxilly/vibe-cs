//! Contracts for the `csgo_water_fancy` SSR march and `F_WETNESS` height UV wiring in `map_full.wgsl`.

use super::MapMaterialUniforms;

const SHADER: &str = include_str!("../shaders/map_full.wgsl");

#[test]
fn water_ssr_marches_cs2_forward_step_budget_with_jitter_and_boost() {
    // `g_nSSRMaxForwardSteps` defaults to 20 in `source-assets/src/material/water.rs`.
    assert!(SHADER.contains("const WATER_SSR_MAX_FORWARD_STEPS: i32 = 20;"));
    assert!(SHADER.contains("for (var s: i32 = 0; s < WATER_SSR_MAX_FORWARD_STEPS; s = s + 1)"));
    assert!(SHADER.contains("clamp(i32(round(mat.water_ssr.x)), 1, WATER_SSR_MAX_FORWARD_STEPS)"));
    assert!(SHADER.contains("ssr_ign * mat.water_ssr_ext.x"), "IGN start jitter must use g_flSSRSampleJitter");
    assert!(SHADER.contains("mat.water_ssr_ext.z * step(mat.water_ssr_ext.y, ssr_luma)"));
    for stale in ["clamp(i32(round(mat.water_ssr.x)), 4, 8)", "for (var s: i32 = 0; s < 8; s = s + 1)"] {
        assert!(!SHADER.contains(stale), "map_full.wgsl still contains `{stale}`");
    }
}

#[test]
fn wetness_height_samples_through_its_affine_uv() {
    assert!(SHADER.contains("eval_affine(mat.wet_height_u, mat.wet_height_v, in.uv, in.uv2, in.world_pos, base_n)"));
    assert!(!SHADER.contains("textureSampleBias(tex_height0, samp_repeat, in.uv, frame.wind_dir_extra.z).r"));
}

#[test]
fn new_material_lanes_trail_the_uniform_block_in_wgsl_order() {
    let size = std::mem::size_of::<MapMaterialUniforms>();
    assert_eq!(size % 16, 0);
    assert_eq!(std::mem::offset_of!(MapMaterialUniforms, water_ssr_ext), size - 48 - 144);
    assert_eq!(std::mem::offset_of!(MapMaterialUniforms, wet_height_u), size - 32 - 144);
    assert_eq!(std::mem::offset_of!(MapMaterialUniforms, wet_height_v), size - 16 - 144);
    let decl = SHADER.find("water_ssr_ext: vec4<f32>").expect("wgsl lane");
    let ior = SHADER.find("glass_ior: vec4<f32>").expect("glass_ior lane");
    assert!(ior < decl, "new lanes must follow glass_ior like the Rust struct");
}
