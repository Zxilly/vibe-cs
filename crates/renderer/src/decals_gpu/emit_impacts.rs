use std::collections::VecDeque;

use glam::Vec3;

use super::{
    WorldDecalSystem,
    bvh::WorldCollisionBvh,
    clip_and_probes::{clip_decal_to_bvh, hash_f32, rotated_surface_tangent},
    types::{
        ClippedDecalEntry, DECAL_NORMAL_OFFSET, INFERNO_CELL_SIZE, INFERNO_FADE_SECONDS,
        MAX_BULLET_DECALS, MAX_BURN_DECALS, MAX_SCORCH_DECALS, ProjectedDecal, SurfaceHit,
        SurfaceMaterialKind,
    },
};

impl WorldDecalSystem {
    /// Projects a triangle-clipped POM bullet-hole decal onto map geometry along
    /// `start_world -> end_world` matching `968dc392:worldDecals.ts::bulletMarks`.
    pub fn add_bullet_impact(
        &mut self,
        bvh: &WorldCollisionBvh,
        start_world: Vec3,
        end_world: Vec3,
        material_hint: Option<SurfaceMaterialKind>,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let delta = end_world - start_world;
        let len = delta.length();
        if len < 1e-3 {
            return None;
        }
        let dir = delta / len;
        let probe_start = end_world - dir * len.min(10.0);
        let probe_end = end_world + dir * 6.0;
        let hit = bvh.segment_cast(probe_start, probe_end)?;
        let mat = material_hint.unwrap_or(hit.material);
        if mat == SurfaceMaterialKind::Water {
            return None;
        }

        let j = hash_f32(seed ^ 0x55);
        let angle = hash_f32(seed) * std::f32::consts::TAU;
        let tangent = rotated_surface_tangent(hit.normal, angle);
        // Exact `968dc392:worldDecals.ts::DECAL_CONFIG.bulletSize`:
        // full width = (wood ? 5.6 : 3.5) + j * 1.8, full height = 3.1 + j * 1.6, opacity = 0.88.
        let base_w = if mat == SurfaceMaterialKind::Wood {
            5.6
        } else {
            3.5
        };
        let half_width = f32::midpoint(base_w, j * 1.8);
        let half_height = f32::midpoint(3.1, j * 1.6);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: mat.decal_slot(),
            opacity: 0.88,
            pom_or_wet: 1.0,
            variant: hash_f32(seed ^ 0xA5A5),
        };
        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            hit.point,
            hit.normal,
            tangent,
            half_width,
            half_height,
            false,
            [decal.slot, decal.opacity, decal.pom_or_wet, decal.variant],
            [0.0; 4],
            None,
        );
        if indices.is_empty() {
            return None;
        }
        push_ring(
            &mut self.bullet_ring,
            MAX_BULLET_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        if !self.rebuilding {
            self.dirty = true;
        }
        Some(decal)
    }

    /// Projects a triangle-clipped HE grenade explosion scorch mark onto nearby floor or wall
    /// geometry matching `968dc392:worldDecals.ts::DECAL_CONFIG.scorchSize`.
    pub fn add_he_scorch(
        &mut self,
        bvh: &WorldCollisionBvh,
        blast_pos_world: Vec3,
        radius: f32,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let hit = bvh
            .ground_below(blast_pos_world, 24.0, 128.0)
            .or_else(|| nearest_cardinal_hit(bvh, blast_pos_world, 96.0))?;
        if hit.material == SurfaceMaterialKind::Water {
            return None;
        }
        let j = hash_f32(seed ^ 0x33);
        // Exact `DECAL_CONFIG.scorchSize`: full `(58 + 18j) x (55 + 15j)`, opacity `0.65`.
        // Scale gently if caller passes a larger C4 blast radius (> 80).
        let blast_scale = if radius > 80.0 {
            (radius / 64.0).clamp(1.0, 1.5)
        } else {
            1.0
        };
        let half_width = f32::midpoint(58.0, 18.0 * j) * blast_scale;
        let half_height = f32::midpoint(55.0, 15.0 * j) * blast_scale;
        let tangent = rotated_surface_tangent(hit.normal, hash_f32(seed) * std::f32::consts::TAU);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: 3.0,
            opacity: 0.65,
            pom_or_wet: 0.0,
            variant: j,
        };
        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            hit.point,
            hit.normal,
            tangent,
            half_width,
            half_height,
            false,
            [decal.slot, decal.opacity, 0.0, decal.variant],
            [-1.0, 0.0, 0.0, 0.0],
            None,
        );
        if indices.is_empty() {
            return None;
        }
        push_ring(
            &mut self.scorch_ring,
            MAX_SCORCH_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        if !self.rebuilding {
            self.dirty = true;
        }
        Some(decal)
    }

    /// Projects a triangle-clipped per-cell Molotov/Incendiary burn mark snapped to CS2's 15u
    /// grid (`half = 0.5*(37+14j) x 0.5*(38+12j)`, opacity `0.36`, 34s fade after extinguish).
    pub fn add_molotov_burn_cell(
        &mut self,
        bvh: &WorldCollisionBvh,
        pos_world: Vec3,
        _birth_sec: f32,
        extinguished_sec: Option<f32>,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let cell_key = (
            (pos_world.x / INFERNO_CELL_SIZE).round() as i32,
            (pos_world.y / INFERNO_CELL_SIZE).round() as i32,
            (pos_world.z / INFERNO_CELL_SIZE).round() as i32,
        );
        if !self.burn_cells.insert(cell_key) {
            return None;
        }

        let hit = bvh.ground_below(pos_world, 16.0, 72.0)?;
        if hit.material == SurfaceMaterialKind::Water {
            return None;
        }
        let j = hash_f32(seed ^ 0x44);
        let half_width = f32::midpoint(37.0, 14.0 * j);
        let half_height = f32::midpoint(38.0, 12.0 * j);
        let tangent = rotated_surface_tangent(hit.normal, hash_f32(seed) * std::f32::consts::TAU);
        let ext_sec = extinguished_sec.unwrap_or(-1.0);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: 4.0,
            opacity: 0.36,
            pom_or_wet: 0.0,
            variant: j,
        };
        let (vertices, indices) = clip_decal_to_bvh(
            bvh,
            hit.point,
            hit.normal,
            tangent,
            half_width,
            half_height,
            false,
            [decal.slot, decal.opacity, 0.0, decal.variant],
            [ext_sec, INFERNO_FADE_SECONDS, 0.0, 0.0],
            None,
        );
        if indices.is_empty() {
            return None;
        }
        push_ring(
            &mut self.burn_ring,
            MAX_BURN_DECALS,
            ClippedDecalEntry {
                decal,
                vertices,
                indices,
            },
        );
        if !self.rebuilding {
            self.dirty = true;
        }
        Some(decal)
    }

    /// Projects a molotov / incendiary char burn decal onto the floor surface.
    pub fn add_molotov_scorch(
        &mut self,
        bvh: &WorldCollisionBvh,
        pos_world: Vec3,
        _radius: f32,
        seed: u32,
    ) -> Option<ProjectedDecal> {
        let now = self.decal_time_sec.unwrap_or(0.0);
        self.add_molotov_burn_cell(bvh, pos_world, now, Some(now + 7.0), seed)
    }
}

pub(super) fn push_ring<T>(ring: &mut VecDeque<T>, capacity: usize, item: T) {
    if ring.len() >= capacity {
        ring.pop_front();
    }
    ring.push_back(item);
}

fn nearest_cardinal_hit(bvh: &WorldCollisionBvh, origin: Vec3, radius: f32) -> Option<SurfaceHit> {
    let dirs = [
        Vec3::NEG_Y,
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Z,
        Vec3::NEG_Z,
        Vec3::Y,
    ];
    let mut best: Option<SurfaceHit> = None;
    for dir in dirs {
        if let Some(hit) = bvh.raycast(origin, dir, radius)
            && best.is_none_or(|b| hit.t < b.t)
        {
            best = Some(hit);
        }
    }
    best
}
