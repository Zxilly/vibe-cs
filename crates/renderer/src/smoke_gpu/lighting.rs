use std::sync::OnceLock;

use rayon::prelude::*;
use vibe_cs_source_assets::NativeProbeVolume;

use super::{
    lpv_pick::{pick_probe_volume, probe_local, probe_volume_candidates},
    types::{HALF_FLOAT_ONE, SMOKE_CELL_SIZE, SMOKE_GRID_EDGE},
};

/// Converts a finite `f32` to IEEE-754 binary16 (`f16`) bits for RGBA16F GPU light probe upload.
#[must_use]
pub fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;

    if exp == 0xFF {
        return sign | 0x7C00 | u16::from(mant != 0);
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 31 {
        return sign | 0x7C00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - half_exp);
        return sign | ((m + 0x0000_1000) >> 13) as u16;
    }
    let rounded = mant + 0x0000_1000;
    if (rounded & 0x0080_0000) != 0 {
        let next_exp = half_exp + 1;
        if next_exp >= 31 {
            return sign | 0x7C00;
        }
        return sign | ((next_exp as u16) << 10);
    }
    sign | ((half_exp as u16) << 10) | ((rounded >> 13) as u16)
}

/// Converts IEEE-754 binary16 (`f16`) bits back to `f32`.
#[must_use]
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let exp = u32::from((h >> 10) & 0x1F);
    let mant = u32::from(h & 0x03FF);
    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign);
        }
        let mut m = mant;
        let mut e = 127 - 14;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03FF;
        return f32::from_bits(sign | (e << 23) | (m << 13));
    }
    if exp == 31 {
        return f32::from_bits(sign | 0x7F80_0000 | (mant << 13));
    }
    f32::from_bits(sign | ((exp + 127 - 15) << 23) | (mant << 13))
}

struct SmokeCellDirections {
    weights: Vec<[f32; 3]>,
    faces: Vec<[usize; 3]>,
}

fn smoke_cell_directions() -> &'static SmokeCellDirections {
    static DIRS: OnceLock<SmokeCellDirections> = OnceLock::new();
    DIRS.get_or_init(|| {
        let total = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
        let half_edge = (SMOKE_GRID_EDGE as f32 - 1.0) * 0.5;
        let mut weights = Vec::with_capacity(total);
        let mut faces = Vec::with_capacity(total);
        for cell in 0..total {
            let x = (cell % SMOKE_GRID_EDGE) as f32 - half_edge;
            let y = ((cell / SMOKE_GRID_EDGE) % SMOKE_GRID_EDGE) as f32 - half_edge;
            let z = (cell / (SMOKE_GRID_EDGE * SMOKE_GRID_EDGE)) as f32 - half_edge;
            let len_sq = x * x + y * y + z * z;
            weights.push([x * x / len_sq, y * y / len_sq, z * z / len_sq]);
            faces.push([
                if x < 0.0 { 3 } else { 0 },
                if y < 0.0 { 4 } else { 1 },
                if z < 0.0 { 5 } else { 2 },
            ]);
        }
        SmokeCellDirections { weights, faces }
    })
}

#[allow(clippy::too_many_arguments)]
fn sample_probe_cell(
    probe: &NativeProbeVolume,
    u: f64,
    v: f64,
    w: f64,
    cell: usize,
    cell_out_idx: usize,
    dirs: &SmokeCellDirections,
    target: &mut [u16],
) {
    let [nx_u32, ny_u32, nz_u32] = probe.dimensions;
    if nx_u32 == 0 || ny_u32 == 0 || nz_u32 == 0 {
        let out = cell_out_idx * 4;
        target[out..out + 4].fill(HALF_FLOAT_ONE);
        return;
    }
    let nx = nx_u32 as usize;
    let ny = ny_u32 as usize;
    let nz = nz_u32 as usize;
    let tx = (u * nx as f64 - 0.5).clamp(0.0, (nx - 1) as f64);
    let ty = (v * ny as f64 - 0.5).clamp(0.0, (ny - 1) as f64);
    let tz = (w * nz as f64 - 0.5).clamp(0.0, (nz - 1) as f64);
    let x0 = tx.floor() as usize;
    let y0 = ty.floor() as usize;
    let z0 = tz.floor() as usize;
    let base = x0 + nx * (y0 + ny * z0);
    let dx = (x0 + 1).min(nx - 1) - x0;
    let dy = ((y0 + 1).min(ny - 1) - y0) * nx;
    let dz = ((z0 + 1).min(nz - 1) - z0) * nx * ny;
    let fx = (tx - x0 as f64) as f32;
    let fy = (ty - y0 as f64) as f32;
    let fz = (tz - z0 as f64) as f32;

    let [face_x, face_y, face_z] = dirs.faces[cell];
    let [weight_x, weight_y, weight_z] = dirs.weights[cell];
    let irr = &probe.irradiance_rgb9e5;
    let sun = &probe.sun;

    let mut irr_r = 0.0f32;
    let mut irr_g = 0.0f32;
    let mut irr_b = 0.0f32;
    let mut visibility = 0.0f32;

    for corner in 0..8usize {
        let weight = (if corner & 1 != 0 { fx } else { 1.0 - fx })
            * (if corner & 2 != 0 { fy } else { 1.0 - fy })
            * (if corner & 4 != 0 { fz } else { 1.0 - fz });
        if weight == 0.0 {
            continue;
        }
        let index = base
            + if corner & 1 != 0 { dx } else { 0 }
            + if corner & 2 != 0 { dy } else { 0 }
            + if corner & 4 != 0 { dz } else { 0 };
        if sun.len() > 1 && index < sun.len() {
            visibility += weight * f32::from(sun[index]);
        }
        let base_word = index * 6;
        if base_word + 5 < irr.len() {
            let wx = irr[base_word + face_x];
            let wy = irr[base_word + face_y];
            let wz = irr[base_word + face_z];
            let kx = 2.0f32.powi(((wx >> 27) as i32) - 24) * weight_x * weight;
            let ky = 2.0f32.powi(((wy >> 27) as i32) - 24) * weight_y * weight;
            let kz = 2.0f32.powi(((wz >> 27) as i32) - 24) * weight_z * weight;
            irr_r += (wx & 0x1ff) as f32 * kx + (wy & 0x1ff) as f32 * ky + (wz & 0x1ff) as f32 * kz;
            irr_g += ((wx >> 9) & 0x1ff) as f32 * kx
                + ((wy >> 9) & 0x1ff) as f32 * ky
                + ((wz >> 9) & 0x1ff) as f32 * kz;
            irr_b += ((wx >> 18) & 0x1ff) as f32 * kx
                + ((wy >> 18) & 0x1ff) as f32 * ky
                + ((wz >> 18) & 0x1ff) as f32 * kz;
        }
    }

    let sun_vis = if sun.len() == 1 {
        f32::from(sun[0]) / 255.0
    } else if sun.is_empty() {
        1.0
    } else {
        visibility / 255.0
    };
    let out = cell_out_idx * 4;
    target[out] = f32_to_f16(irr_r);
    target[out + 1] = f32_to_f16(irr_g);
    target[out + 2] = f32_to_f16(irr_b);
    target[out + 3] = f32_to_f16(sun_vis.clamp(0.0, 1.0));
}

/// Bakes the 32³ RGBA16F per-voxel ambient cube + sun visibility field for one smoke, matching the
/// official `smoke_volume_lpv` CS (`w10c_smoke_volume_lpv_vrf.vfx:156-294, 545`): voxel centre
/// `p = (cell - 16) * 20 + 10 + centre` (lpv:169), per-voxel probe-volume pick (lpv:176-282, see
/// [`pick_probe_volume`]; none accepted -> volume 0), box-space coords clamped to the picked volume's
/// texel centres (lpv:285-287), ambient cube `sum_k face_k(step(n, 0)) * n_k^2` with
/// `n = normalize(p - centre)` (lpv:281, 289-292) and alpha = probe sun visibility (lpv:545,
/// `1 - shadow`, our `R8` `255 - shadow`). No volume tint exists on CS2 probe entities (tint = 1).
pub fn bake_smoke_light(
    probes: &[NativeProbeVolume],
    center_source: [f32; 3],
    target_rgba16f: &mut [u16],
) {
    let required = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4;
    debug_assert!(target_rgba16f.len() >= required);
    if probes.is_empty() {
        // Zero volumes means there is no per-view volume 0 to fall back to (lpv:282): the caller's
        // neutral `HALF_FLOAT_ONE` fill stays (only unit tests and probe-less maps reach this).
        target_rgba16f[..required].fill(HALF_FLOAT_ONE);
        return;
    }
    let half = (SMOKE_GRID_EDGE as f32 - 1.0) * 0.5;
    let candidates = probe_volume_candidates(probes, center_source, half * SMOKE_CELL_SIZE);
    let dirs = smoke_cell_directions();
    let slab_cells = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    target_rgba16f[..required]
        .par_chunks_mut(slab_cells * 4)
        .enumerate()
        .for_each(|(z, slab)| {
            for y in 0..SMOKE_GRID_EDGE {
                for x in 0..SMOKE_GRID_EDGE {
                    let cell = x + SMOKE_GRID_EDGE * (y + SMOKE_GRID_EDGE * z);
                    let p = [
                        (x as f32 - half) * SMOKE_CELL_SIZE + center_source[0],
                        (y as f32 - half) * SMOKE_CELL_SIZE + center_source[1],
                        (z as f32 - half) * SMOKE_CELL_SIZE + center_source[2],
                    ];
                    let probe = &probes[pick_probe_volume(probes, p, &candidates)];
                    let l = probe_local(probe, p);
                    let uvw: [f64; 3] = std::array::from_fn(|axis| {
                        let lo = f64::from(probe.mins[axis]) * f64::from(probe.scales[axis]);
                        let hi = f64::from(probe.maxs[axis]) * f64::from(probe.scales[axis]);
                        (f64::from(l[axis]) - lo) / (hi - lo)
                    });
                    sample_probe_cell(
                        probe,
                        uvw[0],
                        uvw[1],
                        uvw[2],
                        cell,
                        cell - z * slab_cells,
                        dirs,
                        slab,
                    );
                }
            }
        });
}

pub(super) fn bake_smoke_light_from_grid(
    grid: &vibe_cs_source_assets::NativeActorLightingGrid,
    center_source: [f32; 3],
    target_rgba16f: &mut [u16],
) {
    let [nx, ny, nz] = grid.dimensions;
    if nx == 0 || ny == 0 || nz == 0 || grid.step <= 1e-4 {
        target_rgba16f.fill(HALF_FLOAT_ONE);
        return;
    }
    let half = (SMOKE_GRID_EDGE as f32 - 1.0) * 0.5;
    for z in 0..SMOKE_GRID_EDGE {
        let sz = center_source[2] + (z as f32 - half) * SMOKE_CELL_SIZE;
        let gz = ((sz - grid.origin[2]) / grid.step)
            .clamp(0.0, (nz - 1) as f32)
            .round() as usize;
        for y in 0..SMOKE_GRID_EDGE {
            let sy = center_source[1] + (y as f32 - half) * SMOKE_CELL_SIZE;
            let gy = ((sy - grid.origin[1]) / grid.step)
                .clamp(0.0, (ny - 1) as f32)
                .round() as usize;
            for x in 0..SMOKE_GRID_EDGE {
                let sx = center_source[0] + (x as f32 - half) * SMOKE_CELL_SIZE;
                let gx = ((sx - grid.origin[0]) / grid.step)
                    .clamp(0.0, (nx - 1) as f32)
                    .round() as usize;
                let gidx = gx + nx as usize * (gy + ny as usize * gz);
                let px = grid.data.get(gidx).copied().unwrap_or([128, 128, 128, 255]);
                let r = (f32::from(px[0]) / 255.0).powi(2) * 4.0;
                let g = (f32::from(px[1]) / 255.0).powi(2) * 4.0;
                let b = (f32::from(px[2]) / 255.0).powi(2) * 4.0;
                let a = f32::from(px[3]) / 255.0;
                let out = (x + SMOKE_GRID_EDGE * (y + SMOKE_GRID_EDGE * z)) * 4;
                target_rgba16f[out] = f32_to_f16(r);
                target_rgba16f[out + 1] = f32_to_f16(g);
                target_rgba16f[out + 2] = f32_to_f16(b);
                target_rgba16f[out + 3] = f32_to_f16(a);
            }
        }
    }
}
