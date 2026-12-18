//! Contracts for the `csgo_water_fancy` SSR march and `F_WETNESS` height UV wiring in `map_full.wgsl`.

use super::MapMaterialUniforms;

const SHADER: &str = include_str!("../shaders/map_full.wgsl");

#[test]
fn water_ssr_uses_valve_depth_hit_interpolation_and_distance_fade() {
    // csgo_water_fancy PS static 92: _3353, _3746, _22272, _5420, _3272 and _12509.
    for contract in [
        "textureLoad(opaque_depth, pixel, 0)",
        "u32(mat.water_ssr.x * view_fade)",
        "step_size *= 1.15",
        "difference < max_thickness * step_size",
        "difference / (difference - previous_difference)",
        "let hit_uv = mix(uv, previous_uv, fraction)",
        "pow(progress, 4.0)",
        "max(0.0, luma - mat.water_ssr_ext.y)",
        "(t * mat.water_waves0.w) * 0.5",
    ] {
        assert!(SHADER.contains(contract), "missing water SSR: {contract}");
    }
}

#[test]
fn wetness_height_samples_through_its_affine_uv() {
    assert!(SHADER.contains(
        "eval_affine(mat.wet_height_u, mat.wet_height_v, in.uv, in.uv2, in.world_pos, base_n)"
    ));
    assert!(
        !SHADER.contains(
            "textureSampleBias(tex_height0, samp_repeat, in.uv, frame.wind_dir_extra.z).r"
        )
    );
}

#[test]
fn new_material_lanes_trail_the_uniform_block_in_wgsl_order() {
    let size = std::mem::size_of::<MapMaterialUniforms>();
    assert_eq!(size % 16, 0);
    assert_eq!(
        std::mem::offset_of!(MapMaterialUniforms, water_ssr_ext),
        size - 48 - 160
    );
    assert_eq!(
        std::mem::offset_of!(MapMaterialUniforms, wet_height_u),
        size - 32 - 160
    );
    assert_eq!(
        std::mem::offset_of!(MapMaterialUniforms, wet_height_v),
        size - 16 - 160
    );
    let decl = SHADER.find("water_ssr_ext: vec4<f32>").expect("wgsl lane");
    let glass = SHADER
        .find("glass_options: vec4<f32>")
        .expect("glass options lane");
    assert!(
        glass < decl,
        "new lanes must follow glass_options like the Rust struct"
    );
}
