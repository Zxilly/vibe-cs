//! CPU queries over the current smoke fields for density and diagnostics.

use glam::Vec3;

use super::{
    VolumetricSmokeSystem,
    procedural::{dist_point_segment, smoothstep},
    types::{SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SMOKE_SPAN, SmokeVoxelSnapshot},
};

impl VolumetricSmokeSystem {
    /// Returns real per-cloud 32³ voxel occupancy snapshots for diagnostics and tests.
    #[must_use]
    pub fn voxel_grid_snapshot(&self) -> Vec<SmokeVoxelSnapshot> {
        self.active_clouds
            .iter()
            .filter_map(|c| {
                if c.opacity <= 0.01 {
                    return None;
                }
                let cached = self.slot_voxels[c.slot as usize].as_ref()?;
                Some(SmokeVoxelSnapshot {
                    slot: c.slot,
                    origin_world: c.origin_world,
                    aabb_min: c.aabb_min,
                    aabb_max: c.aabb_max,
                    radius: c.radius,
                    opacity: c.opacity,
                    field_mix: c.field_mix,
                    age_sec: c.age_sec,
                    density_grid: cached.density_grid.clone(),
                    core_grid: cached.core_grid.clone(),
                })
            })
            .collect()
    }

    /// Evaluates effective smoke density at a world-space point (accounting for HE blast holes and
    /// bullet tunnels).
    #[must_use]
    pub fn density_at_world(&self, pos_world: Vec3) -> f32 {
        let mut total = 0.0_f32;
        for cloud in &self.active_clouds {
            if pos_world.x < cloud.aabb_min.x
                || pos_world.y < cloud.aabb_min.y
                || pos_world.z < cloud.aabb_min.z
                || pos_world.x > cloud.aabb_max.x
                || pos_world.y > cloud.aabb_max.y
                || pos_world.z > cloud.aabb_max.z
            {
                continue;
            }
            let Some(cached) = self.slot_voxels[cloud.slot as usize].as_ref() else {
                continue;
            };
            let rel = pos_world - cloud.origin_world;
            // Renderer Y-up -> Source Z-up.
            let sx = rel.x / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            let sy = -rel.z / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            let sz = rel.y / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            if sx < 0.0
                || sy < 0.0
                || sz < 0.0
                || sx >= SMOKE_GRID_EDGE as f32
                || sy >= SMOKE_GRID_EDGE as f32
                || sz >= SMOKE_GRID_EDGE as f32
            {
                continue;
            }
            let idx =
                (sx as usize) + SMOKE_GRID_EDGE * ((sy as usize) + SMOKE_GRID_EDGE * (sz as usize));
            let [inner, outer] = cloud.reveal;
            let radius = (rel * Vec3::new(1.0, 1.2, 1.0)).length() / SMOKE_SPAN;
            let reveal = if inner < outer {
                1.0 - smoothstep(inner, outer, radius)
            } else {
                inner
            };
            let base = f32::from(cached.density_grid[idx]) / 255.0 * cloud.opacity * reveal;
            total = total.max(base);
        }
        if total <= 0.0 {
            return 0.0;
        }

        // Apply active HE blast holes and bullet ray tunnels.
        let mut keep = 1.0_f32;
        for hole in &self.blast_holes {
            let s = hole.carve_strength();
            if s <= 0.001 {
                continue;
            }
            keep *= super::he_cavity_keep((pos_world - hole.position_world).length(), s);
        }
        for tun in &self.bullet_tunnels {
            let s = tun.carve_strength();
            if s <= 0.001 {
                continue;
            }
            let (start, tip) = tun.segment_world();
            let dist = dist_point_segment(pos_world, start, tip);
            let cavity = 1.0 - smoothstep(tun.radius * 0.35, tun.radius * 1.15, dist);
            keep *= 1.0 - cavity * s;
        }
        (total * keep).clamp(0.0, 1.0)
    }
}
