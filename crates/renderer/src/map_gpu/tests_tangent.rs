//! Authored world tangents: Source Z-up to renderer Y-up handedness, `Snorm8x4` packing in
//! `MapVertex`, and `map_full.wgsl` validation with the tangent attribute.

use glam::{Mat3, Vec3};
use vibe_cs_source_assets::NativeBatch;

use super::vertices::{pack_batch_vertices, pack_tangent};
use crate::camera::{source_dir_to_world, source_to_world};
use crate::pipelines::MapVertex;

/// `source_to_world` as a matrix: `(x, y, z) -> (x, z, -y)`.
fn source_to_world_basis() -> Mat3 {
    Mat3::from_cols(
        source_to_world([1.0, 0.0, 0.0]),
        source_to_world([0.0, 1.0, 0.0]),
        source_to_world([0.0, 0.0, 1.0]),
    )
}

#[test]
fn z_up_to_y_up_is_a_proper_rotation_so_the_bitangent_sign_is_kept() {
    let basis = source_to_world_basis();
    assert!(
        (basis.determinant() - 1.0).abs() < 1e-6,
        "det {}",
        basis.determinant()
    );
    // R(N x T) == RN x RT for a proper rotation, so B = cross(N, T) * w needs no sign change.
    let n = Vec3::new(0.3, -0.5, 0.8).normalize();
    let t = n.cross(Vec3::new(0.2, 0.9, 0.1)).normalize();
    for w in [1.0_f32, -1.0] {
        let source_b = n.cross(t) * w;
        let world_b = (basis * n).cross(basis * t) * w;
        assert!((basis * source_b - world_b).length() < 1e-5, "w = {w}");
    }
}

/// Line-for-line CPU twin of the `map_full.wgsl::build_tbn` screen-derivative fallback bitangent.
fn derivative_fallback_bitangent(
    n: Vec3,
    dp1: Vec3,
    dp2: Vec3,
    duv1: [f32; 2],
    duv2: [f32; 2],
) -> Vec3 {
    let det = duv1[0] * duv2[1] - duv1[1] * duv2[0];
    let handedness = if det < 0.0 { -1.0 } else { 1.0 };
    let raw_t = (dp1 * duv2[1] - dp2 * duv1[1]) * handedness;
    let t = (raw_t - n * raw_t.dot(n)).normalize();
    n.cross(t) * handedness
}

#[test]
fn authored_bitangent_is_plus_dp_dv_and_the_derivative_fallback_mirrors_it() {
    // Source-space wall facing -Y with u along +X and v growing down (-Z), as authored.
    let (p0, p1, p2) = (
        Vec3::ZERO,
        Vec3::new(10.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -10.0),
    );
    let (uv1, uv2) = ([1.0_f32, 0.0], [0.0_f32, 1.0]);
    let (e1, e2) = (p1 - p0, p2 - p0);
    let r = 1.0 / (uv1[0] * uv2[1] - uv1[1] * uv2[0]);
    let dp_du = (e1 * uv2[1] - e2 * uv1[1]) * r;
    let dp_dv = (e2 * uv1[0] - e1 * uv2[0]) * r;
    let n = Vec3::new(0.0, -1.0, 0.0);
    // MikkTSpace / ModelDoc sign: `w` makes `cross(N, T) * w` point along +dP/dv.
    let w = n.cross(dp_du).dot(dp_dv).signum();
    assert_eq!(w, -1.0, "this UV layout is left-handed against N");

    let basis = source_to_world_basis();
    let (wn, wt, wdv) = (
        basis * n,
        (basis * dp_du).normalize(),
        (basis * dp_dv).normalize(),
    );
    let authored_b = wn.cross(wt) * w;
    assert!(
        (authored_b - wdv).length() < 1e-5,
        "authored B {authored_b} != +dP/dv {wdv}"
    );

    // Camera on +Z (world) facing the wall: wgpu `dpdx` = +X, `dpdy` grows downward = -Y.
    assert!((wn - Vec3::Z).length() < 1e-6);
    let (dp1, dp2) = (Vec3::X, Vec3::NEG_Y);
    let duv = |dp: Vec3| [dp.dot(wt) / 10.0, dp.dot(wdv) / 10.0];
    let fallback_b = derivative_fallback_bitangent(wn, dp1, dp2, duv(dp1), duv(dp2));
    assert!(
        (fallback_b + wdv).length() < 1e-5,
        "fallback B {fallback_b} != -dP/dv {}",
        -wdv
    );
}

#[test]
fn tangent_packs_to_snorm8x4_in_renderer_space_and_round_trips() {
    // Source +Y maps to renderer -Z; the negative bitangent sign survives untouched.
    assert_eq!(pack_tangent([0.0, 1.0, 0.0, -1.0]), [0, 0, -127, -127]);
    assert_eq!(pack_tangent([1.0, 0.0, 0.0, 1.0]), [127, 0, 0, 127]);
    assert_eq!(
        pack_tangent([0.0, 0.0, 0.0, 1.0]),
        [0; 4],
        "absent tangent stays zero"
    );
    let source = [0.48, -0.6, 0.64, -1.0];
    let packed = pack_tangent(source);
    let unpack = |value: i8| (f32::from(value) / f32::from(i8::MAX)).max(-1.0);
    let decoded = Vec3::new(unpack(packed[0]), unpack(packed[1]), unpack(packed[2]));
    let expected = source_dir_to_world([source[0], source[1], source[2]]);
    assert!(
        (decoded - expected).length() < 1.0 / 127.0 * 2.0,
        "{decoded} vs {expected}"
    );
    assert!(unpack(packed[3]) < 0.0);
}

#[test]
fn map_vertex_keeps_a_compact_aligned_stride_with_the_tangent_last() {
    assert_eq!(std::mem::size_of::<MapVertex>(), 68);
    assert_eq!(std::mem::size_of::<MapVertex>() % 4, 0);
    let last = MapVertex::LAYOUT.attributes.last().expect("attributes");
    assert_eq!(last.shader_location, 9);
    assert_eq!(last.format, wgpu::VertexFormat::Snorm8x4);
    assert_eq!(last.offset, 64);
}

#[test]
fn batch_tangents_are_packed_per_vertex_and_missing_ones_stay_zero() {
    let batch = NativeBatch {
        material: 0,
        overlay: false,
        order: 0,
        distance_fade: None,
        positions: vec![[0.0; 3]; 2],
        normals: vec![[0.0, 0.0, 1.0]; 2],
        tangents: vec![[1.0, 0.0, 0.0, -1.0], [0.0; 4]],
        uvs: Vec::new(),
        uvs2: Vec::new(),
        lightmap_uvs: Vec::new(),
        tints: Vec::new(),
        vlight: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
        sections: Vec::new(),
        visibility_runs: Vec::new(),
        has_lightmap: false,
        has_vertex_light: false,
    };
    let (verts, _, _) = pack_batch_vertices(&batch);
    assert_eq!(verts[0].tangent, [127, 0, 0, -127]);
    assert_eq!(verts[1].tangent, [0; 4]);
    let untangented = NativeBatch {
        tangents: Vec::new(),
        ..batch
    };
    assert!(
        pack_batch_vertices(&untangented)
            .0
            .iter()
            .all(|v| v.tangent == [0; 4])
    );
}

#[test]
fn map_full_wgsl_with_tangent_attribute_validates_with_naga() {
    use wgpu::naga;
    let src = format!(
        "{}\n{}",
        include_str!("../shaders/map_full.wgsl"),
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL
    );
    let module =
        naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
}
