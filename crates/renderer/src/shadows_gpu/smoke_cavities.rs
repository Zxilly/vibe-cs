use glam::Vec3;

use crate::{
    camera::source_to_world,
    smoke_gpu::{SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SmokeBlastHole, SmokeBulletTunnel, SmokeVoxelRun},
};

#[derive(Debug, Clone, Copy)]
pub(super) struct SmokeVoxelBounds {
    pub(super) minimum: [f32; 3],
    pub(super) maximum: [f32; 3],
    pub(super) min_x: f32,
    pub(super) min_y: f32,
    pub(super) min_z: f32,
    pub(super) max_x: f32,
    pub(super) max_y: f32,
    pub(super) max_z: f32,
    pub(super) shadow_density: f32,
}

pub(super) fn fit_smoke_shadow_bounds(
    runs: &[SmokeVoxelRun],
    basis: [Vec3; 3],
) -> Option<SmokeVoxelBounds> {
    let edge = SMOKE_GRID_EDGE;
    let midpoint = (edge as f32 - 1.0) * 0.5;
    let mut minimum = [f32::INFINITY; 3];
    let mut maximum = [f32::NEG_INFINITY; 3];
    let mut min_x = edge;
    let mut min_y = edge;
    let mut min_z = edge;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut max_z = 0usize;
    let mut mass = 0.0_f32;
    let mut any = false;

    for run in runs {
        if run.length == 0 || run.density == 0 {
            continue;
        }
        any = true;
        mass += f32::from(run.length) * (f32::from(run.density) / 255.0);
        let start = usize::from(run.start);
        let end = (start + usize::from(run.length)).min(edge * edge * edge);
        let mut from = start;
        while from < end {
            let row = from / edge;
            let after_row = (row + 1) * edge;
            let to = end.min(after_row);
            let first_x = from % edge;
            let last_x = (to - 1) % edge;
            let y = row % edge;
            let z = row / edge;
            min_x = min_x.min(first_x);
            max_x = max_x.max(last_x + 1);
            min_y = min_y.min(y);
            max_y = max_y.max(y + 1);
            min_z = min_z.min(z);
            max_z = max_z.max(z + 1);
            let fy = y as f32 - midpoint;
            let fz = z as f32 - midpoint;
            let fx0 = first_x as f32 - midpoint;
            let fx1 = last_x as f32 - midpoint;
            for i in 0..3 {
                let axis = basis[i];
                let first = fx0 * axis.x + fy * axis.y + fz * axis.z;
                let last = fx1 * axis.x + fy * axis.y + fz * axis.z;
                minimum[i] = minimum[i].min(first).min(last);
                maximum[i] = maximum[i].max(first).max(last);
            }
            from = to;
        }
    }

    if !any {
        return None;
    }

    for i in 0..3 {
        let axis = basis[i];
        let reach = axis.x.abs() + axis.y.abs() + axis.z.abs();
        minimum[i] -= reach;
        maximum[i] += reach;
    }

    Some(SmokeVoxelBounds {
        minimum,
        maximum,
        min_x: (min_x as f32 - 0.5).max(0.0),
        min_y: (min_y as f32 - 0.5).max(0.0),
        min_z: (min_z as f32 - 0.5).max(0.0),
        max_x: (max_x as f32 + 0.5).min(edge as f32),
        max_y: (max_y as f32 + 0.5).min(edge as f32),
        max_z: (max_z as f32 + 0.5).min(edge as f32),
        shadow_density: mass,
    })
}

pub(super) fn fill_smoke_voxel_grid(grid: &mut [f32], runs: &[SmokeVoxelRun]) {
    grid.fill(0.0);
    let max_len = grid.len();
    for run in runs {
        if run.length == 0 || run.density == 0 {
            continue;
        }
        let start = usize::from(run.start).min(max_len);
        let end = (start + usize::from(run.length)).min(max_len);
        let val = f32::from(run.density);
        grid[start..end].fill(val);
    }
}

pub(super) fn smoothstep_f32(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = edge1 - edge0;
    if denom.abs() <= 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn smoke_volume_intersects_cavities(
    origin_source: [f32; 3],
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
) -> bool {
    if blast_holes.is_empty() && bullet_tunnels.is_empty() {
        return false;
    }
    let half_span = (SMOKE_GRID_EDGE as f32 * SMOKE_CELL_SIZE) * 0.5;
    let center_w = source_to_world(origin_source);
    let min_w = center_w - Vec3::splat(half_span);
    let max_w = center_w + Vec3::splat(half_span);

    for hole in blast_holes {
        if hole.carve_strength() <= 0.001 || hole.radius <= 0.5 {
            continue;
        }
        let clamped = hole.position_world.clamp(min_w, max_w);
        if clamped.distance_squared(hole.position_world) <= hole.radius * hole.radius {
            return true;
        }
    }
    for tunnel in bullet_tunnels {
        if tunnel.carve_strength() <= 0.001 || tunnel.radius <= 0.5 {
            continue;
        }
        let t_min = tunnel.start_world.min(tunnel.end_world) - Vec3::splat(tunnel.radius);
        let t_max = tunnel.start_world.max(tunnel.end_world) + Vec3::splat(tunnel.radius);
        if t_max.x >= min_w.x
            && t_min.x <= max_w.x
            && t_max.y >= min_w.y
            && t_min.y <= max_w.y
            && t_max.z >= min_w.z
            && t_min.z <= max_w.z
        {
            return true;
        }
    }
    false
}

pub(super) fn carve_cavities_in_smoke_grid(
    grid: &mut [f32],
    origin_source: [f32; 3],
    bounds: &SmokeVoxelBounds,
    blast_holes: &[SmokeBlastHole],
    bullet_tunnels: &[SmokeBulletTunnel],
) {
    if blast_holes.is_empty() && bullet_tunnels.is_empty() {
        return;
    }
    let edge = SMOKE_GRID_EDGE;
    let half = edge as f32 * 0.5;
    let z0 = (bounds.min_z.floor() as usize).min(edge);
    let z1 = (bounds.max_z.ceil() as usize).min(edge);
    let y0 = (bounds.min_y.floor() as usize).min(edge);
    let y1 = (bounds.max_y.ceil() as usize).min(edge);
    let x0 = (bounds.min_x.floor() as usize).min(edge);
    let x1 = (bounds.max_x.ceil() as usize).min(edge);

    for z in z0..z1 {
        let src_z = origin_source[2] + (z as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
        let z_off = z * edge * edge;
        for y in y0..y1 {
            let src_y = origin_source[1] + (y as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
            let zy_off = z_off + y * edge;
            for x in x0..x1 {
                let val = &mut grid[zy_off + x];
                if *val <= 0.0 {
                    continue;
                }
                let src_x = origin_source[0] + (x as f32 + 0.5 - half) * SMOKE_CELL_SIZE;
                let wp = source_to_world([src_x, src_y, src_z]);

                let mut keep = 1.0_f32;
                for hole in blast_holes {
                    let s = hole.carve_strength();
                    if s <= 0.001 || hole.radius <= 0.5 {
                        continue;
                    }
                    let dist = wp.distance(hole.position_world);
                    if dist < hole.radius {
                        let carve = smoothstep_f32(hole.radius, hole.radius * 0.35, dist) * s;
                        keep *= (1.0 - carve).max(0.0);
                    }
                }
                for tunnel in bullet_tunnels {
                    let s = tunnel.carve_strength();
                    if s <= 0.001 || tunnel.radius <= 0.5 {
                        continue;
                    }
                    let ab = tunnel.end_world - tunnel.start_world;
                    let ab_len2 = ab.length_squared().max(1e-6);
                    let t = ((wp - tunnel.start_world).dot(ab) / ab_len2).clamp(0.0, 1.0);
                    let closest = tunnel.start_world + ab * t;
                    let dist = wp.distance(closest);
                    if dist < tunnel.radius {
                        let carve = smoothstep_f32(tunnel.radius, tunnel.radius * 0.25, dist) * s;
                        keep *= (1.0 - carve).max(0.0);
                    }
                }
                *val *= keep;
            }
        }
    }
}
