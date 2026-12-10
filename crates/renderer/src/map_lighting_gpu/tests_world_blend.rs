//! Track 3C contracts: height-blend border packing, caustic extras and glass refraction.

use bytemuck::Zeroable;

use super::material_borders::{BORDER_COLOR_NONE, pack_caustics_ext, pack_layer_borders};
use super::uniforms::MapMaterialUniforms;

const SHADER: &str = include_str!("../shaders/map_full.wgsl");

#[test]
fn layer_borders_pack_empty_as_disabled() {
    let mut u = MapMaterialUniforms::zeroed();
    pack_layer_borders(&[], &mut u);
    assert_eq!(u.border_color[0][3], BORDER_COLOR_NONE);
    assert_eq!(u.border_color[1][3], BORDER_COLOR_NONE);
    assert_eq!(u.border_layer, [[0.0; 4]; 2]);
    assert_eq!(u.border_flags, [0.0; 4]);
}

#[test]
fn caustic_extras_pack_authored_fields() {
    let mut u = MapMaterialUniforms::zeroed();
    pack_caustics_ext(0.5, 0.2, [0.25, 0.5, 0.75], &mut u);
    assert_eq!(u.water_caustic_ext, [0.5, 0.2, 0.0, 0.0]);
    assert_eq!(u.water_caustic_tint, [0.25, 0.5, 0.75, 0.0]);
}

#[test]
fn uniform_tail_matches_wgsl_field_order() {
    let tail = [
        "water_caustic_ext: vec4<f32>",
        "water_caustic_tint: vec4<f32>",
        "border_shape: array<vec4<f32>, 2>",
        "border_layer: array<vec4<f32>, 2>",
        "border_color: array<vec4<f32>, 2>",
        "border_flags: vec4<f32>",
    ];
    let mut at = SHADER.find("wet_height_u: vec4<f32>").expect("wet height row");
    for field in tail {
        let pos = SHADER[at..].find(field).unwrap_or_else(|| panic!("missing {field}")) + at;
        at = pos;
    }
    // 8 trailing vec4 rows after `wet_height_v`.
    let rows = std::mem::size_of::<MapMaterialUniforms>() / 16;
    assert_eq!(std::mem::size_of::<MapMaterialUniforms>() % 16, 0);
    assert!(rows > 10);
}

#[test]
fn shader_wires_borders_caustics_and_glass_refraction() {
    for needle in [
        "fn hb_new_border(",
        "fn hb_tint_border(",
        "mat.border_shape[0].x",
        "mat.border_shape[1].x",
        "hb_tint_border(col2, mat.border_color[1]",
        "mat.water_caustic_ext.x",
        "sun_vis > mat.water_caustic_ext.y",
        "mat.water_caustic_tint.rgb",
        "refract(-view_dir, shade_n, g_eta)",
        "textureSampleLevel(opaque_color, samp_clamp, g_uv, 0.0)",
    ] {
        assert!(SHADER.contains(needle), "map_full.wgsl missing `{needle}`");
    }
    // Depth rejection keeps foreground occluders out of the refracted background.
    assert!(SHADER.contains("if (textureSampleLevel(opaque_depth, samp_clamp, g_uv, 0.0).r < in.clip_pos.z)"));
    // Screen-bounds clamp.
    assert!(SHADER.contains("vec2<f32>(0.001), vec2<f32>(0.999));\n            if (textureSampleLevel(opaque_depth"));
    // The unsourced `seam * 0.75` roughness fudge is gone.
    assert!(!SHADER.contains("seam1 * 0.75"));
}
