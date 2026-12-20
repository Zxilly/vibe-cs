use std::collections::VecDeque;

use glam::Vec3;

use super::{
    WorldDecalSystem,
    bvh::WorldCollisionBvh,
    clip_and_probes::{clip_decal_to_bvh, hash_f32, rotated_surface_tangent},
    types::{
        ClippedDecalEntry, DECAL_NORMAL_OFFSET, INFERNO_CELL_SIZE, INFERNO_FADE_SECONDS,
        MAX_BULLET_DECALS, MAX_BURN_DECALS, MAX_SCORCH_DECALS, ProjectedDecal, SurfaceMaterialKind,
    },
};

impl WorldDecalSystem {
    /// Projects a triangle-clipped POM bullet-hole decal onto map geometry along
    /// `start_world -> end_world` matching `08e0becc:worldDecals.ts::bulletMarks`.
    pub fn add_bullet_impact(
        &mut self,
        bvh: &WorldCollisionBvh,
        start_world: Vec3,
        end_world: Vec3,
        material_hint: Option<SurfaceMaterialKind>,
        _seed: u32,
    ) -> Option<ProjectedDecal> {
        let hit = bvh.bullet_surface(start_world, end_world)?;
        let mat = material_hint.unwrap_or(hit.material);
        if mat == SurfaceMaterialKind::Water {
            return None;
        }

        // Supersede repeated hits on the exact same quantized `(position/1, normal/0.5)` cell
        // (`08e0becc:worldDecals.ts::bulletMarks`).
        let supersede_key = (
            [
                hit.point.x.round() as i32,
                hit.point.y.round() as i32,
                hit.point.z.round() as i32,
            ],
            [
                (hit.normal.x * 2.0).round() as i32,
                (hit.normal.y * 2.0).round() as i32,
                (hit.normal.z * 2.0).round() as i32,
            ],
        );
        if !self.bullet_keys.insert(supersede_key) {
            return None;
        }

        let seed = content_seed(
            &[
                quantize(hit.point, 1.0),
                quantize(hit.normal, 2.0),
                [mat.decal_slot().to_bits(), 0, 0],
            ]
            .concat(),
        );
        let j = hash_f32(seed ^ 0x55);
        let angle = hash_f32(seed) * std::f32::consts::TAU;
        let tangent = rotated_surface_tangent(hit.normal, angle);
        let (half_width, half_height, opacity) = match mat {
            SurfaceMaterialKind::Concrete | SurfaceMaterialKind::Dirt => {
                // concrete1.vmat: 5.8 by 5.8 with half a unit of variance.
                let radius = 0.5 * (5.8 + j - 0.5);
                (radius, radius, 1.)
            }
            _ => {
                let base_w = if mat == SurfaceMaterialKind::Wood {
                    5.6
                } else {
                    3.5
                };
                (
                    f32::midpoint(base_w, j * 1.8),
                    f32::midpoint(3.1, j * 1.6),
                    0.88,
                )
            }
        };
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: mat.decal_slot(),
            opacity,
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
            [decal.slot, decal.opacity, 0.0, decal.variant],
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

    /// Projects a triangle-clipped HE grenade explosion scorch mark onto the floor below the blast
    /// (`08e0becc:worldDecals.ts::DECAL_CONFIG.scorchSize`, `scorchMaxFloorDrop = 36`).
    pub fn add_he_scorch(
        &mut self,
        bvh: &WorldCollisionBvh,
        blast_pos_world: Vec3,
        _radius: f32,
        _seed: u32,
    ) -> Option<ProjectedDecal> {
        let hit = bvh.ground_below(blast_pos_world, 3.0, 36.0)?;
        if hit.material == SurfaceMaterialKind::Water {
            return None;
        }
        let seed = content_seed(&quantize(blast_pos_world, 1.0));
        let j = hash_f32(seed ^ 0x33);
        // Exact `DECAL_CONFIG.scorchSize`: full `(58 + 18j) x (55 + 15j)`, opacity `0.65`.
        let half_width = f32::midpoint(58.0, 18.0 * j);
        let half_height = f32::midpoint(55.0, 15.0 * j);
        let tangent = rotated_surface_tangent(hit.normal, hash_f32(seed) * std::f32::consts::TAU);
        let decal = ProjectedDecal {
            center: hit.point + hit.normal * DECAL_NORMAL_OFFSET,
            normal: hit.normal,
            tangent,
            half_width,
            half_height,
            slot: 3.0,
            opacity: 0.65,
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
    /// grid (`half = 0.5*(37+14j) x 0.5*(38+12j)`, opacity `0.36`, 34s fade after extinguish,
    /// `infernoMaxFloorDrop = 20`).
    pub fn add_molotov_burn_cell(
        &mut self,
        bvh: &WorldCollisionBvh,
        pos_world: Vec3,
        _birth_sec: f32,
        extinguished_sec: Option<f32>,
        _seed: u32,
    ) -> Option<ProjectedDecal> {
        let cell_key = (
            (pos_world.x / INFERNO_CELL_SIZE).round() as i32,
            (pos_world.y / INFERNO_CELL_SIZE).round() as i32,
            (pos_world.z / INFERNO_CELL_SIZE).round() as i32,
        );
        if !self.burn_cells.insert(cell_key) {
            return None;
        }

        let hit = bvh.ground_below(pos_world, 3.0, 20.0)?;
        if hit.material == SurfaceMaterialKind::Water {
            return None;
        }
        let seed = content_seed(&quantize(pos_world, 1.0));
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

/// Decal variation seed hashed from quantized event content (never the caller's event index),
/// so incremental playback and a full round rebuild produce identical decals.
pub(super) fn content_seed(words: &[u32]) -> u32 {
    words.iter().fold(0x811C_9DC5, |hash: u32, &word| {
        (hash ^ word).wrapping_mul(0x0100_0193).rotate_left(13)
    })
}

/// Rounds `value * cells_per_unit` to integer cells, reinterpreted as hash words.
#[allow(clippy::cast_possible_truncation, reason = "map-sized integer cells")]
pub(super) fn quantize(value: Vec3, cells_per_unit: f32) -> [u32; 3] {
    (value * cells_per_unit)
        .round()
        .to_array()
        .map(|cell| u32::from_ne_bytes((cell as i32).to_ne_bytes()))
}

pub(super) fn push_ring<T>(ring: &mut VecDeque<T>, capacity: usize, item: T) {
    if ring.len() >= capacity {
        ring.pop_front();
    }
    ring.push_back(item);
}
