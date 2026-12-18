use std::ops::Range;

use glam::{Mat4, Vec3, Vec4};
use vibe_cs_source_assets::{NativeBatch, NativeVisibility, NativeVisibilityRun};

use crate::camera::source_to_world;

// 鈹€鈹€ PVS Octree + Frustum + Clip-Plane + Distance-Fade Visibility Culler 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

#[derive(Debug, Clone, Copy)]
struct WorldAabb {
    min: Vec3,
    max: Vec3,
}

impl WorldAabb {
    fn from_source_bounds(min_src: [f32; 3], max_src: [f32; 3]) -> Self {
        let a = source_to_world(min_src);
        let b = source_to_world(max_src);
        let lo = a.min(b);
        let hi = a.max(b);
        let extent = lo.length().max(hi.length());
        let pad = 0.01 + extent * 1e-6;
        Self {
            min: lo - Vec3::splat(pad),
            max: hi + Vec3::splat(pad),
        }
    }

    fn intersects_frustum(&self, planes: &[Vec4; 6]) -> bool {
        for p in planes {
            let x = if p.x >= 0.0 { self.max.x } else { self.min.x };
            let y = if p.y >= 0.0 { self.max.y } else { self.min.y };
            let z = if p.z >= 0.0 { self.max.z } else { self.min.z };
            if p.x * x + p.y * y + p.z * z + p.w < 0.0 {
                return false;
            }
        }
        true
    }

    fn intersects_clip_plane(&self, plane: [f32; 4]) -> bool {
        let x = if plane[0] >= 0.0 {
            self.max.x
        } else {
            self.min.x
        };
        let y = if plane[1] >= 0.0 {
            self.max.y
        } else {
            self.min.y
        };
        let z = if plane[2] >= 0.0 {
            self.max.z
        } else {
            self.min.z
        };
        plane[0] * x + plane[1] * y + plane[2] * z + plane[3] >= 0.0
    }
}

#[derive(Debug, Clone)]
struct SectionBounds {
    start: u32,
    count: u32,
    bounds: WorldAabb,
}

#[derive(Debug, Clone)]
struct DistanceFade {
    origin_world: Vec3,
    start: f32,
    end: f32,
}

#[derive(Debug, Clone)]
struct BatchCullEntry {
    bounds: WorldAabb,
    total_indices: u32,
    sections: Vec<SectionBounds>,
    visibility_runs: Vec<NativeVisibilityRun>,
    fade: Option<DistanceFade>,
}

/// Per-batch visibility result produced by [`MapVisibilityCuller::cull`].
#[derive(Debug, Clone)]
pub struct BatchVisibilityResult {
    pub visible: bool,
    pub fade_opacity: f32,
    pub used_pvs: bool,
    pub index_ranges: Vec<Range<u32>>,
}

/// Source 2 VXVS octree PVS + frustum + cutaway clip-plane + distance-fade visibility culler.
#[derive(Debug)]
pub struct MapVisibilityCuller {
    visibility: Option<NativeVisibility>,
    entries: Vec<BatchCullEntry>,
    world_bounds: WorldAabb,
    union_row: Vec<u8>,
    last_node: Option<usize>,
    last_bit: Option<usize>,
    cached_row_valid: bool,
    cached_sky_visible: bool,
    sky_visible: bool,
    results: Vec<BatchVisibilityResult>,
}

impl MapVisibilityCuller {
    pub fn new(visibility: Option<NativeVisibility>, batches: &[NativeBatch]) -> Self {
        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        let mut entries = Vec::with_capacity(batches.len());

        for batch in batches {
            let mut bmin = Vec3::splat(f32::INFINITY);
            let mut bmax = Vec3::splat(f32::NEG_INFINITY);
            for &pos in &batch.positions {
                let wp = source_to_world(pos);
                bmin = bmin.min(wp);
                bmax = bmax.max(wp);
            }
            if !bmin.is_finite() {
                bmin = Vec3::ZERO;
                bmax = Vec3::ZERO;
            }
            world_min = world_min.min(bmin);
            world_max = world_max.max(bmax);

            let extent = bmin.length().max(bmax.length());
            let pad = 0.01 + extent * 1e-6;
            let bounds = WorldAabb {
                min: bmin - Vec3::splat(pad),
                max: bmax + Vec3::splat(pad),
            };

            let mut start = 0u32;
            let mut sections = Vec::with_capacity(batch.sections.len().max(1));
            for s in &batch.sections {
                let count = s.index_count as u32;
                sections.push(SectionBounds {
                    start,
                    count,
                    bounds: WorldAabb::from_source_bounds(s.min, s.max),
                });
                start += count;
            }
            if sections.is_empty() && !batch.visibility_runs.is_empty() {
                sections.push(SectionBounds {
                    start: 0,
                    count: batch.indices.len() as u32,
                    bounds,
                });
            }

            let fade = batch.distance_fade.map(|df| DistanceFade {
                origin_world: source_to_world([df[0], df[1], df[2]]),
                start: df[3],
                end: df[4],
            });

            entries.push(BatchCullEntry {
                bounds,
                total_indices: batch.indices.len() as u32,
                sections,
                visibility_runs: batch.visibility_runs.clone(),
                fade,
            });
        }

        if !world_min.is_finite() {
            world_min = Vec3::ZERO;
            world_max = Vec3::ZERO;
        }
        let row_bytes = visibility.as_ref().map_or(0, |v| v.row_bytes);
        let results = entries
            .iter()
            .map(|e| BatchVisibilityResult {
                visible: e.total_indices > 0,
                fade_opacity: 1.0,
                used_pvs: false,
                index_ranges: if e.total_indices > 0 {
                    std::iter::once(0..e.total_indices).collect()
                } else {
                    Vec::new()
                },
            })
            .collect();

        Self {
            visibility,
            entries,
            world_bounds: WorldAabb {
                min: world_min,
                max: world_max,
            },
            union_row: vec![0u8; row_bytes],
            last_node: None,
            last_bit: None,
            cached_row_valid: false,
            cached_sky_visible: true,
            sky_visible: true,
            results,
        }
    }

    /// Queries the VXVS octree for the PVS cluster bitset row visible from `source_pos` (Z-up).
    pub fn query_pvs(&mut self, source_pos: [f32; 3]) -> Option<&[u8]> {
        let vis = self.visibility.as_ref()?;
        if vis.nodes.is_empty() || vis.row_bytes == 0 {
            return None;
        }
        let [x, y, z] = source_pos;
        if !(x >= vis.min[0]
            && x <= vis.max[0]
            && y >= vis.min[1]
            && y <= vis.max[1]
            && z >= vis.min[2]
            && z <= vis.max[2])
        {
            return None;
        }

        let mut lo = vis.min;
        let mut hi = vis.max;
        let octant = |lo: &mut [f32; 3], hi: &mut [f32; 3]| -> usize {
            let mut child = 0usize;
            for axis in 0..3 {
                let mid = f32::midpoint(lo[axis], hi[axis]);
                if source_pos[axis] > mid {
                    child |= 1 << axis;
                    lo[axis] = mid;
                } else {
                    hi[axis] = mid;
                }
            }
            child
        };

        let mut node = 0usize;
        let mut first = vis.nodes[0][0];
        while (first & 1) == 0 {
            node = (first >> 1) as usize + octant(&mut lo, &mut hi);
            let n = vis.nodes.get(node)?;
            first = n[0];
        }
        let region_count = (vis.nodes[node][1] & 0xff) as usize;
        if region_count == 0 {
            return None;
        }
        let coarse = octant(&mut lo, &mut hi);
        let fine = octant(&mut lo, &mut hi);
        let bit = (coarse & 1) * 2
            + (coarse & 2) * 4
            + (coarse & 4) * 8
            + (fine & 1)
            + (fine & 2) * 2
            + (fine & 4) * 4;

        if self.last_node == Some(node) && self.last_bit == Some(bit) {
            return self.cached_row_valid.then_some(self.union_row.as_slice());
        }
        self.last_node = Some(node);
        self.last_bit = Some(bit);
        self.union_row.fill(0);
        let mut any_cluster = false;
        let mut sky_sees_camera = false;
        let sky_row = vis
            .rows
            .get(vis.sky_cluster * vis.row_bytes..(vis.sky_cluster + 1) * vis.row_bytes);

        let region_start = (first >> 1) as usize;
        for r_idx in region_start..region_start + region_count {
            let Some(&reg) = vis.regions.get(r_idx) else {
                break;
            };
            let mask_idx = (reg[1] >> 8) as usize;
            let Some(&mask_bits) = vis.masks.get(mask_idx) else {
                continue;
            };
            if (mask_bits & (1u64 << bit)) == 0 {
                continue;
            }
            let cluster = (reg[0] & 0x7fff) as usize;
            let row_off = cluster * vis.row_bytes;
            let Some(src_row) = vis.rows.get(row_off..row_off + vis.row_bytes) else {
                continue;
            };
            for (dst, &src) in self.union_row.iter_mut().zip(src_row) {
                *dst |= src;
            }
            sky_sees_camera |= sky_row.and_then(|row| row_bit(row, cluster)) == Some(true);
            any_cluster = true;
        }

        self.cached_row_valid = any_cluster;
        // Sky-cluster PVS: hidden only when neither the camera clusters' rows reference the sky
        // cluster nor the sky cluster's row references a camera cluster. Cluster 0 (always
        // visible) and out-of-range indices conservatively keep the 3D skybox visible.
        self.cached_sky_visible = !any_cluster
            || vis.sky_cluster == 0
            || row_bit(&self.union_row, vis.sky_cluster) != Some(false)
            || sky_sees_camera;
        any_cluster.then_some(self.union_row.as_slice())
    }

    /// Whether the 3D skybox is visible from the last culled camera position. Falls back to
    /// visible when PVS data is absent, the camera is outside every cluster, or cutaway is active.
    #[must_use]
    pub fn sky_visible(&self) -> bool {
        self.sky_visible
    }

    /// Returns the most recently computed visibility results without cloning.
    #[must_use]
    pub fn last_results(&self) -> &[BatchVisibilityResult] {
        &self.results
    }

    /// Evaluates visibility for all batches, returning merged contiguous visible index ranges per batch.
    pub fn cull(
        &mut self,
        view_proj: Mat4,
        camera_world: Vec3,
        clip_plane: Option<[f32; 4]>,
    ) -> &[BatchVisibilityResult] {
        let frustum = extract_frustum_planes(view_proj);

        // Disable PVS when cutaway clip plane actively cuts the world (matches `mapSceneVisibility.ts`).
        let cutaway_active = clip_plane.is_some_and(|p| {
            let x = if p[0] < 0.0 {
                self.world_bounds.max.x
            } else {
                self.world_bounds.min.x
            };
            let y = if p[1] < 0.0 {
                self.world_bounds.max.y
            } else {
                self.world_bounds.min.y
            };
            let z = if p[2] < 0.0 {
                self.world_bounds.max.z
            } else {
                self.world_bounds.min.z
            };
            p[0] * x + p[1] * y + p[2] * z + p[3] < 0.0
        });

        let cam_src = [camera_world.x, -camera_world.z, camera_world.y];
        let has_pvs = !cutaway_active && self.query_pvs(cam_src).is_some();
        self.sky_visible = !has_pvs || self.cached_sky_visible;
        let pvs_row: Option<&[u8]> = if has_pvs {
            Some(self.union_row.as_slice())
        } else {
            None
        };
        let memberships: &[u16] = self
            .visibility
            .as_ref()
            .map_or(&[], |v| v.memberships.as_slice());

        let box_visible = |b: &WorldAabb| -> bool {
            if !b.intersects_frustum(&frustum) {
                return false;
            }
            clip_plane.is_none_or(|p| b.intersects_clip_plane(p))
        };

        for (entry, out) in self.entries.iter().zip(self.results.iter_mut()) {
            out.index_ranges.clear();
            out.used_pvs = pvs_row.is_some();

            let mut fade_op = 1.0f32;
            if let Some(fade) = &entry.fade {
                let d = fade.origin_world.distance(camera_world);
                fade_op = if d >= fade.end {
                    0.0
                } else if d <= fade.start {
                    1.0
                } else {
                    (fade.end - d) / (fade.end - fade.start).max(1e-4)
                };
            }
            out.fade_opacity = fade_op;

            if fade_op <= 0.0 || entry.total_indices == 0 || !box_visible(&entry.bounds) {
                out.visible = false;
                continue;
            }

            if entry.sections.is_empty() {
                out.visible = true;
                out.index_ranges.push(0..entry.total_indices);
                continue;
            }

            let mut run_idx = 0usize;
            for section in &entry.sections {
                if !box_visible(&section.bounds) {
                    continue;
                }
                let sec_end = section.start + section.count;
                let Some(row) = pvs_row.filter(|_| !entry.visibility_runs.is_empty()) else {
                    append_merged_range(&mut out.index_ranges, section.start, sec_end);
                    continue;
                };

                while entry
                    .visibility_runs
                    .get(run_idx)
                    .is_some_and(|r| r.end_index <= section.start)
                {
                    run_idx += 1;
                }
                let mut cursor = section.start;
                while cursor < sec_end {
                    let Some(run) = entry.visibility_runs.get(run_idx) else {
                        append_merged_range(&mut out.index_ranges, cursor, sec_end);
                        break;
                    };
                    let next = run.end_index.min(sec_end);
                    if in_pvs(
                        row,
                        memberships,
                        run.membership_offset as usize,
                        run.membership_count as usize,
                    ) {
                        append_merged_range(&mut out.index_ranges, cursor, next);
                    }
                    if next == run.end_index {
                        run_idx += 1;
                    }
                    cursor = next;
                }
            }
            out.visible = !out.index_ranges.is_empty();
        }

        &self.results
    }
}

const MAX_COALESCE_GAP_INDICES: u32 = 96;

fn append_merged_range(ranges: &mut Vec<Range<u32>>, start: u32, end: u32) {
    if start >= end {
        return;
    }
    // Bridge tiny culled gaps (<= 32 triangles): one larger draw beats many tiny draws.
    if let Some(last) = ranges.last_mut()
        && last.end <= start
        && start - last.end <= MAX_COALESCE_GAP_INDICES
    {
        last.end = end;
    } else {
        ranges.push(start..end);
    }
}

fn in_pvs(row: &[u8], memberships: &[u16], start: usize, count: usize) -> bool {
    if count == 0 {
        return true;
    }
    for &cluster in memberships.iter().skip(start).take(count) {
        let c = usize::from(cluster);
        if c == 0 {
            return true;
        }
        if let Some(&byte) = row.get(c >> 3)
            && (byte & (1u8 << (c & 7))) != 0
        {
            return true;
        }
    }
    false
}

/// Extracts 6 normalized inward-facing frustum planes from a wgpu `[0, 1]` depth clip `view_proj`.
#[must_use]
/// Reads bit `index` of a PVS cluster row; `None` when the index lies outside the row.
fn row_bit(row: &[u8], index: usize) -> Option<bool> {
    row.get(index >> 3)
        .map(|&byte| byte & (1u8 << (index & 7)) != 0)
}

pub fn extract_frustum_planes(view_proj: Mat4) -> [Vec4; 6] {
    let r0 = view_proj.row(0);
    let r1 = view_proj.row(1);
    let r2 = view_proj.row(2);
    let r3 = view_proj.row(3);
    let norm = |p: Vec4| -> Vec4 {
        let len = p.truncate().length();
        if len > 1e-6 { p / len } else { p }
    };
    [
        norm(r3 + r0), // left
        norm(r3 - r0), // right
        norm(r3 + r1), // bottom
        norm(r3 - r1), // top
        norm(r2),      // near (z >= 0 in wgpu)
        norm(r3 - r2), // far  (z <= w)
    ]
}
