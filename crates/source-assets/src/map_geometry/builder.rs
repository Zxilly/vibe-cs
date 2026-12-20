use std::collections::HashMap;

use super::{MAX_TRIANGLES, MapGeometry, QUANTIZATION, blob, invalid};
use crate::{Kv3Value, Result, closed_triangle_components};

#[derive(Default)]
pub(super) struct Builder {
    pub(super) geometry: MapGeometry,
    pub(super) for_shots: bool,
    welded: HashMap<[i32; 3], u32>,
}

impl Builder {
    pub(super) fn shots() -> Self {
        Self {
            for_shots: true,
            ..Self::default()
        }
    }

    pub(super) fn mesh(&mut self, vertices: &[u32], triangles: &[[u32; 3]]) -> Result<()> {
        if triangles.len() > MAX_TRIANGLES {
            return Err(invalid("world triangle limit exceeded"));
        }
        // The shot index needs the exact hit point, not watertight shells.
        if self.for_shots {
            for triangle in triangles {
                self.triangle(vertices, triangle.map(|index| index as usize))?;
            }
            return Ok(());
        }
        let mut emitted = Vec::with_capacity(triangles.len());
        for triangle in triangles {
            let before = self.geometry.triangles.len();
            self.triangle(vertices, triangle.map(|index| index as usize))?;
            emitted.push((self.geometry.triangles.len() > before).then_some(before));
        }
        let mut closed_mesh = Vec::new();
        for component in closed_triangle_components(triangles) {
            let indices = component
                .into_iter()
                .filter_map(|index| emitted[index])
                .collect::<Vec<_>>();
            let quantized = indices
                .iter()
                .map(|index| self.geometry.triangles[*index])
                .collect::<Vec<_>>();
            // Welding can collapse edges or join faces. Do not certify a shell
            // unless all its surviving triangles still form closed components.
            let retained = closed_triangle_components(&quantized);
            if !quantized.is_empty()
                && retained.iter().map(Vec::len).sum::<usize>() == quantized.len()
            {
                closed_mesh.extend(
                    indices
                        .into_iter()
                        .map(|index| u32::try_from(index).expect("bounded triangle table")),
                );
            }
        }
        if !closed_mesh.is_empty() {
            closed_mesh.sort_unstable();
            self.geometry.closed_meshes.push(closed_mesh);
        }
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "tessellation count is checked in 8..=256 before casts"
    )]
    pub(super) fn capsule(&mut self, start: [f32; 3], end: [f32; 3], radius: f32) -> Result<()> {
        if !radius.is_finite() || radius <= 0.0 {
            return Err(invalid("invalid sphere/capsule radius"));
        }
        // Maximum radial chord error 0.25 game units before vertex quantization.
        let segments = (std::f32::consts::PI / (1.0 - 0.25 / radius).clamp(-1.0, 1.0).acos())
            .ceil()
            .max(8.0);
        if segments > 256.0 {
            return Err(invalid("sphere/capsule tessellation exceeds limit"));
        }
        let segments = segments as usize;
        let hemisphere_steps = segments.div_ceil(4);
        let direction = std::array::from_fn(|axis| end[axis] - start[axis]);
        let length = dot(direction, direction).sqrt();
        let axis = if length > 0.0 {
            direction.map(|value| value / length)
        } else {
            [0.0, 0.0, 1.0]
        };
        let reference = if axis[2].abs() < 0.9 {
            [0.0, 0.0, 1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let tangent = cross(axis, reference);
        let magnitude = dot(tangent, tangent).sqrt();
        let tangent = tangent.map(|value| value / magnitude);
        let bitangent = cross(axis, tangent);
        let mut rings = Vec::new();
        for (hemisphere, center) in [end, start].into_iter().enumerate() {
            for step in 0..=hemisphere_steps {
                let angle = (hemisphere as f32 + step as f32 / hemisphere_steps as f32)
                    * std::f32::consts::FRAC_PI_2;
                let mut ring = Vec::new();
                for segment in 0..segments {
                    let azimuth = segment as f32 / segments as f32 * std::f32::consts::TAU;
                    let point = std::array::from_fn(|dimension| {
                        center[dimension]
                            + radius
                                * (axis[dimension] * angle.cos()
                                    + angle.sin()
                                        * (tangent[dimension] * azimuth.cos()
                                            + bitangent[dimension] * azimuth.sin()))
                    });
                    ring.push(self.vertex(point)?);
                }
                rings.push(ring);
            }
        }
        for pair in rings.windows(2) {
            for segment in 0..segments {
                let next = (segment + 1) % segments;
                let quad = [
                    pair[0][segment],
                    pair[1][segment],
                    pair[1][next],
                    pair[0][next],
                ];
                self.triangle(&quad, [0, 1, 2])?;
                self.triangle(&quad, [0, 2, 3])?;
            }
        }
        if self.for_shots {
            return Ok(());
        }
        let mut solid = rings.into_iter().flatten().collect::<Vec<_>>();
        solid.sort_unstable();
        solid.dedup();
        self.geometry.convex_solids.push(solid);
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "bounded Source coordinates are quantized to 1/16 unit"
    )]
    pub(super) fn vertex(&mut self, point: [f32; 3]) -> Result<u32> {
        if point
            .iter()
            .any(|value| !value.is_finite() || value.abs() > 1_000_000.0)
        {
            return Err(invalid("invalid world vertex"));
        }
        if self.geometry.vertices.len() >= MAX_TRIANGLES * 3 {
            return Err(invalid("world vertex limit exceeded"));
        }
        let index = u32::try_from(self.geometry.vertices.len())
            .map_err(|_| invalid("world vertex index overflow"))?;
        if self.for_shots {
            self.geometry.vertices.push(point);
            return Ok(index);
        }
        let key = point.map(|value| (value * QUANTIZATION).round() as i32);
        if let Some(index) = self.welded.get(&key) {
            return Ok(*index);
        }
        self.geometry
            .vertices
            .push(key.map(|value| value as f32 / QUANTIZATION));
        self.welded.insert(key, index);
        Ok(index)
    }

    pub(super) fn triangle(&mut self, vertices: &[u32], indices: [usize; 3]) -> Result<()> {
        let mut triangle = [0; 3];
        for (out, index) in triangle.iter_mut().zip(indices) {
            *out = *vertices
                .get(index)
                .ok_or_else(|| invalid("triangle vertex outside shape"))?;
        }
        // Quantization can collapse small collision triangles; do not feed
        // degenerate index triples to the render/collision engines.
        if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[2] == triangle[0] {
            return Ok(());
        }
        if self.geometry.triangles.len() >= MAX_TRIANGLES {
            return Err(invalid("world triangle limit exceeded"));
        }
        self.geometry.triangles.push(triangle);
        Ok(())
    }

    pub(super) fn hull(&mut self, data: &Kv3Value, vertices: &[u32]) -> Result<()> {
        let edges = blob(data, "m_Edges", 4)?;
        for (face_index, first) in blob(data, "m_Faces", 1)?.iter().enumerate() {
            let mut edge_index = usize::from(*first);
            let mut visited = [false; 256];
            let mut polygon = Vec::new();
            loop {
                if visited[edge_index] {
                    return Err(invalid("hull face contains a non-closing edge cycle"));
                }
                visited[edge_index] = true;
                let edge = edges
                    .get(edge_index * 4..edge_index * 4 + 4)
                    .ok_or_else(|| invalid("hull edge outside table"))?;
                if usize::from(edge[3]) != face_index {
                    return Err(invalid("hull half-edge belongs to another face"));
                }
                polygon.push(usize::from(edge[2]));
                edge_index = usize::from(edge[0]);
                if edge_index == usize::from(*first) {
                    break;
                }
            }
            if polygon.len() < 3 {
                return Err(invalid("hull face has fewer than three vertices"));
            }
            for pair in polygon[1..].windows(2) {
                self.triangle(vertices, [polygon[0], pair[0], pair[1]])?;
            }
        }
        if self.for_shots {
            return Ok(());
        }
        let mut solid = vertices.to_vec();
        solid.sort_unstable();
        solid.dedup();
        // Quantization may collapse very thin solids to a plane. The runtime's
        // convex constructor verifies volume; keep source membership intact.
        self.geometry.convex_solids.push(solid);
        Ok(())
    }
}

pub(super) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter().zip(b).map(|(left, right)| left * right).sum()
}

pub(super) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
