//! `F_SELF_ILLUM` / `F_DETAIL_TEXTURE` actor wiring: uniform layout, CPU packing parity with
//! the world path, and `actor_pbr.wgsl` shader contracts.

use std::mem::{offset_of, size_of};

use vibe_cs_source_assets::{NativeActorDetailTexture, NativeActorSelfIllum};

use super::surface_features::{
    DETAIL_MODE_MOD2X, apply_surface_features, pack_detail, pack_self_illum, srgb_to_linear,
};
use super::{
    ActorPbrMaterialUniforms, FLAG_HAS_DETAIL, FLAG_HAS_RIM_MASK, FLAG_HAS_SELF_ILLUM,
    FLAG_IS_HAIR, FLAG_TWO_SIDED,
};

const ACTOR_PBR: &str = include_str!("../shaders/actor_pbr.wgsl");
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

/// Scalars from `stattrak_module_display.vmat`; the tint is synthetic to exercise sRGB decode.
fn stattrak_illum() -> NativeActorSelfIllum {
    NativeActorSelfIllum {
        mask: Some(3),
        tint: [1.0, 0.5, 0.0],
        brightness: 1.2,
        scale: 1.0,
        albedo_factor: 1.0,
        scroll_speed: [0.3, 0.3],
    }
}

/// `weapons/keychains/drboom/materials/kc_db_8ball.vmat` values.
fn eight_ball_detail(rotation: f32) -> NativeActorDetailTexture {
    NativeActorDetailTexture {
        mode: DETAIL_MODE_MOD2X,
        texture: Some(4),
        blend_factor: 1.0,
        scale: [2.0, 2.0],
        offset: [-0.676, -0.777],
        rotation,
        mask_by_tint_mask: true,
    }
}

fn eval(rows: ([f32; 4], [f32; 4]), uv: [f32; 2]) -> [f32; 2] {
    let (u, v) = rows;
    [
        u[0] * uv[0] + u[1] * uv[1] + u[2],
        v[0] * uv[0] + v[1] * uv[1] + v[2],
    ]
}

#[test]
fn material_uniform_layout_appends_surface_feature_lanes() {
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, sticker_extra), 624);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, self_illum_tint), 752);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, self_illum_params), 768);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, detail_u), 784);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, detail_v), 800);
    assert_eq!(size_of::<ActorPbrMaterialUniforms>(), 816);
    let order = [
        "sticker_extra: array<vec4<f32>, 8>,",
        "self_illum_tint: vec4<f32>,",
        "self_illum_params: vec4<f32>,",
        "detail_u: vec4<f32>,",
        "detail_v: vec4<f32>,",
    ];
    let block = section(ACTOR_PBR, "struct ActorPbrMaterialUniforms {", "};");
    let pos: Vec<usize> = order.iter().map(|f| block.find(f).expect(f)).collect();
    assert!(
        pos.windows(2).all(|w| w[0] < w[1]),
        "WGSL field order {pos:?}"
    );
}

#[test]
fn feature_flags_are_distinct_and_mirrored_in_wgsl() {
    assert_eq!(FLAG_HAS_SELF_ILLUM, FLAG_IS_HAIR << 1);
    assert_eq!(FLAG_HAS_DETAIL, FLAG_IS_HAIR << 2);
    assert_eq!(FLAG_HAS_RIM_MASK, FLAG_IS_HAIR << 3);
    assert_eq!(FLAG_TWO_SIDED, FLAG_IS_HAIR << 4);
    assert!(ACTOR_PBR.contains(&format!("const FLAG_TWO_SIDED: u32 = {FLAG_TWO_SIDED}u;")));
    assert!(ACTOR_PBR.contains(&format!(
        "const FLAG_HAS_SELF_ILLUM: u32 = {FLAG_HAS_SELF_ILLUM}u;"
    )));
    assert!(ACTOR_PBR.contains(&format!("const FLAG_HAS_DETAIL: u32 = {FLAG_HAS_DETAIL}u;")));
    assert!(ACTOR_PBR.contains(&format!(
        "const FLAG_HAS_RIM_MASK: u32 = {FLAG_HAS_RIM_MASK}u;"
    )));
    assert!(ACTOR_PBR.contains("@group(2) @binding(18) var tex_self_illum: texture_2d<f32>;"));
    assert!(ACTOR_PBR.contains("@group(2) @binding(19) var tex_detail: texture_2d<f32>;"));
}

#[test]
fn materials_without_features_keep_zero_lanes_and_flags() {
    let mut u = ActorPbrMaterialUniforms::default();
    let mut flags = 0;
    apply_surface_features(&mut u, &mut flags, None, None, false);
    assert_eq!(flags, 0);
    assert_eq!(
        [
            u.self_illum_tint,
            u.self_illum_params,
            u.detail_u,
            u.detail_v
        ],
        [[0.0; 4]; 4]
    );
}

#[test]
fn self_illum_packs_linear_tint_and_world_lanes() {
    let (tint, params) = pack_self_illum(&stattrak_illum());
    assert_eq!(tint[0], 1.0);
    assert!((tint[1] - srgb_to_linear(0.5)).abs() < 1e-6 && (tint[1] - 0.214_041).abs() < 1e-5);
    assert_eq!(tint[2], 0.0);
    assert!(
        (tint[3] - 1.2).abs() < 1e-6,
        "brightness stays in stops for exp2()"
    );
    assert_eq!(params, [1.0, 1.0, 0.3, 0.3]);
    let mut u = ActorPbrMaterialUniforms::default();
    let mut flags = 0;
    apply_surface_features(&mut u, &mut flags, Some(&stattrak_illum()), None, false);
    assert_eq!(flags, FLAG_HAS_SELF_ILLUM);
    assert_eq!(u.self_illum_tint, tint);
}

#[test]
fn detail_affine_matches_world_detail_transform() {
    let eight_ball = pack_detail(&eight_ball_detail(0.0));
    assert_eq!(eight_ball.0, [2.0, 0.0, -0.676, 0.0]);
    assert_eq!(eight_ball.1, [0.0, 2.0, -0.777, 1.0]);
    let uv = eval(eight_ball, [0.5, 0.25]);
    assert!(
        (uv[0] - 0.324).abs() < 1e-6 && (uv[1] + 0.277).abs() < 1e-6,
        "{uv:?}"
    );
    // 90 degrees: u' = -sy * v + ox, v' = sx * u + oy (exact quarter turn, no round-off).
    let quarter = pack_detail(&eight_ball_detail(90.0));
    assert_eq!(quarter.0, [0.0, -2.0, -0.676, 0.0]);
    assert_eq!(quarter.1, [2.0, 0.0, -0.777, 1.0]);
    assert_eq!(pack_detail(&eight_ball_detail(-270.0)), quarter);
}

#[test]
fn detail_flag_requires_mod2x_and_a_resolved_texture() {
    let mut u = ActorPbrMaterialUniforms::default();
    let mut flags = 0;
    apply_surface_features(
        &mut u,
        &mut flags,
        None,
        Some(&eight_ball_detail(0.0)),
        false,
    );
    assert_eq!(flags, 0, "no g_tDetail -> no detail branch");
    let overlay = NativeActorDetailTexture {
        mode: 2,
        ..eight_ball_detail(0.0)
    };
    apply_surface_features(&mut u, &mut flags, None, Some(&overlay), true);
    assert_eq!(flags, 0, "only the shipped Mod2X combo is wired");
    apply_surface_features(
        &mut u,
        &mut flags,
        None,
        Some(&eight_ball_detail(0.0)),
        true,
    );
    assert_eq!(flags, FLAG_HAS_DETAIL);
    assert_eq!(u.detail_v[3], 1.0, "g_fDetailBlendFactor lane");
}

#[test]
fn self_illum_shader_matches_world_formula_and_precedes_fog() {
    let actor = section(ACTOR_PBR, "fn actor_self_illum(", "\n}\n");
    let world = section(MAP_FULL, "if (has_self_illum) {", "\n    }\n");
    for term in [
        "let si_gain = mat.self_illum_params.y * exp2(mat.self_illum_tint.w);",
        "let si = si_mask * mat.self_illum_tint.rgb * si_gain;",
        "mix(si, si * albedo, vec3<f32>(mat.self_illum_params.x));",
    ] {
        // Official csgo_complex S_SELF_ILLUM=1: the albedo factor is not saturated.
        assert!(
            !actor.contains("clamp(mat.self_illum_params.x"),
            "actor clamps albedo factor"
        );
        assert!(
            !world.contains("clamp(mat.self_illum_params.x"),
            "world clamps albedo factor"
        );
        assert!(actor.contains(term), "actor missing `{term}`");
        assert!(world.contains(term), "world missing `{term}`");
    }
    assert!(
        !actor.contains("eye_pos.w"),
        "actor eye_pos.w is is_viewmodel, not a clock"
    );
    let tail = section(
        ACTOR_PBR,
        "var outgoing = indirect",
        "return vec4<f32>(max(outgoing",
    );
    let emit = tail
        .find("actor_self_illum(albedo, in.uv)")
        .expect("lit emission");
    let fog = tail.find("apply_actor_map_fog").expect("fog");
    assert!(emit < fog, "self-illum must be added before fog");
    let unlit = section(
        ACTOR_PBR,
        "if ((flags & FLAG_IS_UNLIT) != 0u) {",
        "return vec4",
    );
    assert!(
        unlit.contains("actor_self_illum(albedo, in.uv)"),
        "unlit materials keep emission"
    );
}

#[test]
fn detail_shader_uses_world_mod2x_blend_before_lighting() {
    let actor = section(ACTOR_PBR, "fn actor_detail_mod2x(", "\n}\n");
    assert!(actor.contains("dot(mat.detail_u.xyz, uvw), dot(mat.detail_v.xyz, uvw)"));
    assert!(actor.contains(
        "mix(albedo, albedo * d_raw * DETAIL_MOD2X_SCALE, clamp(mat.detail_v.w, 0.0, 1.0))"
    ));
    let world = section(MAP_FULL, "if (has_detail) {", "// 4. Tint mask");
    assert!(
        world.contains("albedo * d_raw * 1.9922"),
        "world Mod2X gain changed"
    );
    assert!(ACTOR_PBR.contains("const DETAIL_MOD2X_SCALE: f32 = 1.9922;"));
    let frag = section(
        ACTOR_PBR,
        "var albedo = base_tex.rgb",
        "// World-aligned geometric normal",
    );
    let detail = frag
        .find("actor_detail_mod2x(albedo, in.uv)")
        .expect("detail call");
    let unlit = frag.find("FLAG_IS_UNLIT").expect("unlit early-out");
    assert!(
        detail < unlit,
        "detail modulates albedo before lighting and the unlit return"
    );
}
