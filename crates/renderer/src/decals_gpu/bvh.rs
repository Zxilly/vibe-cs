use std::{ops::ControlFlow, sync::Arc};

use glam::{BVec3, Vec3};
use rayon::prelude::*;
use vibe_cs_source_assets::{NativeAlphaMode, NativeMapScene, NativeShotGeometry};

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
    shots: Option<ShotIndex>,
}

/// PHYS faces stay indexed and share their vertices with the native scene.
/// The draw-surface tree remains available for exact decal projection.
#[derive(Debug)]
struct ShotIndex {
    geometry: Arc<NativeShotGeometry>,
    faces: Vec<u32>,
    nodes: Vec<BvhNode>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ShotHit {
    pub point: Vec3,
    pub sky: bool,
}

fn shot_vertices(geometry: &NativeShotGeometry, face: u32) -> [Vec3; 3] {
    geometry.triangles[face as usize].map(|i| source_to_world(geometry.vertices[i as usize]))
}

impl ShotIndex {
    fn new(geometry: &Arc<NativeShotGeometry>) -> Self {
        let mut faces: Vec<_> = (0..geometry.triangles.len() as u32).collect();
        let nodes = build_bvh_parallel(&mut faces, 0, 0, &|face| shot_vertices(geometry, *face));
        Self {
            geometry: Arc::clone(geometry),
            faces,
            nodes,
        }
    }
}

impl WorldCollisionBvh {
    /// Builds a collision BVH directly from [`NativeMapScene`] static solid triangles.
    #[must_use]
    pub fn from_map_scene(scene: &NativeMapScene) -> Self {
        let mut tris: Vec<CollisionTriangle> = scene
            .batches
            .par_iter()
            .flat_map(|batch| {
                if batch.overlay {
                    return Vec::new();
                }
                let Some(mat) = scene.materials.get(batch.material) else {
                    return Vec::new();
                };
                let surf_mat = SurfaceMaterialKind::from_native_material(mat);
                if surf_mat == SurfaceMaterialKind::Water
                    || (mat.alpha != NativeAlphaMode::Opaque
                        && surf_mat != SurfaceMaterialKind::Glass)
                {
                    return Vec::new();
                }
                let chunks = batch.indices.as_chunks::<3>().0;
                let mut local = Vec::with_capacity(chunks.len());
                for tri in chunks {
                    let (Some(&pa), Some(&pb), Some(&pc)) = (
                        batch.positions.get(tri[0] as usize),
                        batch.positions.get(tri[1] as usize),
                        batch.positions.get(tri[2] as usize),
                    ) else {
                        continue;
                    };
                    let (a, b, c) = (
                        source_to_world(pa),
                        source_to_world(pb),
                        source_to_world(pc),
                    );
                    let cross = (b - a).cross(c - a);
                    if cross.length_squared() <= 1e-4 {
                        continue;
                    }
                    local.push(CollisionTriangle {
                        a,
                        b,
                        c,
                        normal: cross.normalize(),
                        two_sided: mat.two_sided,
                        material: surf_mat,
                    });
                }
                local
            })
            .collect();
        let (nodes, shots) = rayon::join(
            || build_bvh_parallel(&mut tris, 0, 0, &|t| [t.a, t.b, t.c]),
            || ShotIndex::new(&scene.shot_geometry),
        );
        Self(Arc::new(BvhStorage {
            triangles: tris,
            nodes,
            shots: Some(shots),
        }))
    }

    /// Builds a BVH from an arbitrary list of world-space collision triangles.
    #[must_use]
    pub fn from_triangles(mut triangles: Vec<CollisionTriangle>) -> Self {
        if triangles.is_empty() {
            return Self::default();
        }
        let nodes = build_bvh_parallel(&mut triangles, 0, 0, &|t| [t.a, t.b, t.c]);
        Self(Arc::new(BvhStorage {
            triangles,
            nodes,
            shots: None,
        }))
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
        let dir = dir.try_normalize()?;
        let (index, t) = Self::trace(&self.0.nodes, origin, dir, max_dist, |index| {
            let tri = &self.0.triangles[index];
            [tri.a, tri.b, tri.c]
        })?;
        let tri = &self.0.triangles[index];
        let normal = if tri.normal.dot(dir) > 0. {
            -tri.normal
        } else {
            tri.normal
        };
        Some(SurfaceHit {
            point: origin + dir * t,
            normal,
            t,
            material: tri.material,
        })
    }

    /// Shots use the static map PHYS, including invisible bullet blockers
    /// and the sky boundary. Explicit triangle worlds have one surface set.
    pub(crate) fn cast_shot(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<ShotHit> {
        let Some(shots) = self.0.shots.as_ref() else {
            return self.raycast(origin, dir, max_dist).map(|hit| ShotHit {
                point: hit.point,
                sky: false,
            });
        };
        let dir = dir.try_normalize()?;
        let (index, t) = Self::trace(&shots.nodes, origin, dir, max_dist, |i| {
            shot_vertices(&shots.geometry, shots.faces[i])
        })?;
        Some(ShotHit {
            point: origin + dir * t,
            sky: shots.faces[index] as usize >= shots.geometry.first_sky_triangle,
        })
    }

    fn trace(
        nodes: &[BvhNode],
        origin: Vec3,
        dir: Vec3,
        max_dist: f32,
        vertices: impl Fn(usize) -> [Vec3; 3],
    ) -> Option<(usize, f32)> {
        if nodes.is_empty() || max_dist <= 0.0 {
            return None;
        }
        let parallel = dir.cmpeq(Vec3::ZERO);
        let inv_dir = Vec3::select(parallel, Vec3::ONE, dir).recip();

        let mut best_t = max_dist;
        let mut best_hit = None;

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
                for index in start..end {
                    if let Some(t) = intersect_triangle(origin, dir, vertices(index), best_t) {
                        best_t = t;
                        best_hit = Some((index, t));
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

    /// Locate visible material only near the physical receiver. A decoration
    /// earlier on the ray must not move an impact away from its wall.
    pub(crate) fn bullet_surface(&self, start: Vec3, end: Vec3) -> Option<SurfaceHit> {
        let delta = end - start;
        let dir = delta.try_normalize()?;
        self.segment_cast(end - dir * delta.length().min(4.), end + dir * 2.)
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
        let BvhStorage {
            nodes, triangles, ..
        } = self.0.as_ref();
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

const BVH_PARALLEL_DEPTH: u32 = 4;
const BVH_PARALLEL_MIN_TRIS: usize = 4096;

fn build_bvh_parallel<T: Send>(
    tris: &mut [T],
    tri_offset: usize,
    depth: u32,
    vertices: &(impl Fn(&T) -> [Vec3; 3] + Sync),
) -> Vec<BvhNode> {
    if tris.is_empty() {
        return Vec::new();
    }
    if depth >= BVH_PARALLEL_DEPTH || tris.len() < BVH_PARALLEL_MIN_TRIS {
        let mut nodes = Vec::with_capacity(tris.len() / 2 + 1);
        nodes.push(BvhNode {
            bmin: Vec3::ZERO,
            bmax: Vec3::ZERO,
            start: 0,
            count: 0,
        });
        build_bvh_into(tris, &mut nodes, 0, 0, tris.len(), tri_offset, vertices);
        return nodes;
    }
    let (bmin, bmax, cmin, cmax) = bounds_and_centroids(tris, vertices);
    let extent = cmax - cmin;
    let axis = longest_axis(extent);
    if tris.len() <= BVH_LEAF_TRIS || extent[axis] <= 1e-4 {
        return vec![BvhNode {
            bmin,
            bmax,
            start: tri_offset as u32,
            count: tris.len() as u32,
        }];
    }
    let split = partition_tris(tris, axis, f32::midpoint(cmin[axis], cmax[axis]), vertices);
    let (left_tris, right_tris) = tris.split_at_mut(split);
    let (mut left_nodes, mut right_nodes) = rayon::join(
        || build_bvh_parallel(left_tris, tri_offset, depth + 1, vertices),
        || build_bvh_parallel(right_tris, tri_offset + split, depth + 1, vertices),
    );
    let left_delta = 2u32;
    let right_delta = (2 + left_nodes.len() - 1) as u32;
    for n in &mut left_nodes {
        if n.count == 0 {
            n.start += left_delta;
        }
    }
    for n in &mut right_nodes {
        if n.count == 0 {
            n.start += right_delta;
        }
    }
    let mut nodes = Vec::with_capacity(1 + left_nodes.len() + right_nodes.len());
    nodes.push(BvhNode {
        bmin,
        bmax,
        start: 1,
        count: 0,
    });
    nodes.push(left_nodes[0].clone());
    nodes.push(right_nodes[0].clone());
    nodes.extend(left_nodes.into_iter().skip(1));
    nodes.extend(right_nodes.into_iter().skip(1));
    nodes
}

fn bounds_and_centroids<T>(
    tris: &[T],
    vertices: &impl Fn(&T) -> [Vec3; 3],
) -> (Vec3, Vec3, Vec3, Vec3) {
    let (mut bmin, mut bmax) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    let (mut cmin, mut cmax) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for tri in tris {
        let [a, b, c] = vertices(tri);
        bmin = bmin.min(a.min(b).min(c));
        bmax = bmax.max(a.max(b).max(c));
        let c = (a + b + c) * (1.0 / 3.0);
        cmin = cmin.min(c);
        cmax = cmax.max(c);
    }
    (bmin, bmax, cmin, cmax)
}

#[inline]
fn longest_axis(extent: Vec3) -> usize {
    if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    }
}

fn partition_tris<T>(
    tris: &mut [T],
    axis: usize,
    mid_val: f32,
    vertices: &impl Fn(&T) -> [Vec3; 3],
) -> usize {
    let mut split = 0;
    for i in 0..tris.len() {
        let [a, b, c] = vertices(&tris[i]);
        if (a[axis] + b[axis] + c[axis]) * (1. / 3.) < mid_val {
            tris.swap(i, split);
            split += 1;
        }
    }
    if split == 0 || split == tris.len() {
        tris.len() / 2
    } else {
        split
    }
}

fn build_bvh_into<T>(
    tris: &mut [T],
    nodes: &mut Vec<BvhNode>,
    node_idx: usize,
    start: usize,
    end: usize,
    tri_offset: usize,
    vertices: &impl Fn(&T) -> [Vec3; 3],
) {
    let (bmin, bmax, cmin, cmax) = bounds_and_centroids(&tris[start..end], vertices);
    let count = end - start;
    nodes[node_idx] = BvhNode {
        bmin,
        bmax,
        start: (tri_offset + start) as u32,
        count: count as u32,
    };
    if count <= BVH_LEAF_TRIS {
        return;
    }
    let extent = cmax - cmin;
    let axis = longest_axis(extent);
    if extent[axis] <= 1e-4 {
        return;
    }
    let split = start
        + partition_tris(
            &mut tris[start..end],
            axis,
            f32::midpoint(cmin[axis], cmax[axis]),
            vertices,
        );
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
    build_bvh_into(tris, nodes, left_idx, start, split, tri_offset, vertices);
    build_bvh_into(tris, nodes, right_idx, split, end, tri_offset, vertices);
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

fn intersect_triangle(origin: Vec3, dir: Vec3, [v0, v1, v2]: [Vec3; 3], max_t: f32) -> Option<f32> {
    let e1 = v1 - v0;
    let e2 = v2 - v0;
    let pvec = dir.cross(e2);
    let det = e1.dot(pvec);
    if det.abs() < 1e-6 {
        return None;
    }

    let inv_det = 1.0 / det;
    let tvec = origin - v0;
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

    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL and Mirage"]
    fn installed_mirage_bullet_crosses_leaves_and_hits_the_solid_wall() {
        use crate::camera::source_angles_to_forward;
        use vibe_cs_source_assets::{Cs2AssetStore, load_native_map_scene};

        let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
        let sources = store.map_scene_sources("de_mirage").unwrap();
        let scene = load_native_map_scene(&sources).unwrap();
        let world = WorldCollisionBvh::from_map_scene(&scene);

        // MP7 eye rays across the sky, two foliage faces at 426 and
        // 433 units, and a decorative railing. The reference distances
        // are from the mesh and hulls of de_mirage/world_physics.vmdl_c.
        for (origin, yaw, pitch, distance, sky) in [
            (
                [-2231.3516, 791.85724, -64.95759],
                -44.802_418,
                -23.902_845,
                1897.78,
                true,
            ),
            (
                [-2234.786, 791.459, -71.959_175],
                -49.38737,
                -17.010_319,
                2652.45,
                true,
            ),
            (
                [-2237.525, 791.34106, -79.05728],
                -50.72178,
                -13.289_862,
                1267.9564,
                false,
            ),
            (
                [-2239.48, 791.3839, -81.05952],
                -53.0318,
                -2.895_107_7,
                1178.3356,
                false,
            ),
            (
                [-2251.2136, 795.10333, -62.25803],
                -1.873_562_1,
                -17.09054,
                592.9513,
                false,
            ),
        ] {
            let hit = world
                .cast_shot(
                    source_to_world(origin),
                    source_angles_to_forward(yaw, pitch),
                    3600.,
                )
                .unwrap();
            assert_eq!(hit.sky, sky);
            assert!(
                (hit.point.distance(source_to_world(origin)) - distance).abs() < 0.01,
                "{hit:?}"
            );
        }
    }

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
