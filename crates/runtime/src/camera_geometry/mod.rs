//! Camera queries over the same filtered VMAP geometry used by the renderer.
//! Open mesh surfaces only support distance/ray queries. VMAP retains original
//! convex solids and closed oriented mesh shells separately from open surfaces.
mod closed_mesh;
#[cfg(test)]
mod tests;

use closed_mesh::MeshInterior;
use parry3d::{
    bounding_volume::Aabb,
    math::Vector,
    query::{PointQuery, Ray, RayCast},
    shape::{ConvexPolyhedron, Shape, TriMesh},
};
use vibe_cs_application::CameraPoseDiagnostic;
use vibe_cs_domain::{DomainError, ReplayFrame};
use vibe_cs_hlae::CameraSample;
use vibe_cs_source_assets::MapGeometry;

const WALL_CLEARANCE: f32 = 16.0;
const RAY_ENDPOINT_MARGIN: f32 = 0.125;

/// Resident acceleration structure. Construction happens once per map revision.
#[derive(Debug)]
pub struct CameraGeometry {
    mesh: TriMesh,
    solids: Vec<(Aabb, ConvexPolyhedron)>,
    mesh_interiors: Vec<MeshInterior>,
}

impl CameraGeometry {
    /// Builds a BVH over decoded, validated Source-coordinate geometry.
    ///
    /// # Errors
    /// Rejects an empty or invalid mesh.
    pub fn new(geometry: MapGeometry) -> Result<Self, DomainError> {
        if geometry
            .vertices
            .iter()
            .flatten()
            .any(|value| !value.is_finite())
            || geometry
                .triangles
                .iter()
                .flatten()
                .any(|index| *index as usize >= geometry.vertices.len())
            || geometry
                .convex_solids
                .iter()
                .flatten()
                .any(|index| *index as usize >= geometry.vertices.len())
        {
            return Err(DomainError::InvalidInput(
                "camera geometry contains an invalid vertex or index".to_owned(),
            ));
        }
        let solids = geometry
            .convex_solids
            .iter()
            .filter_map(|indices| {
                let vertices = indices
                    .iter()
                    .map(|index| Vector::from_array(geometry.vertices[*index as usize]))
                    .collect::<Vec<_>>();
                // Quantization can collapse a thin hull to a plane. It still exists
                // in the surface BVH, but has no three-dimensional interior.
                ConvexPolyhedron::from_convex_hull(&vertices)
                    .filter(|solid| solid.mass_properties(1.0).mass() > 0.0)
                    .map(|solid| (solid.local_aabb(), solid))
            })
            .collect();
        let mesh_interiors = MeshInterior::build(&geometry)?;
        let mesh = TriMesh::new(
            geometry
                .vertices
                .into_iter()
                .map(Vector::from_array)
                .collect(),
            geometry.triangles,
        )
        .map_err(|error| DomainError::InvalidInput(format!("camera geometry: {error}")))?;
        Ok(Self {
            mesh,
            solids,
            mesh_interiors,
        })
    }

    fn inside_solid(&self, position: Vector) -> bool {
        self.solids.iter().any(|(bounds, solid)| {
            bounds.contains_local_point(position)
                && solid.faces().iter().all(|face| {
                    let vertex = solid.vertices_adj_to_face()[face.first_vertex_or_edge as usize];
                    // Use convex half-spaces directly: support-map GJK can miss
                    // thin, translated hull interiors. Subtract a face vertex first
                    // to avoid cancellation in n.dot(world_position) - plane_offset.
                    face.normal.dot(position - solid.points()[vertex as usize]) <= 0.0
                })
        }) || self
            .mesh_interiors
            .iter()
            .any(|mesh| mesh.contains(position))
    }

    fn occluded(&self, start: Vector, end: Vector) -> bool {
        let delta = end - start;
        let distance = delta.length();
        if distance <= 2.0 * RAY_ENDPOINT_MARGIN {
            return false;
        }
        let direction = delta / distance;
        let ray = Ray::new(start + direction * RAY_ENDPOINT_MARGIN, direction);
        self.mesh
            .cast_local_ray(&ray, distance - 2.0 * RAY_ENDPOINT_MARGIN, false)
            .is_some()
    }

    /// Queries Rust campath poses without independently interpolating the camera.
    /// Replay targets interpolate only across adjacent observations up to 32 ticks
    /// apart, never through a missing/dead player or a long network-data gap.
    /// `aspect_ratio` is the intended capture width divided by height. Source FOV
    /// is the horizontal angle at 4:3, with horizontal expansion at wider aspects.
    ///
    /// # Errors
    /// Rejects an invalid capture aspect ratio.
    pub fn diagnose(
        &self,
        samples: &[CameraSample],
        frames: &[ReplayFrame],
        player_id: &str,
        aspect_ratio: f64,
    ) -> Result<Vec<CameraPoseDiagnostic>, DomainError> {
        if !aspect_ratio.is_finite() || !(0.25..=8.0).contains(&aspect_ratio) {
            return Err(DomainError::InvalidInput(
                "invalid camera aspect ratio".to_owned(),
            ));
        }
        let mut previous = None;
        Ok(samples
            .iter()
            .map(|sample| {
                let position = camera_position(sample);
                let projected = self.mesh.project_local_point(position, false);
                let distance = (projected.point - position).length();
                let crossed_surface = previous.is_some_and(|start| self.occluded(start, position));
                previous = Some(position);
                let target = target_at(frames, player_id, sample.tick);
                CameraPoseDiagnostic {
                    time_seconds: sample.time_seconds,
                    tick: sample.tick,
                    wall_distance: f64::from(distance),
                    near_wall: distance < WALL_CLEARANCE,
                    inside_solid: self.inside_solid(position),
                    crossed_surface,
                    head_occluded: target.map(|points| self.occluded(position, points[0])),
                    chest_occluded: target.map(|points| self.occluded(position, points[1])),
                    target_in_view: target.map(|points| {
                        points
                            .into_iter()
                            .any(|point| in_view(sample, point, aspect_ratio))
                    }),
                }
            })
            .collect())
    }
}

// VMAP already represents Source coordinates as f32. Camera and replay values
// originate from the same bounded world coordinates; narrowing matches the BVH.
#[allow(clippy::cast_possible_truncation)]
fn camera_position(sample: &CameraSample) -> Vector {
    Vector::new(
        sample.position.x as f32,
        sample.position.y as f32,
        sample.position.z as f32,
    )
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn target_at(frames: &[ReplayFrame], player_id: &str, tick: f64) -> Option<[Vector; 2]> {
    let next = frames.partition_point(|frame| (frame.tick as f64) < tick);
    let right = frames.get(next)?;
    // partition_point chose the first observation at or after this tick.
    let left = if right.tick as f64 <= tick {
        right
    } else {
        frames.get(next.checked_sub(1)?)?
    };
    if right.tick - left.tick > 32 {
        return None;
    }
    let find = |frame: &ReplayFrame| {
        frame
            .players
            .iter()
            .find(|player| player.id == player_id && player.alive)
            .map(|player| {
                let feet = Vector::from_array(player.position.map(|value| value as f32));
                let crouched = player.input.is_some_and(|input| input.crouch);
                [
                    feet + Vector::Z * if crouched { 46.0 } else { 64.0 },
                    feet + Vector::Z * if crouched { 32.0 } else { 48.0 },
                ]
            })
    };
    let from = find(left)?;
    let to = find(right)?;
    let weight = if left.tick == right.tick {
        0.0
    } else {
        ((tick - left.tick as f64) / (right.tick - left.tick) as f64) as f32
    };
    Some([from[0].lerp(to[0], weight), from[1].lerp(to[1], weight)])
}

fn in_view(sample: &CameraSample, point: Vector, aspect_ratio: f64) -> bool {
    let [x, y, z, w] = sample.quaternion;
    let delta = [
        f64::from(point.x) - sample.position.x,
        f64::from(point.y) - sample.position.y,
        f64::from(point.z) - sample.position.z,
    ];
    // Dot with the quaternion's rotated Source +X forward, +Y left and +Z up.
    let forward = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
    ];
    let left = [
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
    ];
    let up = [
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
    ];
    let dot = |axis: [f64; 3]| axis.into_iter().zip(delta).map(|(a, b)| a * b).sum::<f64>();
    let depth = dot(forward);
    let vertical = (sample.fov.to_radians() * 0.5).tan() / (4.0 / 3.0);
    depth > 0.0
        && dot(left).abs() <= depth * vertical * aspect_ratio
        && dot(up).abs() <= depth * vertical
}
