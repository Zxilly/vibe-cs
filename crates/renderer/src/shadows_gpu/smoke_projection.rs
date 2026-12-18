//! CPU reference (test oracle) for the GPU smoke shadow projection in `smoke_projection_gpu.rs`.

use glam::Vec3;

use crate::smoke_gpu::{
    SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SmokeBlastHole, SmokeBulletTunnel, SmokeVoxelRun,
};

use super::{
    SMOKE_SHADOW_CHANNELS, SMOKE_SHADOW_TILE_BYTES, SMOKE_SHADOW_TILE_EDGE, SUN_DIR_LEN_SQ_EPS,
    SmokeVoxelShadowProjection,
    smoke_cavities::{
        carve_cavities_in_smoke_grid, fill_smoke_voxel_grid, fit_smoke_shadow_bounds,
    },
    smoke_projection_gpu::build_smoke_shadow_basis,
};

// Exact SMOKE_SUN_SHADOW_CONFIG projection constants (968dc392:smokeSunShadows.ts).
const SMOKE_PROJ_CORE_HIT_DENSITY: f32 = 0.025;
const SMOKE_PROJ_BLOCKER_TAP_COUNT: usize = 4;
const SMOKE_PROJ_BLOCKER_SAMPLE_STEP: f32 = 1.5;
const SMOKE_PROJ_BLOCKER_DEPTH_BIAS: f32 = 5.0 / SMOKE_CELL_SIZE;
const SMOKE_PROJ_DENSITY_GAIN: f32 = 6.0;

/// Projects a 32鲁 volumetric smoke voxel field along `sun_dir_world` into a `48 脳 48 脳 2ch`
/// (`Rg8Unorm`) shadow tile matching `968dc392:smokeSunShadows.ts::projectVoxels` 1:1.
///
/// Returns `None` if `core_runs` has no occupied voxels or `sun_dir_world` is degenerate.
pub(super) fn project_smoke_voxels_to_tile(
    origin_source: [f32; 3],
    core_runs: &[SmokeVoxelRun],
    expanded_runs: &[SmokeVoxelRun],
    sun_dir_world: Vec3,
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
) -> Option<(SmokeVoxelShadowProjection, Vec<u8>)> {
    let sun_len_sq = sun_dir_world.length_squared();
    if !sun_len_sq.is_finite() || sun_len_sq < SUN_DIR_LEN_SQ_EPS || core_runs.is_empty() {
        return None;
    }
    let sun_w = sun_dir_world / sun_len_sq.sqrt();
    let sun_src = Vec3::new(sun_w.x, -sun_w.z, sun_w.y).normalize();
    let basis = build_smoke_shadow_basis(sun_src);
    let voxels = SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    let mut core_grid = vec![0.0_f32; voxels];
    let mut expanded_grid = vec![0.0_f32; voxels];
    let mut pixels = vec![0u8; SMOKE_SHADOW_TILE_BYTES];
    let proj = project_smoke_voxels_into_scratch(
        origin_source,
        core_runs,
        expanded_runs,
        [basis.u, basis.v, sun_src],
        blast_holes,
        bullet_tunnels,
        &mut core_grid,
        &mut expanded_grid,
        &mut pixels,
    )?;
    Some((proj, pixels))
}

#[inline]
fn sample_smoke_trilinear(grid: &[f32], x: f32, y: f32, z: f32) -> f32 {
    let edge = SMOKE_GRID_EDGE as i32;
    let sx = x - 0.5;
    let sy = y - 0.5;
    let sz = z - 0.5;
    let ix = sx.floor() as i32;
    let iy = sy.floor() as i32;
    let iz = sz.floor() as i32;
    let x0 = ix.clamp(0, edge - 1) as usize;
    let x1 = (ix + 1).clamp(0, edge - 1) as usize;
    let y0 = iy.clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE;
    let y1 = (iy + 1).clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE;
    let z0 = iz.clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    let z1 = (iz + 1).clamp(0, edge - 1) as usize * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE;
    let fx = sx - ix as f32;
    let fy = sy - iy as f32;
    let fz = sz - iz as f32;
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let front = lerp(
        lerp(grid[z0 + y0 + x0], grid[z0 + y0 + x1], fx),
        lerp(grid[z0 + y1 + x0], grid[z0 + y1 + x1], fx),
        fy,
    );
    let back = lerp(
        lerp(grid[z1 + y0 + x0], grid[z1 + y0 + x1], fx),
        lerp(grid[z1 + y1 + x0], grid[z1 + y1 + x1], fx),
        fy,
    );
    lerp(front, back, fz) / 255.0
}

#[inline]
fn distance_to_smoke_cell_face(at: f32, direction: f32, inverse: f32) -> f32 {
    if direction == 0.0 {
        return f32::INFINITY;
    }
    let next = if direction > 0.0 {
        at.ceil() - 1.0
    } else {
        at.floor() + 1.0
    };
    (at - next) * inverse
}

#[inline]
fn to_smoke_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[allow(clippy::too_many_arguments)]
pub(super) fn project_smoke_voxels_into_scratch(
    origin_source: [f32; 3],
    core_runs: &[SmokeVoxelRun],
    expanded_runs: &[SmokeVoxelRun],
    basis: [Vec3; 3],
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
    core_grid: &mut [f32],
    expanded_grid: &mut [f32],
    pixels: &mut [u8],
) -> Option<SmokeVoxelShadowProjection> {
    let mut bounds = fit_smoke_shadow_bounds(core_runs, basis)?;
    let same_channels = std::ptr::eq(core_runs.as_ptr(), expanded_runs.as_ptr())
        && core_runs.len() == expanded_runs.len();

    fill_smoke_voxel_grid(core_grid, core_runs);
    carve_cavities_in_smoke_grid(
        core_grid,
        origin_source,
        &bounds,
        blast_holes,
        bullet_tunnels,
    );
    if !same_channels {
        fill_smoke_voxel_grid(expanded_grid, expanded_runs);
        carve_cavities_in_smoke_grid(
            expanded_grid,
            origin_source,
            &bounds,
            blast_holes,
            bullet_tunnels,
        );
    }
    let exp_slice: &[f32] = if same_channels {
        core_grid
    } else {
        expanded_grid
    };

    let [u, v, sun] = basis;
    let tile_edge = SMOKE_SHADOW_TILE_EDGE as usize;
    // Keep a transparent 1px border around each 48x48 tile for bilinear filtering.
    let du = (bounds.maximum[0] - bounds.minimum[0]) / (tile_edge - 2) as f32;
    let dv = (bounds.maximum[1] - bounds.minimum[1]) / (tile_edge - 2) as f32;
    let start_depth = bounds.minimum[2];
    let depth_span = (bounds.maximum[2] - start_depth).max(1e-4);
    if du <= 1e-6 || dv <= 1e-6 {
        return None;
    }
    bounds.minimum[0] -= du;
    bounds.minimum[1] -= dv;

    let half = SMOKE_GRID_EDGE as f32 * 0.5;
    let depth_end = start_depth + depth_span;
    let step_x = if sun.x == 0.0 { 0.0 } else { sun.x.signum() };
    let step_y = if sun.y == 0.0 { 0.0 } else { sun.y.signum() };
    let step_z = if sun.z == 0.0 { 0.0 } else { sun.z.signum() };
    let inv_x = if step_x == 0.0 { 0.0 } else { 1.0 / sun.x };
    let inv_y = if step_y == 0.0 { 0.0 } else { 1.0 / sun.y };
    let inv_z = if step_z == 0.0 { 0.0 } else { 1.0 / sun.z };
    let cell_x = inv_x.abs();
    let cell_y = inv_y.abs();
    let cell_z = inv_z.abs();

    pixels.fill(0);
    for y in 1..(tile_edge - 1) {
        let t = bounds.minimum[1] + (y as f32 + 0.5) * dv;
        for x in 1..(tile_edge - 1) {
            let s = bounds.minimum[0] + (x as f32 + 0.5) * du;
            let origin_x = u.x * s + v.x * t + half;
            let origin_y = u.y * s + v.y * t + half;
            let origin_z = u.z * s + v.z * t + half;
            if (step_x == 0.0 && (origin_x < bounds.min_x || origin_x > bounds.max_x))
                || (step_y == 0.0 && (origin_y < bounds.min_y || origin_y > bounds.max_y))
                || (step_z == 0.0 && (origin_z < bounds.min_z || origin_z > bounds.max_z))
            {
                continue;
            }
            let ex0 = if step_x == 0.0 {
                f32::NEG_INFINITY
            } else {
                ((if step_x > 0.0 {
                    bounds.min_x
                } else {
                    bounds.max_x
                }) - origin_x)
                    * inv_x
            };
            let ey0 = if step_y == 0.0 {
                f32::NEG_INFINITY
            } else {
                ((if step_y > 0.0 {
                    bounds.min_y
                } else {
                    bounds.max_y
                }) - origin_y)
                    * inv_y
            };
            let ez0 = if step_z == 0.0 {
                f32::NEG_INFINITY
            } else {
                ((if step_z > 0.0 {
                    bounds.min_z
                } else {
                    bounds.max_z
                }) - origin_z)
                    * inv_z
            };
            let entry = start_depth.max(ex0).max(ey0).max(ez0);

            let ex1 = if step_x == 0.0 {
                f32::INFINITY
            } else {
                ((if step_x > 0.0 {
                    bounds.max_x
                } else {
                    bounds.min_x
                }) - origin_x)
                    * inv_x
            };
            let ey1 = if step_y == 0.0 {
                f32::INFINITY
            } else {
                ((if step_y > 0.0 {
                    bounds.max_y
                } else {
                    bounds.min_y
                }) - origin_y)
                    * inv_y
            };
            let ez1 = if step_z == 0.0 {
                f32::INFINITY
            } else {
                ((if step_z > 0.0 {
                    bounds.max_z
                } else {
                    bounds.min_z
                }) - origin_z)
                    * inv_z
            };
            let exit = depth_end.min(ex1).min(ey1).min(ez1);
            if exit <= entry {
                continue;
            }

            let mut next_x = distance_to_smoke_cell_face(origin_x + sun.x * exit, sun.x, inv_x);
            let mut next_y = distance_to_smoke_cell_face(origin_y + sun.y * exit, sun.y, inv_y);
            let mut next_z = distance_to_smoke_cell_face(origin_z + sun.z * exit, sun.z, inv_z);
            let mut depth = exit;
            // Traverse from the sun toward the first core voxel hit (`coreHitDensity = 0.025`).
            while depth > entry {
                if sample_smoke_trilinear(
                    core_grid,
                    origin_x + sun.x * depth,
                    origin_y + sun.y * depth,
                    origin_z + sun.z * depth,
                ) > SMOKE_PROJ_CORE_HIT_DENSITY
                {
                    break;
                }
                if next_x <= next_y && next_x <= next_z {
                    depth = exit - next_x;
                    next_x += cell_x;
                } else if next_y <= next_z {
                    depth = exit - next_y;
                    next_y += cell_y;
                } else {
                    depth = exit - next_z;
                    next_z += cell_z;
                }
            }
            if depth <= entry {
                continue;
            }

            // 4 expanded-field taps (`blockerTapCount = 4`, `blockerSampleStep = 1.5`).
            let mut density = 0.0_f32;
            for tap in 0..SMOKE_PROJ_BLOCKER_TAP_COUNT {
                let at = depth - tap as f32 * SMOKE_PROJ_BLOCKER_SAMPLE_STEP;
                if at < entry {
                    break;
                }
                density += sample_smoke_trilinear(
                    exp_slice,
                    origin_x + sun.x * at,
                    origin_y + sun.y * at,
                    origin_z + sun.z * at,
                );
            }
            let pixel = SMOKE_SHADOW_CHANNELS * (x + tile_edge * y);
            let weight = (SMOKE_PROJ_DENSITY_GAIN * density).min(1.0);
            pixels[pixel] = to_smoke_byte(weight);
            // Premultiply normalized blocker depth so empty texels do not pull the blocker forward.
            let norm_depth =
                ((depth + SMOKE_PROJ_BLOCKER_DEPTH_BIAS - start_depth) / depth_span).min(1.0);
            pixels[pixel + 1] = to_smoke_byte(weight * norm_depth);
        }
    }

    Some(SmokeVoxelShadowProjection {
        minimum: [
            bounds.minimum[0] * SMOKE_CELL_SIZE,
            bounds.minimum[1] * SMOKE_CELL_SIZE,
            bounds.minimum[2] * SMOKE_CELL_SIZE,
        ],
        inverse_span: [
            1.0 / (du * tile_edge as f32 * SMOKE_CELL_SIZE),
            1.0 / (dv * tile_edge as f32 * SMOKE_CELL_SIZE),
            1.0 / (depth_span * SMOKE_CELL_SIZE),
        ],
        shadow_density: bounds.shadow_density,
    })
}
