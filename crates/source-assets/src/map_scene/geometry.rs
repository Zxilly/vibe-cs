//! The batches of a scene: positions on one grid per batch list, coordinates
//! on a grid per chunk, the streams of each vertex, and batches split to
//! 16-bit indices.
use serde::{Deserialize, Serialize};

use super::{
    encode::Writer,
    format::{Manifest, invalid, view},
    lighting::check_batch_light,
    material::tints,
    rebase::{Rebased, rebase, sampled},
};
use crate::{MapRenderBatch, Result};

/// Index 65535 restarts a primitive in WebGL2, so it cannot name a vertex.
pub(super) const MAX_BATCH_VERTICES: usize = 65_535;

/// What a vertex without a `paint` view reads as.
pub(crate) const UNPAINTED: [u8; 4] = [0, 0, 0, 255];

/// One grid for a whole batch list, so that surfaces lying on each other in
/// different batches are quantised identically: `p = origin + q * step`, in
/// Source units with Z up.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct PositionGrid {
    pub(super) origin: [f32; 3],
    pub(super) step: [f32; 3],
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Batch {
    pub(super) material: usize,
    /// Lies on other geometry, so it needs a depth offset.
    pub(super) overlay: bool,
    /// Where overlays cover each other, the higher order lies on top.
    pub(super) order: i32,
    pub(super) vertex_count: usize,
    pub(super) index_count: usize,
    /// `uv = uv_origin + q * uv_step`.
    pub(super) uv_origin: [f32; 2],
    pub(super) uv_step: [f32; 2],
    /// Four u16 per vertex: the three grid steps, then, on a lit batch, the
    /// unit normal in Source space as two i8, octahedral ([`octahedral`]), or
    /// zero on an unlit one. Under ANGLE's Direct3D 11 backend four words draw
    /// markedly faster than three, and one stream faster than two.
    pub(super) positions: usize,
    /// Two u16 per vertex.
    pub(super) uvs: usize,
    /// The second coordinate set; absent reads as zero.
    pub(super) uvs2: Option<Uvs>,
    /// Four bytes per vertex, sRGB colour and linear alpha; absent when every
    /// vertex is untinted.
    pub(super) tints: Option<usize>,
    /// Four linear bytes per vertex whose meaning the material kind gives;
    /// absent is `(0, 0, 0, 255)`.
    pub(super) paint: Option<usize>,
    /// Four bytes per vertex of painted colour; absent is white.
    pub(super) colors: Option<usize>,
    /// Two u16 per vertex, unsigned normalised lightmap coordinates.
    pub(super) lightmap_uvs: Option<usize>,
    /// Four bytes per vertex: the probes' irradiance as `(rgb / 255)^2 * 4` and
    /// the share of the sun that reaches it. Present on every lit batch; where
    /// the batch is lightmapped its irradiance stands in for the lightmap where
    /// the baker left that unlit, the share of the sun is unused, and it is
    /// zero when the world has no probe volume.
    pub(super) light: Option<usize>,
    /// Four linear bytes per vertex, the baked shadows of the four channels
    /// lights take theirs from, one where shadowed; absent reads as zero.
    /// Only on a lit batch without lightmap coordinates.
    pub(super) shadows: Option<usize>,
    /// Four bytes per vertex: the probes' irradiance off the side the normal
    /// points away from, stored as `light`'s, and zero. Only on a batch of a
    /// material lit from behind ([`Material::lit_from_behind`]) with `light`
    /// and without lightmap coordinates. Where present, the back faces a
    /// two-sided material reverses the normal of take it in place of `light`'s
    /// irradiance, and `light`'s comes through a transmissive one from behind;
    /// absent, the back faces take `light`'s and nothing comes through from
    /// the probes.
    pub(super) back_light: Option<usize>,
    /// u16, counter-clockwise front faces.
    pub(super) indices: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Uvs {
    pub(super) origin: [f32; 2],
    pub(super) step: [f32; 2],
    /// Two u16 per vertex.
    pub(super) offset: usize,
}

const STEPS: f64 = 65_535.0;

const WHITE: [u8; 4] = [255; 4];

/// The smallest and the 65535th step of a grid that spans `low..=high`.
fn axis(low: f32, high: f32) -> (f32, f32) {
    if low > high {
        return (0.0, 1.0);
    }
    #[allow(clippy::cast_possible_truncation, reason = "the step is stored as f32")]
    let step = ((f64::from(high) - f64::from(low)) / STEPS) as f32;
    // A flat axis needs no steps, but a zero one cannot be divided by.
    (low, if step > 0.0 { step } else { 1.0 })
}

fn bounds<const N: usize>(values: impl Iterator<Item = [f32; N]>) -> ([f32; N], [f32; N]) {
    values.fold(
        ([f32::INFINITY; N], [f32::NEG_INFINITY; N]),
        |(low, high), value| {
            (
                std::array::from_fn(|i| low[i].min(value[i])),
                std::array::from_fn(|i| high[i].max(value[i])),
            )
        },
    )
}

pub(super) fn position_grid(batches: &[MapRenderBatch]) -> PositionGrid {
    let (low, high) = bounds(
        batches
            .iter()
            .flat_map(|batch| batch.positions.iter().copied()),
    );
    let axes: [(f32, f32); 3] = std::array::from_fn(|i| axis(low[i], high[i]));
    PositionGrid {
        origin: axes.map(|(origin, _)| origin),
        step: axes.map(|(_, step)| step),
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the u16 range first"
)]
fn quantise(value: f32, origin: f32, step: f32) -> u16 {
    ((f64::from(value) - f64::from(origin)) / f64::from(step))
        .round()
        .clamp(0.0, STEPS) as u16
}

/// A unit normal on the octahedron `|x| + |y| + |z| = 1`, the half below
/// `z = 0` folded over the corners of the half above, as two signed normalised
/// bytes. Axes come out exact.
pub(super) fn octahedral([x, y, z]: [f32; 3]) -> [i8; 2] {
    let sign = |value: f32| if value >= 0.0 { 1.0 } else { -1.0 };
    let length = x.abs() + y.abs() + z.abs();
    let (x, y) = (x / length, y / length);
    let folded = if z < 0.0 {
        [(1.0 - y.abs()) * sign(x), (1.0 - x.abs()) * sign(y)]
    } else {
        [x, y]
    };
    #[allow(
        clippy::cast_possible_truncation,
        reason = "clamped to the i8 range first"
    )]
    folded.map(|part| (part * 127.0).round().clamp(-127.0, 127.0) as i8)
}

fn error(value: f32, q: u16, origin: f32, step: f32) -> f32 {
    #[allow(clippy::cast_possible_truncation, reason = "a small difference")]
    let error =
        (f64::from(origin) + f64::from(q) * f64::from(step) - f64::from(value)).abs() as f32;
    error
}

/// The source vertices and local indices of one batch of at most 65535 vertices.
#[derive(Debug, Default)]
pub(super) struct Chunk {
    pub(super) vertices: Vec<u32>,
    pub(super) indices: Vec<u16>,
}

/// Cut a batch into chunks of 16-bit indices, keeping the triangle order. A
/// vertex that triangles of two chunks share is copied into both.
pub(super) fn split(
    vertex_count: usize,
    triangles: &[[u32; 3]],
    mut emit: impl FnMut(&Chunk) -> Result<()>,
) -> Result<()> {
    const UNUSED: u16 = u16::MAX;
    let mut local = vec![UNUSED; vertex_count];
    let mut chunk = Chunk::default();
    for triangle in triangles {
        let new = triangle
            .iter()
            .filter(|&&vertex| local[vertex as usize] == UNUSED)
            .count();
        if chunk.vertices.len() + new > MAX_BATCH_VERTICES {
            emit(&chunk)?;
            for &vertex in &chunk.vertices {
                local[vertex as usize] = UNUSED;
            }
            chunk.vertices.clear();
            chunk.indices.clear();
        }
        for &vertex in triangle {
            let slot = &mut local[vertex as usize];
            if *slot == UNUSED {
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "the chunk is flushed before it exceeds MAX_BATCH_VERTICES"
                )]
                let index = chunk.vertices.len() as u16;
                *slot = index;
                chunk.vertices.push(vertex);
            }
            chunk.indices.push(*slot);
        }
    }
    if !chunk.indices.is_empty() {
        emit(&chunk)?;
    }
    Ok(())
}

/// What the chunks of one source batch share.
struct Source<'a> {
    batch: &'a MapRenderBatch,
    rebased: &'a Rebased,
    /// The tint of each vertex as stored.
    tints: &'a [[u8; 4]],
    material: usize,
    grid: PositionGrid,
    /// Texels per coordinate unit of each set, to express its error in.
    texels: [[f32; 2]; 2],
}

/// The chunks written for one batch list.
#[derive(Default)]
struct Written {
    batches: Vec<Batch>,
    max_position_error: f32,
}

impl Writer {
    pub(super) fn batches(
        &mut self,
        batches: Vec<MapRenderBatch>,
        grid: PositionGrid,
    ) -> Result<(Vec<Batch>, f32)> {
        let mut written = Written::default();
        for batch in batches {
            self.batch(&batch, grid, &mut written)?;
        }
        Ok((written.batches, written.max_position_error))
    }

    fn batch(
        &mut self,
        batch: &MapRenderBatch,
        grid: PositionGrid,
        written: &mut Written,
    ) -> Result<()> {
        let tints = tints(batch);
        let tinted = tints.iter().any(|&tint| tint != WHITE);
        let material = self.material(&batch.surface, tinted)?;
        let transforms = sampled(&batch.surface);
        let top = self.manifest.materials[material]
            .texture
            .map(|texture| &self.manifest.textures[texture].mips[0]);
        #[allow(clippy::cast_precision_loss, reason = "a texture edge")]
        let [width, height] = top.map_or([0.0; 2], |top| [top.width as f32, top.height as f32]);
        let texels = transforms.map(|set| {
            std::array::from_fn(|axis| {
                set.iter()
                    .map(|rows| (width * rows[0][axis]).hypot(height * rows[1][axis]))
                    .fold(0.0, f32::max)
            })
        });
        let rebased = rebase(&batch.surface, &batch.uvs, &batch.uvs2, &batch.triangles)?;
        let source = Source {
            batch,
            rebased: &rebased,
            tints: &tints,
            material,
            grid,
            texels,
        };
        for triangles in &rebased.groups {
            split(batch.positions.len(), triangles, |chunk| {
                self.chunk(&source, chunk, written)
            })?;
        }
        Ok(())
    }

    /// One coordinate set of a chunk, on a grid of its own.
    fn coordinates(
        &mut self,
        coordinates: &[[f32; 2]],
        texels: [f32; 2],
        chunk: &Chunk,
    ) -> Result<Uvs> {
        let coordinate = |vertex: u32| coordinates[vertex as usize];
        let (low, high) = bounds(chunk.vertices.iter().map(|&vertex| coordinate(vertex)));
        let axes: [(f32, f32); 2] = std::array::from_fn(|i| axis(low[i], high[i]));
        let mut quantised = Vec::with_capacity(chunk.vertices.len() * 4);
        for &vertex in &chunk.vertices {
            let uv = coordinate(vertex);
            for i in 0..2 {
                let (origin, step) = axes[i];
                let q = quantise(uv[i], origin, step);
                quantised.extend_from_slice(&q.to_le_bytes());
                self.stats.max_uv_error_texels = self
                    .stats
                    .max_uv_error_texels
                    .max(error(uv[i], q, origin, step) * texels[i]);
            }
        }
        Ok(Uvs {
            origin: axes.map(|(origin, _)| origin),
            step: axes.map(|(_, step)| step),
            offset: self.view(quantised)?,
        })
    }

    /// Four bytes per vertex of a chunk, left out when there are none or every
    /// vertex holds `absent`, which is what an absent view reads as; `None`
    /// where an absent view means something else.
    fn stream(
        &mut self,
        values: &[[u8; 4]],
        absent: Option<[u8; 4]>,
        chunk: &Chunk,
    ) -> Result<Option<usize>> {
        if values.is_empty()
            || absent.is_some_and(|absent| {
                chunk
                    .vertices
                    .iter()
                    .all(|&vertex| values[vertex as usize] == absent)
            })
        {
            return Ok(None);
        }
        self.view(
            chunk
                .vertices
                .iter()
                .flat_map(|&vertex| values[vertex as usize]),
        )
        .map(Some)
    }

    fn chunk(&mut self, source: &Source<'_>, chunk: &Chunk, written: &mut Written) -> Result<()> {
        let &Source {
            batch,
            rebased,
            tints,
            material,
            grid,
            texels,
        } = source;
        let mut positions = Vec::with_capacity(chunk.vertices.len() * 8);
        for &vertex in &chunk.vertices {
            let position = batch.positions[vertex as usize];
            for (i, value) in position.into_iter().enumerate() {
                let (origin, step) = (grid.origin[i], grid.step[i]);
                let q = quantise(value, origin, step);
                positions.extend_from_slice(&q.to_le_bytes());
                written.max_position_error = written
                    .max_position_error
                    .max(error(value, q, origin, step));
            }
            // An unlit batch has no normals; a lit one has one per vertex (map_render/batch.rs).
            let normal = if batch.normals.is_empty() {
                [0; 2]
            } else {
                octahedral(batch.normals[vertex as usize])
            };
            positions.extend(normal.into_iter().flat_map(i8::to_le_bytes));
        }

        let positions = self.view(positions)?;
        let uvs = self.coordinates(&rebased.uvs, texels[0], chunk)?;
        let uvs2 = (!rebased.uvs2.is_empty())
            .then(|| self.coordinates(&rebased.uvs2, texels[1], chunk))
            .transpose()?;
        let tints = self.stream(tints, Some(WHITE), chunk)?;
        let paint = self.stream(&batch.paint, Some(UNPAINTED), chunk)?;
        let colors = self.stream(&batch.colors, Some(WHITE), chunk)?;
        let (lightmap_uvs, light) = self.light_views(batch, chunk)?;
        let shadows = self.stream(&batch.shadows, Some([0; 4]), chunk)?;
        // Its presence says the back faces take it in place of the light.
        let back_light = self.stream(&batch.back_light, None, chunk)?;
        let indices = self.view(chunk.indices.iter().flat_map(|index| index.to_le_bytes()))?;
        self.stats.vertices += chunk.vertices.len() as u64;
        self.stats.triangles += chunk.indices.len() as u64 / 3;
        written.batches.push(Batch {
            material,
            overlay: batch.overlay || batch.surface.overlay,
            order: batch.overlay_order,
            vertex_count: chunk.vertices.len(),
            index_count: chunk.indices.len(),
            uv_origin: uvs.origin,
            uv_step: uvs.step,
            positions,
            uvs: uvs.offset,
            uvs2,
            tints,
            paint,
            colors,
            lightmap_uvs,
            light,
            shadows,
            back_light,
            indices,
        });
        Ok(())
    }
}

/// `p = origin + q * step` spans the batches only with positive steps.
pub(super) fn check_grid(grid: PositionGrid) -> Result<()> {
    if grid.step.iter().any(|&step| step <= 0.0) {
        return Err(invalid("position grid step"));
    }
    Ok(())
}

pub(super) fn check_batch(
    manifest: &Manifest,
    batch: &Batch,
    binary: &[u8],
    lightmapped: bool,
) -> Result<()> {
    let material = manifest
        .materials
        .get(batch.material)
        .ok_or_else(|| invalid("material reference"))?;
    let vertices = batch.vertex_count;
    if !(1..=MAX_BATCH_VERTICES).contains(&vertices)
        || batch.index_count == 0
        || !batch.index_count.is_multiple_of(3)
        || batch.index_count > binary.len() / 2
    {
        return Err(invalid("batch counts"));
    }
    view(binary, batch.positions, vertices * 8)?;
    view(binary, batch.uvs, vertices * 4)?;
    if let Some(uvs2) = &batch.uvs2 {
        view(binary, uvs2.offset, vertices * 4)?;
    }
    for stream in [
        batch.tints,
        batch.paint,
        batch.colors,
        batch.lightmap_uvs,
        batch.light,
        batch.shadows,
        batch.back_light,
    ]
    .into_iter()
    .flatten()
    {
        view(binary, stream, vertices * 4)?;
    }
    check_batch_light(batch, material, lightmapped)?;
    let indices = view(binary, batch.indices, batch.index_count * 2)?;
    if indices
        .as_chunks::<2>()
        .0
        .iter()
        .any(|&index| usize::from(u16::from_le_bytes(index)) >= vertices)
    {
        return Err(invalid("index outside its batch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
