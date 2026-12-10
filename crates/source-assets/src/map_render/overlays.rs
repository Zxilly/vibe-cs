//! Permanent projector volumes in a Source 2 world node. The receiver geometry
//! and its lightmap UVs are clipped together, so the decal can use the existing
//! ordered overlay pass without copying the framebuffer or painting through walls.
use std::collections::BTreeMap;

use super::{
    Assembler, AssetSource, BatchLight, MapRenderBatch, Transform, items, material,
    too_many_triangles,
};
use crate::{
    AlphaMode, Kv3Value, Result, SurfaceMaterial,
    map_scene::{MapMaterialResponse, bounds},
};

type Vec3 = [f32; 3];

#[derive(Clone, Copy)]
struct Vertex {
    local: Vec3,
    position: Vec3,
    light_uv: [f32; 2],
}

struct Projector {
    axes: [Vec3; 3],
    center: Vec3,
    bounds: [Vec3; 2],
    rect: [[f32; 2]; 2],
    tint: [f32; 4],
}

impl Projector {
    fn read(record: &Kv3Value) -> Result<Option<Self>> {
        let [width, height, depth] = ["m_flWidth", "m_flHeight", "m_flDepth"]
            .map(|key| record.field(key).and_then(Kv3Value::float));
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Source uses float transforms"
        )]
        let size = [width? as f32, height? as f32, depth? as f32];
        if size.iter().any(|&axis| axis <= 0.0 || !axis.is_finite()) {
            return Ok(None);
        }
        let transform = Transform::read(record.field("m_transform")?)?;
        let scaled: [Vec3; 3] =
            std::array::from_fn(|axis| transform.0.map(|row| row[axis] * size[axis]));
        let center = transform.0.map(|row| row[3]);
        let cross = [
            cross(scaled[1], scaled[2]),
            cross(scaled[2], scaled[0]),
            cross(scaled[0], scaled[1]),
        ];
        let determinant = dot(scaled[0], cross[0]);
        if determinant == 0.0 || !determinant.is_finite() {
            return Ok(None);
        }
        let axes = cross.map(|row| row.map(|value| value / determinant));
        let extent: Vec3 =
            std::array::from_fn(|i| scaled.iter().map(|axis| axis[i].abs() * 0.5).sum());
        let start = record.field("m_vUVStart")?.vector::<2>()?;
        let end = record.field("m_vUVEnd")?.vector::<2>()?;
        let rect = [
            std::array::from_fn(|i| start[i].min(end[i]).clamp(0.0, 1.0)),
            std::array::from_fn(|i| start[i].max(end[i]).clamp(0.0, 1.0)),
        ];
        let tint = record.field("m_vTintColor")?.vector::<4>()?;
        Ok(Some(Self {
            axes,
            center,
            rect,
            tint,
            bounds: [
                std::array::from_fn(|i| center[i] - extent[i]),
                std::array::from_fn(|i| center[i] + extent[i]),
            ],
        }))
    }

    fn vertex(&self, position: Vec3, light_uv: [f32; 2]) -> Vertex {
        let delta = sub(position, self.center);
        Vertex {
            local: self.axes.map(|axis| dot(axis, delta) + 0.5),
            position,
            light_uv,
        }
    }
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3])
}

fn mix<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn clip(input: &[Vertex], output: &mut Vec<Vertex>, axis: usize, plane: f32, sign: f32) {
    output.clear();
    let Some(&last) = input.last() else { return };
    let mut previous = last;
    let distance = |v: Vertex| (v.local[axis] - plane) * sign;
    for &next in input {
        let a = distance(previous);
        let b = distance(next);
        if (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0) {
            let t = a / (a - b);
            let mut local = mix(previous.local, next.local, t);
            local[axis] = plane;
            output.push(Vertex {
                local,
                position: mix(previous.position, next.position, t),
                light_uv: mix(previous.light_uv, next.light_uv, t),
            });
        }
        if b >= 0.0 {
            output.push(next);
        }
        previous = next;
    }
}

impl<S: AssetSource> Assembler<'_, S> {
    pub(super) fn project_overlays(
        &mut self,
        nodes: &[Kv3Value],
        batches: &mut BTreeMap<super::BatchKey, MapRenderBatch>,
    ) -> Result<()> {
        let records = nodes
            .iter()
            .map(|node| items(node, "m_infoOverlays"))
            .collect::<Result<Vec<_>>>()?;
        if records.iter().all(|records| records.is_empty()) {
            return Ok(());
        }
        let receivers = batches
            .values()
            .filter(|batch| {
                !batch.overlay
                    && !batch.surface.overlay
                    && matches!(batch.surface.alpha, AlphaMode::Opaque)
                    && batch.surface.water.is_none()
            })
            .map(|batch| (batch, bounds(batch.positions.iter().copied())))
            .collect::<Vec<_>>();
        let mut projected = BTreeMap::new();
        let mut materials = BTreeMap::new();
        for record in records.into_iter().flatten() {
            let name = record.field("m_pMaterial")?.string()?.replace('\\', "/");
            if !materials.contains_key(&name) {
                let data = self.source.data(&name)?;
                materials.insert(name.clone(), data.as_ref().and_then(material::projected));
            }
            let (Some((surface, cutoff, fade)), Some(projector)) =
                (&materials[&name], Projector::read(record)?)
            else {
                self.report.skipped_projected_overlays += 1;
                continue;
            };
            let order = i32::try_from(record.field("m_nRenderOrder")?.integer()?)
                .map_err(|_| super::invalid("invalid projected overlay order"))?;
            let facing_axis = projector.axes[2];
            let facing_length = dot(facing_axis, facing_axis).sqrt();
            let [low, high] = projector.bounds;
            let mut polygon = Vec::with_capacity(9);
            let mut scratch = Vec::with_capacity(9);
            for &(receiver, (min, max)) in &receivers {
                if (0..3).any(|i| min[i] > high[i] || max[i] < low[i]) {
                    continue;
                }
                let light_uvs = match &receiver.light {
                    BatchLight::Lightmap { coordinates, .. } if !surface.unlit => Some(coordinates),
                    _ => None,
                };
                let key = (order, name.clone(), true, light_uvs.is_some(), false, None);
                for &triangle in &receiver.triangles {
                    let positions = triangle.map(|i| receiver.positions[i as usize]);
                    if (0..3).any(|i| {
                        positions.iter().all(|p| p[i] < low[i])
                            || positions.iter().all(|p| p[i] > high[i])
                    }) {
                        continue;
                    }
                    let normal = cross(
                        sub(positions[1], positions[0]),
                        sub(positions[2], positions[0]),
                    );
                    let alignment =
                        dot(normal, facing_axis) / (dot(normal, normal).sqrt() * facing_length);
                    let facing = cutoff.map_or(1.0, |[start, scale]| {
                        ((alignment - start) * scale).clamp(0.0, 1.0)
                    });
                    if facing <= 0.0 || !facing.is_finite() || dot(normal, normal) <= 1e-10 {
                        continue;
                    }
                    polygon.clear();
                    polygon.extend(
                        triangle
                            .into_iter()
                            .zip(positions)
                            .map(|(index, position)| {
                                let light_uv = light_uvs
                                    .map_or([0.0; 2], |uv| uv[index as usize].map(f32::from));
                                projector.vertex(position, light_uv)
                            }),
                    );
                    for axis in 0..3 {
                        clip(&polygon, &mut scratch, axis, 0.0, 1.0);
                        clip(&scratch, &mut polygon, axis, 1.0, -1.0);
                    }
                    if polygon.len() < 3 {
                        continue;
                    }
                    let output = projected.entry(key.clone()).or_insert_with(|| {
                        overlay_batch(&name, order, surface, light_uvs.is_some())
                    });
                    let mut emit = |vertices: &[Vertex], fading: bool| -> Result<()> {
                        if vertices.len() < 3 {
                            return Ok(());
                        }
                        self.triangles += vertices.len() - 2;
                        if self.triangles > super::MAX_TRIANGLES {
                            return Err(too_many_triangles(self.triangles as u64));
                        }
                        self.report.projected_overlay_triangles += vertices.len() - 2;
                        append(
                            output,
                            &projector,
                            vertices,
                            facing,
                            fading.then_some(*fade),
                        );
                        Ok(())
                    };
                    if cutoff.is_some() || polygon.iter().all(|v| v.local[2] >= *fade) {
                        emit(&polygon, false)?;
                    } else {
                        // Split at the end of the ramp so alpha is linear on each triangle.
                        clip(&polygon, &mut scratch, 2, *fade, -1.0);
                        emit(&scratch, true)?;
                        clip(&polygon, &mut scratch, 2, *fade, 1.0);
                        emit(&scratch, false)?;
                    }
                }
            }
        }
        batches.append(&mut projected);
        Ok(())
    }
}

fn overlay_batch(
    name: &str,
    order: i32,
    surface: &SurfaceMaterial,
    lightmapped: bool,
) -> MapRenderBatch {
    MapRenderBatch {
        distance_fade: None,
        material: name.to_owned(),
        surface: surface.clone(),
        response: MapMaterialResponse::default(),
        positions: Vec::new(),
        normals: Vec::new(),
        tangents: Vec::new(),
        uvs: Vec::new(),
        uvs2: Vec::new(),
        tints: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        triangles: Vec::new(),
        overlay: true,
        overlay_order: order,
        light: if surface.unlit {
            BatchLight::None
        } else if lightmapped {
            BatchLight::Lightmap {
                coordinates: Vec::new(),
                light: Vec::new(),
            }
        } else {
            BatchLight::Vertex(Vec::new())
        },
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded by the triangle limit and quantized into bytes"
)]
fn append(
    batch: &mut MapRenderBatch,
    projector: &Projector,
    polygon: &[Vertex],
    facing: f32,
    fade: Option<f32>,
) {
    let first = batch.positions.len() as u32;
    let end = first + polygon.len() as u32;
    batch
        .triangles
        .extend((first + 1..end - 1).map(|i| [first, i, i + 1]));
    for vertex in polygon {
        let [x, y, z] = vertex.local;
        batch.positions.push(vertex.position);
        batch.uvs.push(std::array::from_fn(|i| {
            let [low, high] = projector.rect.map(|bound| bound[i]);
            low + (high - low) * [x, 1.0 - y][i]
        }));
        let mut tint = projector.tint;
        tint[3] *= facing * fade.map_or(1.0, |fade| (z / fade).clamp(0.0, 1.0));
        batch
            .tints
            .push(tint.map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8));
        if let BatchLight::Lightmap { coordinates, .. } = &mut batch.light {
            coordinates.push(vertex.light_uv.map(|uv| uv.round() as u16));
        }
    }
}
