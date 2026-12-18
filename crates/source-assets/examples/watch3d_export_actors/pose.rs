//! Pure Source-2 skeleton evaluation, linear-blend skinning, and weapon mounting.

use vibe_cs_source_assets::{
    NativeAnimationKit, NativeBoneTransform, NativeKitSkeleton, NativeMotion, NativePoseClass,
    NativeSkinnedModel,
};

/// Column-major 4x4 affine matrix (`m[col][row]`).
pub(super) type Mat4 = [[f32; 4]; 4];

pub(super) const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

pub(super) fn rows3x4_to_mat4(rows: [[f32; 4]; 3]) -> Mat4 {
    [
        [rows[0][0], rows[1][0], rows[2][0], 0.0],
        [rows[0][1], rows[1][1], rows[2][1], 0.0],
        [rows[0][2], rows[1][2], rows[2][2], 0.0],
        [rows[0][3], rows[1][3], rows[2][3], 1.0],
    ]
}

pub(super) fn motion_to_mat4(transform: NativeBoneTransform) -> Mat4 {
    let [qx, qy, qz, qw] = transform.rotation;
    let len = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
    let (x, y, z, w) = if len > 1e-6 {
        (qx / len, qy / len, qz / len, qw / len)
    } else {
        (0.0, 0.0, 0.0, 1.0)
    };
    let scale = transform.scale;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;

    [
        [
            (1.0 - 2.0 * (yy + zz)) * scale,
            (2.0 * (xy + wz)) * scale,
            (2.0 * (xz - wy)) * scale,
            0.0,
        ],
        [
            (2.0 * (xy - wz)) * scale,
            (1.0 - 2.0 * (xx + zz)) * scale,
            (2.0 * (yz + wx)) * scale,
            0.0,
        ],
        [
            (2.0 * (xz + wy)) * scale,
            (2.0 * (yz - wx)) * scale,
            (1.0 - 2.0 * (xx + yy)) * scale,
            0.0,
        ],
        [
            transform.translation[0],
            transform.translation[1],
            transform.translation[2],
            1.0,
        ],
    ]
}

pub(super) fn mul_mat4(a: Mat4, b: Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = a[0][row] * b[col][0]
                + a[1][row] * b[col][1]
                + a[2][row] * b[col][2]
                + a[3][row] * b[col][3];
        }
    }
    out
}

pub(super) fn transform_point(m: Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

pub(super) fn transform_normal(mat: Mat4, normal: [f32; 3]) -> [f32; 3] {
    let x = mat[0][0] * normal[0] + mat[1][0] * normal[1] + mat[2][0] * normal[2];
    let y = mat[0][1] * normal[0] + mat[1][1] * normal[1] + mat[2][1] * normal[2];
    let z = mat[0][2] * normal[0] + mat[1][2] * normal[1] + mat[2][2] * normal[2];
    let len = (x * x + y * y + z * z).sqrt();
    if len > 1e-6 && len.is_finite() {
        [x / len, y / len, z / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

pub(super) fn translation(m: Mat4) -> [f32; 3] {
    [m[3][0], m[3][1], m[3][2]]
}

/// Composes parent-local bone transforms into world-space matrices.
pub(super) fn compose_world(parents: &[Option<usize>], local: &[NativeBoneTransform]) -> Vec<Mat4> {
    let mut world = vec![IDENTITY; parents.len()];
    for i in 0..parents.len() {
        let m = local.get(i).copied().map_or(IDENTITY, motion_to_mat4);
        world[i] = match parents[i] {
            Some(p) if p < i => mul_mat4(world[p], m),
            _ => m,
        };
    }
    world
}

/// Evaluates frame 0 of the idle clip for `class` on `kit.world_skeleton()`.
pub(super) fn idle_world_bones(
    kit: &NativeAnimationKit,
    class: NativePoseClass,
) -> Option<(&NativeKitSkeleton, Vec<Mat4>)> {
    let skel = kit.world_skeleton()?;
    let frame = kit
        .class_clip(class, NativeMotion::Idle, None)
        .and_then(|clip| clip.frames.first())
        .map_or(skel.bind.as_slice(), Vec::as_slice);
    Some((skel, compose_world(&skel.parents, frame)))
}

/// Baked static positions, normals, and hand attachment in Source 2 space (+X forward, +Z up).
pub(super) struct BakedGeometry {
    pub(super) positions: Vec<[f32; 3]>,
    pub(super) normals: Vec<[f32; 3]>,
    pub(super) hand: [f32; 3],
}

/// Skins an agent model into `idle_rifle` pose, grounds its feet at `z = 0`, and
/// extracts the `wpn` attachment point.
pub(super) fn bake_agent(model: &NativeSkinnedModel, kit: &NativeAnimationKit) -> BakedGeometry {
    let Some((skel, world_bones)) = idle_world_bones(kit, NativePoseClass::Rifle) else {
        return BakedGeometry {
            positions: model.positions.clone(),
            normals: model.normals.clone(),
            hand: [12.0, -5.0, 51.0],
        };
    };

    let bone_count = model.bones.len();
    let mut model_world = vec![IDENTITY; bone_count];
    for i in 0..bone_count {
        if let Some(skel_idx) = skel.bone(&model.bones[i].name)
            && let Some(&sw) = world_bones.get(skel_idx)
        {
            model_world[i] = sw;
        } else {
            let local = motion_to_mat4(model.bones[i].bind);
            model_world[i] = match model.bones[i].parent {
                Some(p) if p < i => mul_mat4(model_world[p], local),
                _ => local,
            };
        }
    }

    let palette: Vec<Mat4> = model_world
        .iter()
        .enumerate()
        .map(|(i, &mw)| {
            let inv = model
                .inverse_binds
                .get(i)
                .copied()
                .map_or(IDENTITY, rows3x4_to_mat4);
            mul_mat4(mw, inv)
        })
        .collect();

    let mut positions = Vec::with_capacity(model.positions.len());
    let mut normals = Vec::with_capacity(model.normals.len());
    let mut min_z = f32::INFINITY;

    for i in 0..model.positions.len() {
        let p = model.positions[i];
        let n = model.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
        let (sp, sn) = if let (Some(&j), Some(&w)) = (model.joints.get(i), model.weights.get(i)) {
            let sum: f32 = w.iter().map(|&b| f32::from(b)).sum();
            if sum > 0.0 && !palette.is_empty() {
                let mut blended = [[0.0_f32; 4]; 4];
                for lane in 0..4 {
                    let weight = f32::from(w[lane]) / sum;
                    if weight == 0.0 {
                        continue;
                    }
                    let mat = palette
                        .get(usize::from(j[lane]))
                        .copied()
                        .unwrap_or(IDENTITY);
                    for col in 0..4 {
                        for row in 0..4 {
                            blended[col][row] += mat[col][row] * weight;
                        }
                    }
                }
                (transform_point(blended, p), transform_normal(blended, n))
            } else {
                (p, n)
            }
        } else {
            (p, n)
        };
        if sp[2].is_finite() {
            min_z = min_z.min(sp[2]);
        }
        positions.push(sp);
        normals.push(sn);
    }

    let z_shift = if min_z.is_finite() { min_z } else { 0.0 };
    for p in &mut positions {
        p[2] -= z_shift;
    }

    let hand_raw = skel
        .bone("wpn")
        .or_else(|| skel.bone("weapon_hand_r"))
        .and_then(|idx| world_bones.get(idx).copied())
        .map_or([12.0, -5.0, 51.0 + z_shift], translation);
    let hand = [hand_raw[0], hand_raw[1], hand_raw[2] - z_shift];

    BakedGeometry {
        positions,
        normals,
        hand,
    }
}

/// Transforms a third-person weapon into held Source 2 pose (+X forward, +Z up)
/// using the same `mount_m * attach_inv_bind` formula as `vibe-cs-renderer`.
pub(super) fn bake_weapon(
    model: &NativeSkinnedModel,
    kit: &NativeAnimationKit,
    class: NativePoseClass,
) -> BakedGeometry {
    let (mount_m, hand) = if let Some((skel, world_bones)) = idle_world_bones(kit, class) {
        let rig_id = model
            .rig
            .as_deref()
            .and_then(|path| kit.skeleton_by_path(path))
            .map(|(id, _)| id);
        let mount_idx = rig_id
            .and_then(|id| skel.secondary_mounts.get(&id).copied())
            .or_else(|| skel.bone("wpn"))
            .or_else(|| skel.bone("weapon_hand_r"));
        let mount = mount_idx
            .and_then(|idx| world_bones.get(idx).copied())
            .unwrap_or(IDENTITY);
        (mount, translation(mount))
    } else {
        (IDENTITY, [0.0, 0.0, 0.0])
    };

    let attach_inv = rows3x4_to_mat4(model.attach_inv_bind);
    let xform = mul_mat4(mount_m, attach_inv);

    let positions = model
        .positions
        .iter()
        .map(|&p| transform_point(xform, p))
        .collect();
    let normals = (0..model.positions.len())
        .map(|i| {
            let n = model.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
            transform_normal(xform, n)
        })
        .collect();

    BakedGeometry {
        positions,
        normals,
        hand,
    }
}
