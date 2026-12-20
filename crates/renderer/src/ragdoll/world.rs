//! Static collision geometry and self-collision filtering for each bake.

use std::collections::HashMap;

use glam::Vec3;
use rapier3d::na::Unit;
use rapier3d::prelude::{
    ColliderBuilder, PairFilterContext, PhysicsHooks, PhysicsWorld, SolverFlags, Vector,
};

use super::{
    RAGDOLL_SECONDS, RagdollBodyPose, RagdollLaunch, RagdollPhysicsSpec, RagdollSurfaceQuery,
    SettledCorpse,
};

/// Horizontal reach of a body toppling flat from its launch pose.
const FALL_REACH: f32 = 80.0;
const HEADROOM: f32 = 24.0;
const DROP_MARGIN: f32 = 48.0;
const FRICTION: f32 = 0.65;
const RESTITUTION: f32 = 0.12;

pub(super) fn material(collider: ColliderBuilder) -> ColliderBuilder {
    collider.friction(FRICTION).restitution(RESTITUTION)
}

/// Keep the launch area in its own query so that distant terrain cannot
/// displace nearby faces from the map BVH's capped triangle selection.
pub(super) struct LowerMap<'a> {
    surface: &'a dyn RagdollSurfaceQuery,
    min: Vec3,
    max: Vec3,
}

impl LowerMap<'_> {
    pub(super) fn reached(&self, frame: &[RagdollBodyPose]) -> bool {
        // Load the next layer as soon as a body enters the launch area's margin.
        frame
            .iter()
            .any(|pose| pose.position.z < self.max.z + DROP_MARGIN)
    }

    pub(super) fn collider(self) -> Option<ColliderBuilder> {
        let mut triangles = self
            .surface
            .local_triangles(self.min.to_array(), self.max.to_array());
        // The upper query already includes faces that straddle the boundary.
        triangles.retain(|triangle| triangle.iter().all(|vertex| vertex[2] < self.max.z));
        trimesh(triangles)
    }
}

pub(super) fn insert_map<'a>(
    world: &mut PhysicsWorld,
    launch: &RagdollLaunch<'a>,
    frame: &[RagdollBodyPose],
    velocity: Vec3,
) -> Option<LowerMap<'a>> {
    let mut min = frame[0].position;
    let mut max = min;
    for pose in frame {
        min = min.min(pose.position);
        max = max.max(pose.position);
    }
    let sweep = velocity * RAGDOLL_SECONDS;
    let reach = Vec3::new(FALL_REACH, FALL_REACH, 0.0);
    min = min.with_z(min.z.min(launch.ground_z) - DROP_MARGIN) + sweep.min(Vec3::ZERO) - reach;
    max += sweep.max(Vec3::ZERO) + reach + Vec3::Z * HEADROOM;
    // A horizontal launch can clear a ledge and accelerate down for the entire bake.
    let mut lower = launch.surface.map(|surface| LowerMap {
        surface,
        min: min + Vec3::Z * (0.5 * world.gravity.z * RAGDOLL_SECONDS.powi(2)),
        max: max.with_z(min.z),
    });
    let geometry = launch
        .surface
        .and_then(|surface| trimesh(surface.local_triangles(min.to_array(), max.to_array())))
        .or_else(|| lower.take().and_then(LowerMap::collider));
    let collider = geometry.unwrap_or_else(|| {
        let [x, y, _] = launch.positions[super::node::PELVIS];
        let z = launch.positions[super::node::ANKLE_L][2]
            .min(launch.positions[super::node::ANKLE_R][2])
            .max(launch.ground_z);
        let floor = launch
            .surface
            .and_then(|surface| surface.sample_ground(x, y, z, launch.clock.map(|c| c.start_tick)))
            .filter(|z| z.is_finite())
            .unwrap_or(launch.ground_z);
        ColliderBuilder::halfspace(Unit::new_unchecked(Vector::Z)).translation(Vector::Z * floor)
    });
    world.insert_collider(material(collider), None);
    lower
}

/// Welds bit-identical vertices in first-seen order so adjacent triangles share edges.
fn trimesh(triangles: Vec<[[f32; 3]; 3]>) -> Option<ColliderBuilder> {
    let mut welded = HashMap::<[u32; 3], u32>::with_capacity(triangles.len() * 2);
    let mut vertices = Vec::with_capacity(triangles.len() * 2);
    let mut indices = Vec::with_capacity(triangles.len());
    for triangle in triangles {
        let [a, b, c] = triangle.map(Vector::from_array);
        if [a, b, c].iter().all(|v| v.is_finite()) && (b - a).cross(c - a).length_squared() > 1e-8 {
            indices.push(triangle.map(|vertex| {
                *welded.entry(vertex.map(f32::to_bits)).or_insert_with(|| {
                    vertices.push(Vector::from_array(vertex));
                    u32::try_from(vertices.len() - 1).expect("trimesh vertex count fits u32")
                })
            }));
        }
    }
    ColliderBuilder::trimesh(vertices, indices).ok()
}

pub(super) fn insert_corpse(world: &mut PhysicsWorld, corpse: &SettledCorpse) {
    for (pose, shape) in &corpse.colliders {
        world.insert_collider(
            material(ColliderBuilder::new(shape.clone()).position(*pose)),
            None,
        );
    }
}

/// Collider tag zero is reserved for static geometry. Body tags are spec indices plus one.
pub(super) struct BodyContactFilter(Vec<[u128; 2]>);

impl BodyContactFilter {
    pub(super) fn new(spec: &RagdollPhysicsSpec) -> Self {
        let mut pairs: Vec<_> = spec
            .disabled_collision_pairs
            .iter()
            .map(|&[a, b]| [a.min(b) as u128 + 1, a.max(b) as u128 + 1])
            .collect();
        pairs.sort_unstable();
        Self(pairs)
    }
}

impl PhysicsHooks for BodyContactFilter {
    fn filter_contact_pair(&self, context: &PairFilterContext<'_>) -> Option<SolverFlags> {
        let a = context.colliders[context.collider1].user_data;
        let b = context.colliders[context.collider2].user_data;
        self.0
            .binary_search(&[a.min(b), a.max(b)])
            .is_err()
            .then_some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }
}
