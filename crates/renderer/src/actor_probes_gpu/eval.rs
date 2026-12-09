//! RGB9_E5 encoding/decoding and CPU-side 6-direction actor light probe evaluation.

use glam::Vec3;
use vibe_cs_source_assets::NativeActorProbes;

use super::CUBE_FACE_COUNT;

/// Decodes one packed `RGB9_E5` shared-exponent word into linear floating-point RGB.
#[must_use]
pub fn decode_rgb9e5(word: u32) -> [f32; 3] {
    let r = (word & 0x1ff) as f32;
    let g = ((word >> 9) & 0x1ff) as f32;
    let b = ((word >> 18) & 0x1ff) as f32;
    let exp = ((word >> 27) & 0x1f) as i32 - 15 - 9;
    let scale = 2.0_f32.powi(exp);
    [r * scale, g * scale, b * scale]
}

/// Encodes linear non-negative RGB into `RGB9_E5` (useful for tests and procedural probes).
#[must_use]
pub fn encode_rgb9e5(rgb: [f32; 3]) -> u32 {
    let r = rgb[0].clamp(0.0, 65408.0);
    let g = rgb[1].clamp(0.0, 65408.0);
    let b = rgb[2].clamp(0.0, 65408.0);
    let max_c = r.max(g).max(b);
    if max_c < 1e-9 {
        return 0;
    }
    let exp_shared = ((max_c.log2().floor() as i32 + 1).max(-15) + 15).clamp(0, 31);
    let denom = 2.0_f32.powi(exp_shared - 15 - 9);
    let max_m = (max_c / denom + 0.5).floor() as u32;
    let exp_final = if max_m >= 512 {
        (exp_shared + 1).min(31)
    } else {
        exp_shared
    };
    let final_denom = 2.0_f32.powi(exp_final - 15 - 9);
    let rm = ((r / final_denom + 0.5).floor() as u32).min(511);
    let gm = ((g / final_denom + 0.5).floor() as u32).min(511);
    let bm = ((b / final_denom + 0.5).floor() as u32).min(511);
    rm | (gm << 9) | (bm << 18) | ((exp_final as u32) << 27)
}

/// Source units the probe-volume lookup is lifted along the surface normal, matching
/// `evaluate_actor_probe` in `actor_pbr.wgsl` (CS2 `lighting_lpv` offset). Without it, feet and
/// shoulders touching floors, walls and Inferno arch reveals read probes embedded in geometry.
pub(super) const ACTOR_PROBE_NORMAL_LIFT: f32 = 2.0;

/// CPU-side reference evaluation of 6-direction probe irradiance and sun visibility at a
/// renderer Y-up `world_pos` along `world_normal` (mirrors the WGSL box selection, normal lift and
/// face weighting; volume texels are read at the nearest cell centre).
#[must_use]
pub fn evaluate_probes_cpu(
    probes: &NativeActorProbes,
    world_pos: Vec3,
    world_normal: Vec3,
) -> [f32; 4] {
    let src_p = Vec3::new(world_pos.x, -world_pos.z, world_pos.y);
    let src_n = Vec3::new(world_normal.x, -world_normal.z, world_normal.y).normalize_or_zero();
    let lifted = world_pos + world_normal * ACTOR_PROBE_NORMAL_LIFT;
    let lifted_p = Vec3::new(lifted.x, -lifted.z, lifted.y);

    if !probes.volumes.is_empty() {
        let mut best_idx = 0usize;
        let mut best_uv = Vec3::ZERO;
        let mut best_dist_sq = f32::MAX;
        for (i, vol) in probes.volumes.iter().enumerate() {
            let mut q = [0.0f32; 3];
            let mut ext = [0.0f32; 3];
            for axis in 0..3 {
                let row = vol.rows[axis];
                let min_s = vol.mins[axis] * vol.scales[axis];
                let extent = (vol.maxs[axis] - vol.mins[axis]) * vol.scales[axis];
                let safe_ext = if extent.abs() > 1e-6 { extent } else { 1e-6 };
                let proj = row[0] * (lifted_p.x - vol.origin[0])
                    + row[1] * (lifted_p.y - vol.origin[1])
                    + row[2] * (lifted_p.z - vol.origin[2]);
                q[axis] = (proj - min_s) / safe_ext;
                ext[axis] = safe_ext.abs();
            }
            let qv = Vec3::from_array(q);
            let clamped = qv.clamp(Vec3::ZERO, Vec3::ONE);
            let outside = (qv - clamped) * Vec3::from_array(ext);
            let dist_sq = outside.length_squared();
            if dist_sq == 0.0 {
                best_idx = i;
                best_uv = qv;
                break;
            }
            if dist_sq < best_dist_sq {
                best_dist_sq = dist_sq;
                best_idx = i;
                best_uv = qv;
            }
        }

        let vol = &probes.volumes[best_idx];
        let [nx, ny, nz] = vol.dimensions;
        if nx > 0 && ny > 0 && nz > 0 {
            let ix = ((best_uv.x * nx as f32).floor() as i32).clamp(0, nx as i32 - 1) as usize;
            let iy = ((best_uv.y * ny as f32).floor() as i32).clamp(0, ny as i32 - 1) as usize;
            let iz = ((best_uv.z * nz as f32).floor() as i32).clamp(0, nz as i32 - 1) as usize;
            let cell = ix + (nx as usize) * (iy + (ny as usize) * iz);
            let base = cell * CUBE_FACE_COUNT;
            if base + CUBE_FACE_COUNT <= vol.irradiance_rgb9e5.len() {
                let fx = decode_rgb9e5(vol.irradiance_rgb9e5[base + usize::from(src_n.x < 0.0) * 3]);
                let fy =
                    decode_rgb9e5(vol.irradiance_rgb9e5[base + 1 + usize::from(src_n.y < 0.0) * 3]);
                let fz =
                    decode_rgb9e5(vol.irradiance_rgb9e5[base + 2 + usize::from(src_n.z < 0.0) * 3]);
                let nx2 = src_n.x * src_n.x;
                let ny2 = src_n.y * src_n.y;
                let nz2 = src_n.z * src_n.z;
                let irr = [
                    fx[0] * nx2 + fy[0] * ny2 + fz[0] * nz2,
                    fx[1] * nx2 + fy[1] * ny2 + fz[1] * nz2,
                    fx[2] * nx2 + fy[2] * ny2 + fz[2] * nz2,
                ];
                let sun_byte = if vol.sun.len() == 1 {
                    vol.sun[0]
                } else {
                    vol.sun.get(cell).copied().unwrap_or(255)
                };
                return [irr[0], irr[1], irr[2], f32::from(sun_byte) / 255.0];
            }
        }
    }

    if let Some(grid) = &probes.grid {
        let [dx, dy, dz] = grid.dimensions;
        if dx > 0 && dy > 0 && dz > 0 && grid.step > 0.0 {
            let ix = (((src_p.x - grid.origin[0]) / grid.step).floor() as i32)
                .clamp(0, dx as i32 - 1) as usize;
            let iy = (((src_p.y - grid.origin[1]) / grid.step).floor() as i32)
                .clamp(0, dy as i32 - 1) as usize;
            let iz = (((src_p.z - grid.origin[2]) / grid.step).floor() as i32)
                .clamp(0, dz as i32 - 1) as usize;
            let cell = ix + (dx as usize) * (iy + (dy as usize) * iz);
            if let Some(&px) = grid.data.get(cell) {
                let r = f32::from(px[0]) / 255.0;
                let g = f32::from(px[1]) / 255.0;
                let b = f32::from(px[2]) / 255.0;
                let a = f32::from(px[3]) / 255.0;
                return [r * r * 4.0, g * g * 4.0, b * b * 4.0, a];
            }
        }
    }

    [0.5, 0.5, 0.5, 1.0]
}
