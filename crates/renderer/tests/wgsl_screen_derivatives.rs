//! Regression guards for WGSL screen-space derivative conventions.
//!
//! WGSL framebuffer Y points down, so `dpdy` walks toward the bottom of the screen. The
//! baseline (WebGL / GLSL `dFdy`) walks up. Formulas ported from GLSL that build normals or
//! tangent frames from `cross(dFdx(p), dFdy(p))` must swap operands or negate `dpdy`.

const SAO: &str = include_str!("../src/shaders/sao.wgsl");
const MAP_FULL: &str = include_str!("../src/shaders/map_full.wgsl");
const ACTOR_PBR: &str = include_str!("../src/shaders/actor_pbr.wgsl");

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// CPU mirror of `sao.wgsl::position_at` for a camera-facing plane at view depth `z`.
fn sao_position_at(coord: [f32; 2], z: f32, half_size: [f32; 2]) -> [f32; 3] {
    let uv = [coord[0] / half_size[0], coord[1] / half_size[1]];
    let ndc = [uv[0] * 2.0 - 1.0, 1.0 - uv[1] * 2.0];
    let ray = [ndc[0] * 0.7, ndc[1] * 0.4];
    [ray[0] * z, ray[1] * z, -z]
}

#[test]
fn sao_normal_faces_camera_with_wgsl_screen_down_dpdy() {
    let size = [640.0, 360.0];
    let z = 300.0;
    let c = sao_position_at([320.5, 180.5], z, size);
    let px = sao_position_at([321.5, 180.5], z, size);
    let py = sao_position_at([320.5, 181.5], z, size); // WGSL dpdy: one pixel DOWN
    let dx = [px[0] - c[0], px[1] - c[1], px[2] - c[2]];
    let dy = [py[0] - c[0], py[1] - c[1], py[2] - c[2]];
    // View space looks down -Z, so a camera-facing normal has +Z.
    assert!(
        cross(dx, dy)[2] < 0.0,
        "cross(dpdx, dpdy) points away from the camera in WGSL"
    );
    assert!(
        cross(dy, dx)[2] > 0.0,
        "cross(dpdy, dpdx) must face the camera"
    );
    assert!(SAO.contains("cross(dpdy(center), dpdx(center))"));
    assert!(!SAO.contains("cross(dpdx(center), dpdy(center))"));
}

#[test]
fn map_face_normal_and_tbn_use_screen_up_convention() {
    assert!(MAP_FULL.contains("cross(dpdy(in.world_pos), dpdx(in.world_pos))"));
    assert!(!MAP_FULL.contains("cross(dpdx(in.world_pos), dpdy(in.world_pos))"));
    // `build_tbn` keeps WGSL `dpdy` (B = screen-up / -V) paired with `decode_hemi_oct_normal`'s
    // `rg.y - rg.x` Y convention so normal-map signs stay synchronized.
    assert!(MAP_FULL.contains("let dp2 = dpdy(world_pos);"));
    assert!(MAP_FULL.contains("let duv2 = dpdy(uv);"));
    assert!(MAP_FULL.contains("rg.y - rg.x"));
}

#[test]
fn actor_cotangent_frame_uses_screen_up_convention() {
    assert!(ACTOR_PBR.contains("let dp_dy = -dpdy(raw_actor_pos);"));
    assert!(ACTOR_PBR.contains("let duv_dy = -dpdy(in.uv);"));
}

/// Cotangent-frame bitangent sign check: for a camera-facing quad with u right / v up
/// (GL convention), `cross(N, T) * sign(det)` equals +dP/dv only when `dpdy` is screen-up.
#[test]
fn cotangent_bitangent_sign_requires_negated_wgsl_dpdy() {
    let n = [0.0, 0.0, 1.0];
    let dp_dx = [1.0f32, 0.0, 0.0];
    let duv_dx = [1.0f32, 0.0];
    // WGSL raw dpdy walks down the screen: position -Y, v decreases.
    let wgsl_dp_dy = [0.0f32, -1.0, 0.0];
    let wgsl_duv_dy = [0.0f32, -1.0];
    let bitangent = |dp_dy: [f32; 3], duv_dy: [f32; 2]| {
        let det = duv_dx[0] * duv_dy[1] - duv_dx[1] * duv_dy[0];
        let hand = det.signum();
        let t = [
            (dp_dx[0] * duv_dy[1] - dp_dy[0] * duv_dx[1]) * hand,
            (dp_dx[1] * duv_dy[1] - dp_dy[1] * duv_dx[1]) * hand,
            (dp_dx[2] * duv_dy[1] - dp_dy[2] * duv_dx[1]) * hand,
        ];
        let b = cross(n, t);
        [b[0] * hand, b[1] * hand, b[2] * hand]
    };
    let raw = bitangent(wgsl_dp_dy, wgsl_duv_dy);
    let fixed = bitangent(
        [-wgsl_dp_dy[0], -wgsl_dp_dy[1], -wgsl_dp_dy[2]],
        [-wgsl_duv_dy[0], -wgsl_duv_dy[1]],
    );
    assert!(raw[1] < 0.0, "raw WGSL dpdy flips the bitangent");
    assert!(fixed[1] > 0.0, "negated dpdy restores the +dP/dv bitangent");
}

#[test]
fn foliage_vertex_paint_stays_raw_and_height_paint_matches_reference() {
    assert!(MAP_FULL.contains("out.vcolor = in.vcolor;"));
    assert!(
        !MAP_FULL.contains("out.vcolor = vec4<f32>(srgb_to_linear(in.vcolor.rgb), in.vcolor.a);")
    );
    // 968dc392 mapSceneShaders.ts: vVertexPaint = colorTint * mix(1, mapColor.rgb, mapColor.a) with the
    // raw normalized `mapColor` attribute (no sRGB decode), gated per layer by vertexColorMode.
    assert!(MAP_FULL.contains(
        "let vpaint = mat.color_tint.rgb * mix(vec3<f32>(1.0), in.vcolor.rgb, in.vcolor.a);"
    ));
    assert!(!MAP_FULL.contains("srgb_to_linear(in.vcolor.rgb), in.vcolor.a)"));
}

#[test]
fn height_blend_tint_mask_and_layer_albedo_match_reference() {
    // 968dc392 tintMaskOf: clamp(((h - 0.5) * contrast + 0.5) * brightness, 0, 1) (multiplier, not offset).
    assert!(MAP_FULL.contains("return clamp(((h - 0.5) * m.x + 0.5) * m.y, 0.0, 1.0);"));
    assert!(!MAP_FULL.contains("* mat.hmeta0.x + 0.5 + mat.hmeta0.y"));
    // layerAlbedo: mix(correct, tinted, tMask) then hue-preserving model tint.
    assert!(MAP_FULL.contains("let albedo = mix(corrected, tinted, t_mask);"));
    assert!(MAP_FULL.contains(
        "return clamp(mix(albedo, hue * level, amount), vec3<f32>(0.0), vec3<f32>(1.0));"
    ));
    assert!(MAP_FULL.contains("correct_rows: array<vec4<f32>, 9>,"));
}
