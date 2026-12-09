use std::{ops::ControlFlow, sync::Arc};

use glam::{BVec3, Vec3};
use vibe_cs_source_assets::{NativeAlphaMode, NativeMapScene};

use super::types::{BVH_LEAF_TRIS, CollisionTriangle, SurfaceHit, SurfaceMaterialKind};
use crate::camera::source_to_world;

#[derive(Debug, Clone)]
struct BvhNode {
    bmin: Vec3,
    bmax: Vec3,
    /// If `count > 0`, leaf range `start..start+count` in `triangles`; otherwise `start` is left child index and `start+1` is right child.
    start: u32,
    count: u32,
}

/// Fast lightweight BVH spatial index over static map geometry for decal projection,
/// fire climbing/landing, and 60Hz/90Hz rigid-body physics bounces.
#[derive(Debug, Clone, Default)]
pub struct WorldCollisionBvh(Arc<BvhStorage>);

#[derive(Debug, Default)]
struct BvhStorage {
    triangles: Vec<CollisionTriangle>,
    nodes: Vec<BvhNode>,
}

impl WorldCollisionBvh {
    /// Builds a collision BVH directly from [`NativeMapScene`] static solid triangles.
    #[must_use]
    pub fn from_map_scene(scene: &NativeMapScene) -> Self {
        let mut tris = Vec::new();
        for batch in &scene.batches {
            if batch.overlay {
                continue;
            }
            let Some(mat) = scene.materials.get(batch.material) else {
                continue;
            };
            let surf_mat = SurfaceMaterialKind::from_native_material(mat);
            if surf_mat == SurfaceMaterialKind::Water
                || (mat.alpha != NativeAlphaMode::Opaque && surf_mat != SurfaceMaterialKind::Glass)
            {
                continue;
            }
            for tri in batch.indices.as_chunks::<3>().0 {
                let (Some(&pa), Some(&pb), Some(&pc)) = (
                    batch.positions.get(tri[0] as usize),
                    batch.positions.get(tri[1] as usize),
                    batch.positions.get(tri[2] as usize),
                ) else {
                    continue;
                };
                let a = source_to_world(pa);
                let b = source_to_world(pb);
                let c = source_to_world(pc);
                let cross = (b - a).cross(c - a);
                if cross.length_squared() <= 1e-4 {
                    continue;
                }
                tris.push(CollisionTriangle {
                    a,
                    b,
                    c,
                    normal: cross.normalize(),
                    two_sided: mat.two_sided,
                    material: surf_mat,
                });
            }
        }
        Self::from_triangles(tris)
    }

    /// Builds a BVH from an arbitrary list of world-space collision triangles.
    #[must_use]
    pub fn from_triangles(mut triangles: Vec<CollisionTriangle>) -> Self {
        if triangles.is_empty() {
            return Self::default();
        }
        let mut nodes = Vec::with_capacity(triangles.len() / 2 + 1);
        let len = triangles.len();
        nodes.push(BvhNode {
            bmin: Vec3::ZERO,
            bmax: Vec3::ZERO,
            start: 0,
            count: 0,
        });
        build_bvh_into(&mut triangles, &mut nodes, 0, 0, len);
        Self(Arc::new(BvhStorage { triangles, nodes }))
    }

    /// Number of indexed collision triangles.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.0.triangles.len()
    }

    /// Whether the BVH contains no triangles.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.triangles.is_empty()
    }

    /// Casts a world-space ray from `origin` along unit `dir` up to `max_dist`.
    #[must_use]
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<SurfaceHit> {
        let BvhStorage { nodes, triangles } = self.0.as_ref();
        if nodes.is_empty() || max_dist <= 0.0 {
            return None;
        }
        let dir = dir.normalize_or_zero();
        if dir.length_squared() < 0.5 {
            return None;
        }
        let parallel = dir.cmpeq(Vec3::ZERO);
        let inv_dir = Vec3::select(parallel, Vec3::ONE, dir).recip();

        let mut best_t = max_dist;
        let mut best_hit: Option<SurfaceHit> = None;

        let mut stack = [0usize; 64];
        let mut sp = 0usize;
        stack[sp] = 0;
        sp += 1;

        while sp > 0 {
            sp -= 1;
            let node_idx = stack[sp];
            let node = &nodes[node_idx];
            if !ray_aabb_hit(origin, inv_dir, parallel, node.bmin, node.bmax, best_t) {
                continue;
            }
            if node.count > 0 {
                let start = node.start as usize;
                let end = start + node.count as usize;
                for tri in &triangles[start..end] {
                    if let Some((t, normal)) = intersect_triangle(origin, dir, tri, best_t) {
                        best_t = t;
                        best_hit = Some(SurfaceHit {
                            point: origin + dir * t,
                            normal,
                            t,
                            material: tri.material,
                        });
                    }
                }
            } else {
                let left = node.start as usize;
                let right = left + 1;
                if sp + 2 <= stack.len() {
                    stack[sp] = right;
                    stack[sp + 1] = left;
                    sp += 2;
                }
            }
        }
        best_hit
    }

    /// Traces a finite world-space segment from `from` to `to`.
    #[must_use]
    pub fn segment_cast(&self, from: Vec3, to: Vec3) -> Option<SurfaceHit> {
        let delta = to - from;
        let len = delta.length();
        if len <= 1e-4 {
            return None;
        }
        self.raycast(from, delta / len, len.next_up())
    }

    /// Probes downward (`-Y`) from `pos + Y * lift` up to `max_drop` to find walkable ground.
    #[must_use]
    pub fn ground_below(&self, pos: Vec3, lift: f32, max_drop: f32) -> Option<SurfaceHit> {
        let origin = pos + Vec3::Y * lift;
        let hit = self.raycast(origin, Vec3::NEG_Y, lift + max_drop)?;
        (hit.normal.y >= 0.65).then_some(hit)
    }

    /// Visits every indexed collision triangle whose AABB overlaps `[min, max]`.
    ///
    /// Matches `968dc392:worldDecals.ts::MapDecalSurface::visitTriangles` so decals can clip
    /// accurately to coplanar receiver geometry without overhanging stair risers or ledges.
    pub fn visit_triangles<F>(&self, min: Vec3, max: Vec3, mut f: F)
    where
        F: FnMut(&CollisionTriangle),
    {
        let _ = self.try_visit_triangles(min, max, |tri| {
            f(tri);
            ControlFlow::Continue(())
        });
    }

    /// Returns up to 4096 structural triangles whose bounds overlap a Source Z-up AABB.
    /// Slivers under 4 square units (trim bevels, bolts) cannot support a capsule and are
    /// dropped; when capped, the largest triangles win, ties keeping traversal order.
    /// Both the query bounds and returned vertices use Source coordinates.
    #[must_use]
    pub fn triangles_in_aabb(&self, min: [f32; 3], max: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
        const MAX_LOCAL_TRIANGLES: usize = 4096;
        const MIN_DOUBLE_AREA: f32 = 2.0 * 4.0;
        let mut triangles = Vec::new();
        // Source Y becomes negative world Z, exchanging the lower and upper bounds.
        let world_min = source_to_world([min[0], max[1], min[2]]);
        let world_max = source_to_world([max[0], min[1], max[2]]);
        if !world_min.cmple(world_max).all() {
            return Vec::new();
        }
        self.visit_triangles(world_min, world_max, |tri| {
            let double_area = (tri.b - tri.a).cross(tri.c - tri.a).length();
            if double_area >= MIN_DOUBLE_AREA {
                triangles.push((double_area, [tri.a, tri.b, tri.c].map(|v| [v.x, -v.z, v.y])));
            }
        });
        if triangles.len() > MAX_LOCAL_TRIANGLES {
            triangles.sort_by(|a, b| b.0.total_cmp(&a.0));
            triangles.truncate(MAX_LOCAL_TRIANGLES);
        }
        triangles.into_iter().map(|(_, tri)| tri).collect()
    }

    fn try_visit_triangles(
        &self,
        min: Vec3,
        max: Vec3,
        mut f: impl FnMut(&CollisionTriangle) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let BvhStorage { nodes, triangles } = self.0.as_ref();
        if nodes.is_empty() {
            return ControlFlow::Continue(());
        }
        let mut stack = [0usize; 64];
        let mut sp = 0usize;
        stack[sp] = 0;
        sp += 1;

        while sp > 0 {
            sp -= 1;
            let node = &nodes[stack[sp]];
            if !aabb_intersects(node.bmin, node.bmax, min, max) {
                continue;
            }
            if node.count > 0 {
                let start = node.start as usize;
                let end = start + node.count as usize;
                for tri in &triangles[start..end] {
                    let (tmin, tmax) = tri.bounds();
                    if aabb_intersects(tmin, tmax, min, max) {
                        f(tri)?;
                    }
                }
            } else {
                let left = node.start as usize;
                let right = left + 1;
                if sp + 2 <= stack.len() {
                    stack[sp] = right;
                    stack[sp + 1] = left;
                    sp += 2;
                }
            }
        }
        ControlFlow::Continue(())
    }
}

#[inline]
fn aabb_intersects(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    a_min.x <= b_max.x
        && a_max.x >= b_min.x
        && a_min.y <= b_max.y
        && a_max.y >= b_min.y
        && a_min.z <= b_max.z
        && a_max.z >= b_min.z
}

fn build_bvh_into(
    tris: &mut [CollisionTriangle],
    nodes: &mut Vec<BvhNode>,
    node_idx: usize,
    start: usize,
    end: usize,
) {
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    let mut cmin = Vec3::splat(f32::INFINITY);
    let mut cmax = Vec3::splat(f32::NEG_INFINITY);

    for tri in &tris[start..end] {
        let (tmin, tmax) = tri.bounds();
        bmin = bmin.min(tmin);
        bmax = bmax.max(tmax);
        let c = tri.centroid();
        cmin = cmin.min(c);
        cmax = cmax.max(c);
    }

    let count = end - start;
    nodes[node_idx] = BvhNode {
        bmin,
        bmax,
        start: start as u32,
        count: count as u32,
    };
    if count <= BVH_LEAF_TRIS {
        return;
    }

    let extent = cmax - cmin;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    if extent[axis] <= 1e-4 {
        return;
    }

    let mid_val = f32::midpoint(cmin[axis], cmax[axis]);
    let mut split = start;
    for i in start..end {
        if tris[i].centroid()[axis] < mid_val {
            tris.swap(i, split);
            split += 1;
        }
    }
    if split == start || split == end {
        split = start + count / 2;
    }

    let left_idx = nodes.len();
    nodes.push(BvhNode {
        bmin: Vec3::ZERO,
        bmax: Vec3::ZERO,
        start: 0,
        count: 0,
    });
    let right_idx = nodes.len();
    nodes.push(BvhNode {
        bmin: Vec3::ZERO,
        bmax: Vec3::ZERO,
        start: 0,
        count: 0,
    });
    nodes[node_idx].start = left_idx as u32;
    nodes[node_idx].count = 0;

    build_bvh_into(tris, nodes, left_idx, start, split);
    build_bvh_into(tris, nodes, right_idx, split, end);
}

fn ray_aabb_hit(
    origin: Vec3,
    inv_dir: Vec3,
    parallel: BVec3,
    bmin: Vec3,
    bmax: Vec3,
    max_t: f32,
) -> bool {
    if (parallel & (origin.cmplt(bmin) | origin.cmpgt(bmax))).any() {
        return false;
    }
    let t0 = (bmin - origin) * inv_dir;
    let t1 = (bmax - origin) * inv_dir;
    let tmin = Vec3::select(parallel, Vec3::splat(f32::NEG_INFINITY), t0.min(t1));
    let tmax = Vec3::select(parallel, Vec3::splat(f32::INFINITY), t0.max(t1));
    let enter = tmin.x.max(tmin.y).max(tmin.z).max(0.0);
    let exit = tmax.x.min(tmax.y).min(tmax.z).min(max_t);
    exit >= enter
}

fn intersect_triangle(
    origin: Vec3,
    dir: Vec3,
    tri: &CollisionTriangle,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let e1 = tri.b - tri.a;
    let e2 = tri.c - tri.a;
    let pvec = dir.cross(e2);
    let det = e1.dot(pvec);
    if !tri.two_sided && det < 1e-6 {
        // Check if normal faces ray (accept front faces regardless of winding if dot < 0).
        if det.abs() < 1e-6 {
            return None;
        }
    } else if det.abs() < 1e-6 {
        return None;
    }

    let inv_det = 1.0 / det;
    let tvec = origin - tri.a;
    let u = tvec.dot(pvec) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qvec = tvec.cross(e1);
    let v = dir.dot(qvec) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(qvec) * inv_det;
    if t <= 1e-4 || t >= max_t {
        return None;
    }

    // Flip normal so it always faces toward the incoming ray.
    let mut n = tri.normal;
    if n.dot(dir) > 0.0 {
        n = -n;
    }
    Some((t, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_cast_hits_wall_endpoint_on_parallel_slab_boundary() {
        let bvh = WorldCollisionBvh::from_triangles(vec![CollisionTriangle {
            a: Vec3::new(0.0, -1.0, 1.0),
            b: Vec3::new(1.0, 0.0, 1.0),
            c: Vec3::new(0.0, 1.0, 1.0),
            normal: Vec3::Z,
            two_sided: true,
            material: SurfaceMaterialKind::Concrete,
        }]);
        let hit = bvh.segment_cast(Vec3::ZERO, Vec3::Z).unwrap();
        assert_eq!(hit.point, Vec3::Z);
    }

    #[test]
    fn ragdoll_aabb_query_returns_source_triangles_and_caps_large_queries() {
        let triangle = |x| [[x, 20.0, 30.0], [x + 2.0, 24.0, 30.0], [x, 23.0, 34.0]];
        let bvh = WorldCollisionBvh::from_triangles(
            (0..9_000)
                .map(|i| {
                    let [a, b, c] = triangle(3.0 * i as f32).map(source_to_world);
                    CollisionTriangle {
                        a,
                        b,
                        c,
                        normal: (b - a).cross(c - a).normalize(),
                        two_sided: true,
                        material: SurfaceMaterialKind::Concrete,
                    }
                })
                .collect(),
        );

        assert_eq!(
            bvh.triangles_in_aabb([5.0, 22.0, 31.0], [6.0, 23.0, 32.0]),
            [triangle(3.0), triangle(6.0)]
        );
        assert_eq!(
            bvh.triangles_in_aabb([5.0, -24.0, 29.0], [6.0, -20.0, 35.0]),
            [] as [[[f32; 3]; 3]; 0]
        );
        assert_eq!(
            bvh.triangles_in_aabb([6.0, 20.0, 30.0], [5.0, 24.0, 34.0]),
            [] as [[[f32; 3]; 3]; 0]
        );
        assert_eq!(
            bvh.triangles_in_aabb([-30_000.0; 3], [30_000.0; 3]).len(),
            4096
        );
    }
}
