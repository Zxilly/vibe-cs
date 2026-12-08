//! Screen-space froxel cluster grid for baked local lights.
//!
//! Each frame [`LightClusterGrid::build`] bins the active lights' bounding spheres into a
//! `16x9x16` (x, y, log-depth) grid in the main camera's clip space. Every cell stores up to
//! [`CLUSTER_MAX_LIGHTS`] active-light slots packed as bytes (`0xFF` terminated) so the grid
//! fits in a single uniform buffer bound at `@binding(15)` of the lighting group.
//! `map_full.wgsl` / `actor_pbr.wgsl` evaluate only the lights listed in the fragment's cell.

use glam::{Mat4, Vec2, Vec3};

pub const CLUSTER_X: usize = 16;
pub const CLUSTER_Y: usize = 9;
pub const CLUSTER_Z: usize = 16;
pub const CLUSTER_COUNT: usize = CLUSTER_X * CLUSTER_Y * CLUSTER_Z;
/// Light slots per cluster cell (bytes packed into one `vec4<u32>`).
pub const CLUSTER_MAX_LIGHTS: usize = 16;
/// Clip-space `w` of the first depth-slice boundary; slice 0 spans `(0, CLUSTER_NEAR * k]`.
pub(super) const CLUSTER_NEAR: f32 = 4.0;
/// Clip-space `w` of the last depth slice boundary (further fragments clamp to the last slice).
pub(super) const CLUSTER_FAR: f32 = 8192.0;
const EMPTY_WORD: u32 = u32::MAX;
const EDGE_PAD: f32 = 1e-3;

/// `slice = floor(ln(w / near) * scale)`, shared with the WGSL lookup via `cluster_params.y`.
pub(super) fn cluster_depth_scale() -> f32 {
    CLUSTER_Z as f32 / (CLUSTER_FAR / CLUSTER_NEAR).ln()
}

fn depth_slice(w: f32) -> usize {
    let s = ((w / CLUSTER_NEAR).ln() * cluster_depth_scale()).floor();
    (s.max(0.0) as usize).min(CLUSTER_Z - 1)
}

fn tile(ndc: f32, n: usize) -> usize {
    let t = ((ndc.clamp(-1.0, 1.0) * 0.5 + 0.5) * n as f32).floor();
    (t.max(0.0) as usize).min(n - 1)
}

#[derive(Debug)]
/// CPU-side cluster grid mirrored into the `light_clusters` uniform buffer.
pub struct LightClusterGrid {
    pub cells: Vec<[u32; 4]>,
    counts: Vec<u8>,
}

impl Default for LightClusterGrid {
    fn default() -> Self {
        Self { cells: vec![[EMPTY_WORD; 4]; CLUSTER_COUNT], counts: vec![0; CLUSTER_COUNT] }
    }
}

impl LightClusterGrid {
    /// Rebuilds the grid from `(slot, center, radius)` spheres. Slots must be < 255 and are
    /// inserted in priority order, so a saturated cell keeps the highest-priority lights.
    pub fn build(&mut self, view_proj: Mat4, lights: impl Iterator<Item = (usize, Vec3, f32)>) {
        self.cells.fill([EMPTY_WORD; 4]);
        self.counts.fill(0);
        for (slot, center, radius) in lights {
            self.insert(view_proj, slot as u8, center, radius);
        }
    }

    /// Light slots stored in cell `(x, y, z)` (test/debug helper).
    pub fn cell_lights(&self, x: usize, y: usize, z: usize) -> Vec<u8> {
        let idx = (z * CLUSTER_Y + y) * CLUSTER_X + x;
        (0..self.counts[idx] as usize)
            .map(|k| ((self.cells[idx][k >> 2] >> ((k & 3) * 8)) & 0xFF) as u8)
            .collect()
    }

    fn insert(&mut self, view_proj: Mat4, slot: u8, center: Vec3, radius: f32) {
        let row3 = view_proj.row(3);
        let w_c = row3.dot(center.extend(1.0));
        let w_r = radius * row3.truncate().length();
        let w_hi = (w_c + w_r) * (1.0 + EDGE_PAD);
        if w_hi <= 0.0 {
            return;
        }
        let w_lo = ((w_c - w_r) * (1.0 - EDGE_PAD)).max(1e-4);
        let (z0, z1) = (depth_slice(w_lo), depth_slice(w_hi));

        // Conservative screen bounds: perspective image of the sphere's AABB corners.
        let mut lo = Vec2::splat(f32::INFINITY);
        let mut hi = Vec2::splat(f32::NEG_INFINITY);
        let mut crosses_eye = false;
        for c in 0..8u32 {
            let sign = Vec3::new(
                if c & 1 == 0 { -1.0 } else { 1.0 },
                if c & 2 == 0 { -1.0 } else { 1.0 },
                if c & 4 == 0 { -1.0 } else { 1.0 },
            );
            let clip = view_proj * (center + sign * radius).extend(1.0);
            if clip.w <= 1e-4 {
                crosses_eye = true;
                break;
            }
            let ndc = Vec2::new(clip.x, clip.y) / clip.w;
            lo = lo.min(ndc);
            hi = hi.max(ndc);
        }
        if crosses_eye {
            lo = Vec2::splat(-1.0);
            hi = Vec2::splat(1.0);
        } else if hi.x < -1.0 || lo.x > 1.0 || hi.y < -1.0 || lo.y > 1.0 {
            return;
        }
        let (x0, x1) = (tile(lo.x - EDGE_PAD, CLUSTER_X), tile(hi.x + EDGE_PAD, CLUSTER_X));
        let (y0, y1) = (tile(lo.y - EDGE_PAD, CLUSTER_Y), tile(hi.y + EDGE_PAD, CLUSTER_Y));
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let idx = (z * CLUSTER_Y + y) * CLUSTER_X + x;
                    let k = self.counts[idx] as usize;
                    if k >= CLUSTER_MAX_LIGHTS {
                        continue;
                    }
                    let shift = (k & 3) * 8;
                    let word = &mut self.cells[idx][k >> 2];
                    *word = (*word & !(0xFF << shift)) | (u32::from(slot) << shift);
                    self.counts[idx] += 1;
                }
            }
        }
    }
}
