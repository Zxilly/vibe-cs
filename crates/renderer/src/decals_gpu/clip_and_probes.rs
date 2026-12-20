use glam::Vec3;
use vibe_cs_source_assets::NativeActorProbes;

use super::{
    bvh::WorldCollisionBvh,
    types::{DECAL_NORMAL_OFFSET, DECAL_RECEIVER_DEPTH, DecalVertex, TRIANGLE_NORMAL_DOT_MIN},
};

/// Clips a convex polygon in decal-local `(x, y, z)` space against one axis-aligned half-space
/// `sign * (p[axis] - limit) >= 0`, matching `968dc392:worldDecals.ts::clipBloodPolygon`.
fn clip_decal_polygon(polygon: &[Vec3], axis: usize, limit: f32, sign: f32) -> Vec<Vec3> {
    if polygon.is_empty() {
        return Vec::new();
    }
    let mut clipped = Vec::with_capacity(polygon.len() + 2);
    let mut previous = *polygon.last().expect("non-empty polygon");
    for &point in polygon {
        let before = sign * (previous[axis] - limit);
        let after = sign * (point[axis] - limit);
        if (before < 0.0) != (after < 0.0) {
            let t = before / (before - after);
            clipped.push(previous.lerp(point, t));
        }
        if after >= 0.0 {
            clipped.push(point);
        }
        previous = point;
    }
    clipped
}

/// Clips the projector to receiver triangles, retaining the receiver normals
/// for spray that spans a bevel.
#[allow(clippy::too_many_arguments)]
pub(super) fn clip_decal_to_bvh(
    bvh: &WorldCollisionBvh,
    centre: Vec3,
    normal: Vec3,
    tangent: Vec3,
    half_width: f32,
    half_height: f32,
    mirror: bool,
    params: [f32; 4],
    proj_base: [f32; 4],
    actor_probes: Option<&NativeActorProbes>,
) -> (Vec<DecalVertex>, Vec<u32>) {
    let unit_n = normal.normalize_or_zero();
    let unit_t = (tangent - unit_n * tangent.dot(unit_n)).normalize_or_zero();
    let unit_b = unit_n.cross(unit_t).normalize_or_zero();
    if unit_t.length_squared() < 0.25 || unit_b.length_squared() < 0.25 {
        return (Vec::new(), Vec::new());
    }

    let width = (half_width * 2.0).max(1e-3);
    let height = (half_height * 2.0).max(1e-3);
    let blood = params[0] == 5.;
    // blood_decals_10 / _15 VMATs specify 10 units of depth, a -2
    // offset and an 85 degree cutoff. Chips stay on their original plane.
    let (near, far, min_dot) = if blood {
        (-7., 3., 85_f32.to_radians().cos())
    } else {
        (
            -DECAL_RECEIVER_DEPTH,
            DECAL_RECEIVER_DEPTH,
            TRIANGLE_NORMAL_DOT_MIN,
        )
    };
    let extent = unit_t.abs() * half_width + unit_b.abs() * half_height + unit_n.abs() * (-near);
    let bmin = centre - extent;
    let bmax = centre + extent;

    let mut verts = Vec::new();
    let mut indices = Vec::new();

    let to_local = |p: Vec3| -> Vec3 {
        let rel = p - centre;
        Vec3::new(rel.dot(unit_t), rel.dot(unit_b), rel.dot(unit_n))
    };

    let mut push_vert = |local: Vec3, receiver_n: Vec3| -> u32 {
        // Offset every triangle along the projector axis. Offsetting along
        // individual face normals opens a crack across a shared bevel.
        let world_pos =
            centre + unit_t * local.x + unit_b * local.y + unit_n * (local.z + DECAL_NORMAL_OFFSET);
        let uv_u = 0.5 + (if mirror { -local.x } else { local.x }) / width;
        // Top of texture is v = 0 (+bitangent), bottom is v = 1 (-bitangent).
        let uv_v = 0.5 - local.y / height;
        let mut proj_aux = proj_base;
        let probe_light = if blood {
            proj_aux[2] = 0.5 + local.z / 10.0;
            actor_probes.map_or([-1.0; 4], |probes| {
                sample_actor_probes_directional(probes, world_pos, receiver_n)
            })
        } else {
            [-1.0; 4]
        };
        let idx = verts.len() as u32;
        verts.push(DecalVertex {
            pos: world_pos.to_array(),
            normal: receiver_n.to_array(),
            tangent: unit_t.to_array(),
            uv: [uv_u, uv_v],
            params,
            proj_aux,
            probe_light,
        });
        idx
    };

    bvh.visit_triangles(bmin, bmax, |tri| {
        let alignment = tri.normal.dot(unit_n);
        if alignment < min_dot && (!tri.two_sided || alignment > -min_dot) {
            return;
        }
        let receiver_n = if blood {
            tri.normal * alignment.signum()
        } else {
            unit_n
        };
        let mut poly = if alignment > 0.0 {
            vec![to_local(tri.a), to_local(tri.b), to_local(tri.c)]
        } else {
            vec![to_local(tri.a), to_local(tri.c), to_local(tri.b)]
        };
        poly = clip_decal_polygon(&poly, 2, near, 1.0);
        poly = clip_decal_polygon(&poly, 2, far, -1.0);
        poly = clip_decal_polygon(&poly, 0, -half_width, 1.0);
        poly = clip_decal_polygon(&poly, 0, half_width, -1.0);
        poly = clip_decal_polygon(&poly, 1, -half_height, 1.0);
        poly = clip_decal_polygon(&poly, 1, half_height, -1.0);
        if poly.len() < 3 {
            return;
        }
        let v0 = push_vert(poly[0], receiver_n);
        let mut prev = push_vert(poly[1], receiver_n);
        for &p in &poly[2..] {
            let cur = push_vert(p, receiver_n);
            indices.extend_from_slice(&[v0, prev, cur]);
            prev = cur;
        }
    });

    (verts, indices)
}

/// Evaluates 6-face HDR irradiance and sun visibility from [`NativeActorProbes`] at a world-space
/// point & normal, matching `968dc392:worldDecals.ts::evaluateBloodDirectionalProbe`.
#[must_use]
pub fn sample_actor_probes_directional(
    probes: &NativeActorProbes,
    world_pos: Vec3,
    world_normal: Vec3,
) -> [f32; 4] {
    // Convert renderer Y-up `(x, y, z)` back to Source Z-up `(x, -z, y)`.
    let src = [world_pos.x, -world_pos.z, world_pos.y];
    let unit_n = world_normal.normalize_or_zero();
    let src_n = [unit_n.x, -unit_n.z, unit_n.y];

    if !probes.volumes.is_empty() {
        let mut selected = 0usize;
        let mut best_uv = [0.0f32; 3];
        let mut nearest_sq = f32::INFINITY;

        for (i, vol) in probes.volumes.iter().enumerate() {
            let mut q = [0.0f32; 3];
            let mut dist_sq = 0.0f32;
            let dx = src[0] - vol.origin[0];
            let dy = src[1] - vol.origin[1];
            let dz = src[2] - vol.origin[2];
            for (axis, q_axis) in q.iter_mut().enumerate() {
                let extent = ((vol.maxs[axis] - vol.mins[axis]) * vol.scales[axis]).max(1e-4);
                let row = vol.rows[axis];
                let local = (row[0] * dx + row[1] * dy + row[2] * dz
                    - vol.mins[axis] * vol.scales[axis])
                    / extent;
                *q_axis = local;
                let out = (-local).max(local - 1.0).max(0.0) * extent;
                dist_sq += out * out;
            }
            if dist_sq == 0.0 {
                selected = i;
                best_uv = q;
                break;
            }
            if dist_sq < nearest_sq {
                nearest_sq = dist_sq;
                selected = i;
                best_uv = q;
            }
        }

        let vol = &probes.volumes[selected];
        let [nx, ny, nz] = vol.dimensions;
        if nx > 0 && ny > 0 && nz > 0 {
            let nx_u = nx as usize;
            let ny_u = ny as usize;
            let nz_u = nz as usize;
            let tx = (best_uv[0] * nx as f32 - 0.5).clamp(0.0, (nx - 1) as f32);
            let ty = (best_uv[1] * ny as f32 - 0.5).clamp(0.0, (ny - 1) as f32);
            let tz = (best_uv[2] * nz as f32 - 0.5).clamp(0.0, (nz - 1) as f32);
            let x0 = tx.floor() as usize;
            let y0 = ty.floor() as usize;
            let z0 = tz.floor() as usize;
            let x1 = (x0 + 1).min(nx_u - 1);
            let y1 = (y0 + 1).min(ny_u - 1);
            let z1 = (z0 + 1).min(nz_u - 1);
            let fx = tx - x0 as f32;
            let fy = ty - y0 as f32;
            let fz = tz - z0 as f32;

            let face_x = if src_n[0] < 0.0 { 3usize } else { 0 };
            let face_y = if src_n[1] < 0.0 { 4usize } else { 1 };
            let face_z = if src_n[2] < 0.0 { 5usize } else { 2 };
            let wx_n = src_n[0] * src_n[0];
            let wy_n = src_n[1] * src_n[1];
            let wz_n = src_n[2] * src_n[2];

            let mut irr_r = 0.0f32;
            let mut irr_g = 0.0f32;
            let mut irr_b = 0.0f32;
            let mut vis = 0.0f32;

            for corner in 0..8usize {
                let weight = (if corner & 1 != 0 { fx } else { 1.0 - fx })
                    * (if corner & 2 != 0 { fy } else { 1.0 - fy })
                    * (if corner & 4 != 0 { fz } else { 1.0 - fz });
                if weight <= 0.0 {
                    continue;
                }
                let cx = if corner & 1 != 0 { x1 } else { x0 };
                let cy = if corner & 2 != 0 { y1 } else { y0 };
                let cz = if corner & 4 != 0 { z1 } else { z0 };
                let idx = cx + nx_u * (cy + ny_u * cz);
                let base_word = idx * 6;
                if base_word + 5 < vol.irradiance_rgb9e5.len() {
                    let c0 = unpack_rgb9e5(vol.irradiance_rgb9e5[base_word + face_x]);
                    let c1 = unpack_rgb9e5(vol.irradiance_rgb9e5[base_word + face_y]);
                    let c2 = unpack_rgb9e5(vol.irradiance_rgb9e5[base_word + face_z]);
                    irr_r += (c0[0] * wx_n + c1[0] * wy_n + c2[0] * wz_n) * weight;
                    irr_g += (c0[1] * wx_n + c1[1] * wy_n + c2[1] * wz_n) * weight;
                    irr_b += (c0[2] * wx_n + c1[2] * wy_n + c2[2] * wz_n) * weight;
                }
                if vol.sun.len() > 1 && idx < vol.sun.len() {
                    vis += weight * f32::from(vol.sun[idx]) / 255.0;
                }
            }
            let sun_vis = if vol.sun.len() == 1 {
                f32::from(vol.sun[0]) / 255.0
            } else if vol.sun.is_empty() {
                1.0
            } else {
                vis
            };
            return [irr_r, irr_g, irr_b, sun_vis.clamp(0.0, 1.0)];
        }
    }

    if let Some(grid) = &probes.grid {
        let [nx, ny, nz] = grid.dimensions;
        if nx > 0 && ny > 0 && nz > 0 && grid.step > 1e-4 {
            let gx = ((src[0] - grid.origin[0]) / grid.step).clamp(0.0, (nx - 1) as f32);
            let gy = ((src[1] - grid.origin[1]) / grid.step).clamp(0.0, (ny - 1) as f32);
            let gz = ((src[2] - grid.origin[2]) / grid.step).clamp(0.0, (nz - 1) as f32);
            let ix = gx.round() as usize;
            let iy = gy.round() as usize;
            let iz = gz.round() as usize;
            let idx = ix + nx as usize * (iy + ny as usize * iz);
            if let Some(&px) = grid.data.get(idx) {
                let pr = f32::from(px[0]) / 255.0;
                let pg = f32::from(px[1]) / 255.0;
                let pb = f32::from(px[2]) / 255.0;
                let pa = f32::from(px[3]) / 255.0;
                return [pr * pr * 4.0, pg * pg * 4.0, pb * pb * 4.0, pa];
            }
        }
    }

    [0.5, 0.5, 0.5, 1.0]
}

#[inline]
fn unpack_rgb9e5(word: u32) -> [f32; 3] {
    let exp = ((word >> 27) as i32) - 24;
    let scale = 2.0f32.powi(exp);
    [
        (word & 0x1ff) as f32 * scale,
        ((word >> 9) & 0x1ff) as f32 * scale,
        ((word >> 18) & 0x1ff) as f32 * scale,
    ]
}

pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn orthonormal_basis(n: Vec3) -> (Vec3, Vec3) {
    let up = if n.y.abs() < 0.92 { Vec3::Y } else { Vec3::X };
    let t = up.cross(n).normalize_or_zero();
    let b = n.cross(t).normalize_or_zero();
    (t, b)
}

pub(super) fn rotated_surface_tangent(normal: Vec3, angle_rad: f32) -> Vec3 {
    let (t, b) = orthonormal_basis(normal);
    (t * angle_rad.cos() + b * angle_rad.sin()).normalize_or_zero()
}

pub(super) fn hash_f32(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}
