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
    assert_eq!(resolved, authored.to_vec(), "UV derivation must not overwrite authored tangents");
    // A vertex without an authored tangent (zero) is the only one filled from UVs.
    let mixed = [[0.0, 1.0, 0.0, -1.0], [0.0; 4], [0.0, 1.0, 0.0, -1.0]];
    let resolved = resolve_vertex_tangents(&positions, &normals, &uvs, &indices, &mixed);
    assert_eq!(resolved[0], mixed[0]);
    assert_eq!(resolved[2], mixed[2]);
    assert_eq!(resolved[1], [1.0, 0.0, 0.0, 1.0]);
    // No authored stream at all: plain UV derivation.
    let derived = resolve_vertex_tangents(&positions, &normals, &uvs, &indices, &[]);
    assert_eq!(derived, compute_vertex_tangents(&positions, &normals, &uvs, &indices));
}

#[test]
fn map_full_authored_tangent_takes_priority_over_cotangent_frame() {
    let tbn = section(MAP_FULL, "fn build_tbn(", "fn remap_environment_ao(");
    let authored = tbn.find("if (dot(tangent.xyz, tangent.xyz) > 0.01)").expect("authored branch");
    let cotangent = tbn.find("let dp1 = dpdx(world_pos);").expect("cotangent fallback");
    assert!(authored < cotangent, "cotangent frame must only be the fallback");
    assert!(tbn.contains("let authored_t = tangent.xyz - base_n * dot(tangent.xyz, base_n);"));
    assert!(tbn.contains("let ab = cross(base_n, at) * select(1.0, -1.0, tangent.w < 0.0);"));
    assert!(MAP_FULL.contains("@location(9) tangent: vec4<f32>,"));
    assert!(MAP_FULL.contains("out.tangent = vec4<f32>(model_basis * in.tangent.xyz,"));
    // Every TBN in the fragment stage is fed the authored tangent.
    let calls = MAP_FULL.matches("build_tbn(").count() - 1;
    let fed = MAP_FULL.matches("authored_tangent)").count() + MAP_FULL.matches(", tangent);").count();
    assert!(fed >= calls, "{fed} of {calls} build_tbn calls carry the authored tangent");
}

const ACTOR_PBR: &str = include_str!("../shaders/actor_pbr.wgsl");
const MAP_FULL: &str = include_str!("../shaders/map_full.wgsl");

fn section<'a>(src: &'a str, start: &str, end: &str) -> &'a str {
    let s = src.find(start).unwrap_or_else(|| panic!("missing `{start}`"));
    let e = s + src[s..].find(end).unwrap_or_else(|| panic!("missing `{end}`"));
    &src[s..e]
}

#[test]
fn authored_vertex_tangent_takes_priority_over_cotangent_frame() {
    let frame = section(ACTOR_PBR, "let authored_t =", "let world_pos =");
    let authored = frame.find("if (has_authored_tangent)").expect("authored branch");
    let cotangent = frame.find("let cot_det").expect("cotangent fallback");
    assert!(authored < cotangent, "cotangent frame must only be the fallback");
    assert!(frame.contains("dot(in.world_tangent.xyz, in.world_tangent.xyz) > 0.01"));
    assert!(frame.contains("frame_t = normalize(authored_proj);"));
    assert!(frame.contains("authored_t - geom_n * dot(authored_t, geom_n)"));
    assert!(frame.contains("frame_b = cross(geom_n, frame_t) * tangent_sign;"));
    // The vertex stage must not invent a tangent for vertices that have none.
    let vs = section(ACTOR_PBR, "fn vs_main(", "fn vs_depth_only(");
    assert!(vs.contains("let wt = (skin * vec4<f32>(in.tangent.xyz, 0.0)).xyz;"));
    assert!(!vs.contains("in.tangent.xyz, 0.0)).xyz + vec3"));
    // Normal mapping uses the shared frame only.
    let fs = section(ACTOR_PBR, "fn fs_main(", "let world_pos =");
    assert!(fs.contains("shade_n = normalize(frame_t * ts_n.x + frame_b * ts_n.y + geom_n * ts_n.z);"));
}

#[test]
fn local_light_representative_point_specular_matches_map_full() {
    let actor = section(ACTOR_PBR, "fn eval_actor_local_lights(", "fn actor_fog_height_amount(");
    let map = section(MAP_FULL, "fn eval_baked_local_lights(", "return LocalLightsOut(");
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
        assert!(map.contains(needle), "map_full reference changed: {needle}");
        assert!(actor.contains(needle), "actor_pbr lacks: {needle}");
    }
    assert!(actor.contains("rad * spec_ndotl * fres * (k * k * smith * spec_norm)"));
}

#[test]
fn degenerate_uvs_yield_no_authored_tangent() {
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let normals = [[0.0, 0.0, 1.0]; 3];
    let indices = [0, 1, 2];
    let mapped = compute_vertex_tangents(&positions, &normals, &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]], &indices);
    for t in &mapped {
        let len2 = t[0] * t[0] + t[1] * t[1] + t[2] * t[2];
        assert!((len2 - 1.0).abs() < 1e-4, "unit authored tangent {t:?}");
        assert_eq!(t[3], 1.0);
    }
    let collapsed = compute_vertex_tangents(&positions, &normals, &[[0.5, 0.5]; 3], &indices);
    assert!(collapsed.iter().all(|t| t[..3] == [0.0, 0.0, 0.0]), "{collapsed:?}");
}

#[test]
fn actor_pbr_wgsl_parses_and_validates_with_naga() {
    use wgpu::naga;
    let src = format!("{ACTOR_PBR}\n{}", crate::shadows_gpu::SHADOW_SAMPLE_WGSL);
    let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
}

#[test]
fn sun_visibility_and_cloth_lobe_match_official_csgo_character_ps() {
    // Wave 9C-1: csgo_character/csgo_weapon PS (VRF-decompiled) use Schlick-Smith k = (r+1)^2/8.
    let vis = section(ACTOR_PBR, "fn ggx_visibility(", "fn direct_cloth_lobe(");
    assert!(vis.contains("(roughness + 1.0) * (roughness + 1.0) * 0.125"));
    assert!(vis.contains("mix(ndotl, 1.0, k) * mix(ndotv, 1.0, k)"));
    // g_bClothShading lobe: no V_Neubelt clamp, official 0.124999918 scale and NdotV + 0.001 bias.
    let cloth = section(ACTOR_PBR, "fn direct_cloth_lobe(", "fn sticker_fit(");
    assert!(cloth.contains("0.124999918 * ndotl"));
    assert!(cloth.contains("ndotv + 0.001"));
    assert!(!cloth.contains("0.00001532"));
    assert!(ACTOR_PBR.contains("dot(roughness_axes, vec2<f32>(0.5))"));
}

#[test]
fn skin_sss_matches_official_csgo_character_sss_combo() {
    // w9c1_csgo_character_sss_vrf.vfx:900-913: soft normal is the normal-map normal, falloff U uses it,
    // and g_vNormalSoftness never softens probe irradiance.
    assert!(ACTOR_PBR.contains("let sss_n = shade_n;"));
    assert!(ACTOR_PBR.contains("let soft_nol = dot(sss_n, sun_dir);"));
    assert!(!ACTOR_PBR.contains("mix(shade_n, geom_n"));
    assert!(!ACTOR_PBR.contains("let soft = mat.skin_params.xyz * skin_mask;"));
    assert!(ACTOR_PBR.contains("falloff * 0.5 - vec3<f32>(0.25)"));
}
