//! Read-only CPU queries over active volumetric smoke clouds (shadow casters, fire bloom, density).

use glam::Vec3;

use crate::shadows_gpu::ShadowSmokeVoxelCaster;

use super::{
    VolumetricSmokeSystem,
    procedural::{dist_point_segment, smoothstep},
    types::{
        SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SmokeBloomSlot, SmokeShadowSphere, SmokeVoxelSnapshot,
    },
};

impl VolumetricSmokeSystem {
    /// Zero-copy borrowed shadow voxel casters backed by the dirty-tracked per-slot run cache.
    #[must_use]
    pub fn shadow_voxel_casters(&self) -> Vec<ShadowSmokeVoxelCaster<'_>> {
        self.active_clouds
            .iter()
            .filter_map(|c| {
                if c.opacity <= 0.01 {
                    return None;
                }
                let cached = self.slot_voxels[c.slot as usize].as_ref()?;
                if cached.core_runs.is_empty() {
                    return None;
                }
                Some(ShadowSmokeVoxelCaster {
                    id: c.id,
                    origin_source: c.origin_source,
                    opacity: c.opacity,
                    core_runs: &cached.core_runs,
                    expanded_runs: &cached.expanded_runs,
                    revision: cached.runs_revision,
                })
            })
            .collect()
    }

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

    /// Returns compact active smoke slot descriptors for `GroundFireSystem` smoke-occluded bloom
    /// transmission (`968dc392:fireBloomSmoke.ts`).
    #[must_use]
    pub fn smoke_slots_for_fire_bloom(&self) -> Vec<SmokeBloomSlot> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.01)
            .map(|c| SmokeBloomSlot {
                origin_world: c.origin_world,
                slot: c.slot,
                aabb_min: c.aabb_min,
                aabb_max: c.aabb_max,
                opacity: c.opacity,
                field_mix: c.field_mix,
            })
            .collect()
    }

    /// Returns world-space shadow spheres for active smokes so Wave 3 can feed them into `shadows_gpu`.
    #[must_use]
    pub fn active_shadow_spheres(&self) -> Vec<SmokeShadowSphere> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.02)
            .map(|c| {
                let center_world = (c.aabb_min + c.aabb_max) * 0.5;
                let half_ext = (c.aabb_max - c.aabb_min) * 0.5;
                let radius = half_ext
                    .x
                    .max(half_ext.y)
                    .max(half_ext.z)
                    .max(c.radius * 0.5);
                let growth = smoothstep(0.0, 1.2, c.age_sec);
                SmokeShadowSphere {
                    center_world,
                    radius,
                    density: (0.85 * growth * c.opacity).clamp(0.0, 1.0),
                    opacity: c.opacity,
                }
            })
            .collect()
    }

    /// Evaluates effective smoke density at a world-space point (accounting for HE blast holes and
    /// bullet tunnels). Used by `GroundFireSystem` to extinguish/dim fire inside smoke and by tests.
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
            let base = f32::from(cached.density_grid[idx]) / 255.0 * cloud.opacity;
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
            let dist = dist_point_segment(pos_world, tun.start_world, tun.end_world);
            let cavity = 1.0 - smoothstep(tun.radius * 0.35, tun.radius * 1.15, dist);
            keep *= 1.0 - cavity * s;
        }
        (total * keep).clamp(0.0, 1.0)
    }
}
