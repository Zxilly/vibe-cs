use std::sync::OnceLock;

use rayon::prelude::*;
use vibe_cs_source_assets::NativeProbeVolume;

use super::types::{HALF_FLOAT_ONE, SMOKE_CELL_SIZE, SMOKE_GRID_EDGE};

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

#[derive(Clone, Copy)]
struct ProbeAxis {
    origin: f64,
    dx: f64,
    dy: f64,
    dz: f64,
    extent: f64,
}

struct ProjectedProbeBox<'a> {
    probe: &'a NativeProbeVolume,
    axes: [ProbeAxis; 3],
}

#[inline]
fn probe_box_distance_sq(u: f64, v: f64, w: f64, axes: &[ProbeAxis; 3]) -> f64 {
    let dx = (-u).max(u - 1.0).max(0.0) * axes[0].extent;
    let dy = (-v).max(v - 1.0).max(0.0) * axes[1].extent;
    let dz = (-w).max(w - 1.0).max(0.0) * axes[2].extent;
    dx * dx + dy * dy + dz * dz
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
    pbox: &ProjectedProbeBox<'_>,
    u: f64,
    v: f64,
    w: f64,
    cell: usize,
    cell_out_idx: usize,
    dirs: &SmokeCellDirections,
    target: &mut [u16],
) {
    let probe = pbox.probe;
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
            irr_r += (wx & 0x1ff) as f32 * kx
                + (wy & 0x1ff) as f32 * ky
                + (wz & 0x1ff) as f32 * kz;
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

/// Bakes a 32³ RGBA16F per-voxel irradiance + sun visibility field from the map's 6-face light
/// probe volumes around `center_source`, matching `968dc392:smokeLightProbe.ts::bakeSmokeLight`.
pub fn bake_smoke_light(
    probes: &[NativeProbeVolume],
    center_source: [f32; 3],
    target_rgba16f: &mut [u16],
) {
    let required = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4;
    debug_assert!(target_rgba16f.len() >= required);
    if probes.is_empty() {
        target_rgba16f[..required].fill(HALF_FLOAT_ONE);
        return;
    }

    let half = (SMOKE_GRID_EDGE as f64 - 1.0) * 0.5;
    let cell = f64::from(SMOKE_CELL_SIZE);
    let boxes: Vec<ProjectedProbeBox<'_>> = probes
        .iter()
        .map(|probe| {
            let mut axes = [ProbeAxis {
                origin: 0.0,
                dx: 0.0,
                dy: 0.0,
                dz: 0.0,
                extent: 1.0,
            }; 3];
            for (i, axis_out) in axes.iter_mut().enumerate() {
                let row = probe.rows[i];
                let extent =
                    (f64::from(probe.maxs[i]) - f64::from(probe.mins[i])) * f64::from(probe.scales[i]);
                let extent = extent.max(1e-4);
                let mid = (f64::from(row[0]) * (f64::from(center_source[0]) - f64::from(probe.origin[0]))
                    + f64::from(row[1]) * (f64::from(center_source[1]) - f64::from(probe.origin[1]))
                    + f64::from(row[2]) * (f64::from(center_source[2]) - f64::from(probe.origin[2]))
                    - f64::from(probe.mins[i]) * f64::from(probe.scales[i]))
                    / extent;
                let dx = f64::from(row[0]) * cell / extent;
                let dy = f64::from(row[1]) * cell / extent;
                let dz = f64::from(row[2]) * cell / extent;
                *axis_out = ProbeAxis {
                    origin: mid - half * (dx + dy + dz),
                    dx,
                    dy,
                    dz,
                    extent,
                };
            }
            ProjectedProbeBox { probe, axes }
        })
        .collect();

    let dirs = smoke_cell_directions();
    let tile = 8usize;
    let radius = (tile as f64 - 1.0) * 0.5;
    let diameter = 2.0 * 3.0f64.sqrt() * radius * cell;
    let slab_cells = tile * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    let slab_len = slab_cells * 4;

    // Parallelize the 32³ bake across 4 independent 8×32×32 Z-slabs so a freshly popped smoke
    // completes its light-probe bake in ~2ms instead of causing a single-thread P99 spike.
    target_rgba16f[..required]
        .par_chunks_mut(slab_len)
        .enumerate()
        .for_each(|(slab_idx, slab)| {
            let z = slab_idx * tile;
            let slab_cell_base = z * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
            let mut distances = vec![0.0f64; boxes.len()];
            let mut candidates: Vec<&ProjectedProbeBox<'_>> = Vec::with_capacity(boxes.len());

            for y in (0..SMOKE_GRID_EDGE).step_by(tile) {
                for x in (0..SMOKE_GRID_EDGE).step_by(tile) {
                    let mut nearest = f64::INFINITY;
                    let mut covering: Option<usize> = None;
                    for (i, pbox) in boxes.iter().enumerate() {
                        let axes = &pbox.axes;
                        let lx = axes[0].origin
                            + (x as f64 + radius) * axes[0].dx
                            + (y as f64 + radius) * axes[0].dy
                            + (z as f64 + radius) * axes[0].dz;
                        let ly = axes[1].origin
                            + (x as f64 + radius) * axes[1].dx
                            + (y as f64 + radius) * axes[1].dy
                            + (z as f64 + radius) * axes[1].dz;
                        let lz = axes[2].origin
                            + (x as f64 + radius) * axes[2].dx
                            + (y as f64 + radius) * axes[2].dy
                            + (z as f64 + radius) * axes[2].dz;
                        let distance = probe_box_distance_sq(lx, ly, lz, axes).sqrt();
                        distances[i] = distance;
                        nearest = nearest.min(distance);

                        let local = [lx, ly, lz];
                        let fully_covered = (0..3).all(|axis| {
                            let a = axes[axis];
                            let reach = radius * (a.dx.abs() + a.dy.abs() + a.dz.abs());
                            local[axis] - reach >= 0.0 && local[axis] + reach <= 1.0
                        });
                        if fully_covered {
                            covering = Some(i);
                            break;
                        }
                    }

                    candidates.clear();
                    if let Some(cov) = covering {
                        for i in 0..=cov {
                            if distances[i] <= diameter * 0.5 {
                                candidates.push(&boxes[i]);
                            }
                        }
                    } else {
                        for (i, pbox) in boxes.iter().enumerate() {
                            if distances[i] <= nearest + diameter {
                                candidates.push(pbox);
                            }
                        }
                    }
                    if candidates.is_empty() {
                        candidates.push(&boxes[0]);
                    }

                    let single = (candidates.len() == 1).then_some(candidates[0]);
                    for iz in z..(z + tile) {
                        for iy in y..(y + tile) {
                            let row = SMOKE_GRID_EDGE * (iy + SMOKE_GRID_EDGE * iz);
                            let slab_row = row - slab_cell_base;
                            if let Some(pbox) = single {
                                let [ax0, ax1, ax2] = pbox.axes;
                                let mut cu = ax0.origin
                                    + x as f64 * ax0.dx
                                    + iy as f64 * ax0.dy
                                    + iz as f64 * ax0.dz;
                                let mut cv = ax1.origin
                                    + x as f64 * ax1.dx
                                    + iy as f64 * ax1.dy
                                    + iz as f64 * ax1.dz;
                                let mut cw = ax2.origin
                                    + x as f64 * ax2.dx
                                    + iy as f64 * ax2.dy
                                    + iz as f64 * ax2.dz;
                                for ix in x..(x + tile) {
                                    sample_probe_cell(
                                        pbox,
                                        cu,
                                        cv,
                                        cw,
                                        row + ix,
                                        slab_row + ix,
                                        dirs,
                                        slab,
                                    );
                                    cu += ax0.dx;
                                    cv += ax1.dx;
                                    cw += ax2.dx;
                                }
                                continue;
                            }
                            for ix in x..(x + tile) {
                                let mut best = f64::INFINITY;
                                let mut selected = candidates[0];
                                let mut sel_u = 0.0;
                                let mut sel_v = 0.0;
                                let mut sel_w = 0.0;
                                for &pbox in &candidates {
                                    let [ax0, ax1, ax2] = pbox.axes;
                                    let cu = ax0.origin
                                        + ix as f64 * ax0.dx
                                        + iy as f64 * ax0.dy
                                        + iz as f64 * ax0.dz;
                                    let cv = ax1.origin
                                        + ix as f64 * ax1.dx
                                        + iy as f64 * ax1.dy
                                        + iz as f64 * ax1.dz;
                                    let cw = ax2.origin
                                        + ix as f64 * ax2.dx
                                        + iy as f64 * ax2.dy
                                        + iz as f64 * ax2.dz;
                                    let dist_sq = probe_box_distance_sq(cu, cv, cw, &pbox.axes);
                                    if dist_sq < best {
                                        best = dist_sq;
                                        selected = pbox;
                                        sel_u = cu;
                                        sel_v = cv;
                                        sel_w = cw;
                                        if dist_sq == 0.0 {
                                            break;
                                        }
                                    }
                                }
                                sample_probe_cell(
                                    selected,
                                    sel_u,
                                    sel_v,
                                    sel_w,
                                    row + ix,
                                    slab_row + ix,
                                    dirs,
                                    slab,
                                );
                            }
                        }
                    }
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
        let gz = ((sz - grid.origin[2]) / grid.step).clamp(0.0, (nz - 1) as f32).round() as usize;
        for y in 0..SMOKE_GRID_EDGE {
            let sy = center_source[1] + (y as f32 - half) * SMOKE_CELL_SIZE;
            let gy =
                ((sy - grid.origin[1]) / grid.step).clamp(0.0, (ny - 1) as f32).round() as usize;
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
