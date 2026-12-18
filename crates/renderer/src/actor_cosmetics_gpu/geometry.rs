//! Mesh vertex normal welding, tangent generation, eye-rig detection, and matrix helpers.

use std::collections::HashMap;

use glam::{Mat4, Vec3, Vec4};
use vibe_cs_source_assets::NativeActorMaterial;

use super::EyeRigIndices;
pub(super) fn detect_eye_rig(
    bone_names: &[String],
    inverse_binds: &[Mat4],
    materials: &[NativeActorMaterial],
) -> Option<EyeRigIndices> {
    if !materials.iter().any(|m| m.eyeballs.is_some()) {
        return None;
    }
    let left_bone = bone_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("eyeball_l"))?;
    let right_bone = bone_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("eyeball_r"))?;
    let target_bone = bone_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("eye_target"));
    let left_bind = inverse_binds.get(left_bone).copied()?.inverse();
    let right_bind = inverse_binds.get(right_bone).copied()?.inverse();
    Some(EyeRigIndices {
        left_bone,
        right_bone,
        target_bone,
        left_bind,
        right_bind,
    })
}

pub(super) fn compute_welded_smooth_normals(
    positions: &[[f32; 3]],
    indices: &[u32],
) -> Vec<[f32; 3]> {
    let mut places: HashMap<[u32; 3], usize> = HashMap::with_capacity(positions.len());
    let mut welded = Vec::with_capacity(positions.len());
    let mut vertex_to_welded = Vec::with_capacity(positions.len());
    for &pos in positions {
        let key = pos.map(f32::to_bits);
        let idx = *places.entry(key).or_insert_with(|| {
            let id = welded.len();
            welded.push(Vec3::from_array(pos));
            id
        });
        vertex_to_welded.push(idx);
    }
    let mut accum = vec![Vec3::ZERO; welded.len()];
    for tri in indices.as_chunks::<3>().0 {
        let (Some(&wa), Some(&wb), Some(&wc)) = (
            vertex_to_welded.get(tri[0] as usize),
            vertex_to_welded.get(tri[1] as usize),
            vertex_to_welded.get(tri[2] as usize),
        ) else {
            continue;
        };
        let n = (welded[wb] - welded[wa]).cross(welded[wc] - welded[wa]);
        accum[wa] += n;
        accum[wb] += n;
        accum[wc] += n;
    }
    let unit: Vec<[f32; 3]> = accum
        .into_iter()
        .map(|n| {
            let len = n.length();
            if len > 1e-6 {
                (n / len).to_array()
            } else {
                [0.0, 0.0, 1.0]
            }
        })
        .collect();
    vertex_to_welded.into_iter().map(|i| unit[i]).collect()
}

pub(super) fn compute_vertex_tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    let n = positions.len();
    let mut tan1 = vec![Vec3::ZERO; n];
    let mut tan2 = vec![Vec3::ZERO; n];

    for tri in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= n || i1 >= n || i2 >= n {
            continue;
        }
        let p0 = Vec3::from_array(positions[i0]);
        let p1 = Vec3::from_array(positions[i1]);
        let p2 = Vec3::from_array(positions[i2]);
        let uv0 = uvs.get(i0).copied().unwrap_or([0.0, 0.0]);
        let uv1 = uvs.get(i1).copied().unwrap_or([0.0, 0.0]);
        let uv2 = uvs.get(i2).copied().unwrap_or([0.0, 0.0]);

        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let du1 = uv1[0] - uv0[0];
        let dv1 = uv1[1] - uv0[1];
        let du2 = uv2[0] - uv0[0];
        let dv2 = uv2[1] - uv0[1];
        let det = du1 * dv2 - du2 * dv1;
        if det.abs() < 1e-8 {
            continue;
        }
        let r = 1.0 / det;
        let sdir = (e1 * dv2 - e2 * dv1) * r;
        let tdir = (e2 * du1 - e1 * du2) * r;
        for idx in [i0, i1, i2] {
            tan1[idx] += sdir;
            tan2[idx] += tdir;
        }
    }

    (0..n)
        .map(|i| {
            let norm = Vec3::from_array(normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]))
                .normalize_or_zero();
            let t = tan1[i] - norm * norm.dot(tan1[i]);
            let len = t.length();
            if len > 1e-6 {
                let tu = t / len;
                let hand = if norm.cross(tu).dot(tan2[i]) < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                [tu.x, tu.y, tu.z, hand]
            } else {
                // No UV-derived tangent: a zero tangent tells `actor_pbr.wgsl` to fall back to
                // its screen-space cotangent frame instead of an arbitrary axis.
                [0.0, 0.0, 0.0, 1.0]
            }
        })
        .collect()
}

/// Per-vertex tangents for the actor vertex buffer. The authored tangent (model space like the
/// normals, bitangent sign in `w`) wins wherever it is present and non-zero; UV derivation
/// only fills vertices without one. No space conversion: `actor_pbr.wgsl` skins the tangent
/// with the same matrix as the normal.
pub(super) fn resolve_vertex_tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
    authored: &[[f32; 4]],
) -> Vec<[f32; 4]> {
    let present =
        |tangent: &[f32; 4]| Vec3::new(tangent[0], tangent[1], tangent[2]).length_squared() > 0.0;
    if authored.len() == positions.len() && authored.iter().all(present) {
        return authored.to_vec();
    }
    compute_vertex_tangents(positions, normals, uvs, indices)
        .into_iter()
        .enumerate()
        .map(|(vertex, derived)| {
            authored
                .get(vertex)
                .copied()
                .filter(present)
                .unwrap_or(derived)
        })
        .collect()
}

pub(super) fn rows3x4_to_mat4(rows: [[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(rows[0][0], rows[1][0], rows[2][0], 0.0),
        Vec4::new(rows[0][1], rows[1][1], rows[2][1], 0.0),
        Vec4::new(rows[0][2], rows[1][2], rows[2][2], 0.0),
        Vec4::new(rows[0][3], rows[1][3], rows[2][3], 1.0),
    )
}
