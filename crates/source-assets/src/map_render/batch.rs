//! The batches a world is drawn in: one per material and draw order, holding
//! the streams of every vertex placed with it. Translucent surfaces get one
//! batch per place they lie in, so that they can be drawn back to front.
use std::rc::Rc;

use super::{
    Assembler, AssetSource, MAX_TRIANGLES, Placement, Transform, invalid, model::Draw,
    streams::Painted, too_many_triangles,
};
use crate::{
    AlphaMode, Result, SkipReason, SourceAssetError, SurfaceMaterial,
    map_scene::{Blend, UNPAINTED},
    material::{self, ResolvedMaterial},
    vector::{cross, dot, sub},
};

/// What a batch is found by: overlay order, material, overlay, where its light
/// comes from (probes 0, lightmap 1, vertex stream 2), and for a translucent
/// surface the cell it lies in.
pub(super) type BatchKey = (i32, String, bool, u8, Option<[i32; 3]>);

// Three draws blended meshes back to front by the centre of their bounds, and
// the triangles inside one mesh in the order they were placed. Translucent
// surfaces whose centres lie in different cells of this size get meshes of
// their own; within a cell, placement order decides.
const SORT_CELL: f32 = 512.0;

/// Triangles sharing one material, already placed in the world.
#[derive(Debug)]
pub(crate) struct MapRenderBatch {
    /// Source resource name (`materials/....vmat`); the compiled entry appends
    /// `_c`. Placement overrides and skins are already applied.
    pub(crate) material: String,
    /// How to draw that material.
    pub(crate) surface: SurfaceMaterial,
    /// The placement is a decal lying on other geometry, so it needs a depth
    /// offset to win against the surface under it.
    pub(crate) overlay: bool,
    /// Where decals cover each other, the higher order lies on top.
    pub(crate) overlay_order: i32,
    pub(crate) positions: Vec<[f32; 3]>,
    /// Unit normals in world space, parallel to `positions` on a lit batch
    /// and empty on an unlit one. The stored normals of the model where it has
    /// them, otherwise the area-weighted normals of the draw's placed faces.
    pub(crate) normals: Vec<[f32; 3]>,
    /// The coordinate set the material's colour texture is laid out on, as
    /// stored, with the origin at the texture's top left.
    pub(crate) uvs: Vec<[f32; 2]>,
    /// Per-vertex placement tint: sRGB colour, linear alpha. The material's own
    /// colour parameters are not included.
    pub(crate) tints: Vec<[u8; 4]>,
    /// The second coordinate set, for materials that sample it as well; `uvs`
    /// then holds the first one. This and
    /// the two streams below are empty or hold one value per vertex: a draw
    /// without the stream inside a batch that has it is filled with what an
    /// absent stream reads as.
    pub(crate) uvs2: Vec<[f32; 2]>,
    /// Linear weights whose meaning the material kind gives; absent is
    /// `(0, 0, 0, 255)`.
    pub(crate) paint: Vec<[u8; 4]>,
    /// Painted vertex colour as stored; absent is white.
    pub(crate) colors: Vec<[u8; 4]>,
    pub(crate) light: BatchLight,
    /// The baked shadows of the four light channels at each vertex of a batch
    /// lit per vertex, from the probes, one where shadowed; empty unless the
    /// map draws a light that has baked shadows.
    pub(crate) shadows: Vec<[u8; 4]>,
    /// The probes' light off the back of a probe-lit batch whose surface is
    /// lit from behind (`SurfaceMaterial::lit_from_behind`), as
    /// [`BatchLight::Vertex`] holds the front's; empty otherwise.
    pub(crate) back_light: Vec<[u8; 4]>,
    /// Counter-clockwise front faces.
    pub(crate) triangles: Vec<[u32; 3]>,
}

/// The baked light of a batch's vertices. Every vertex of a lit material has
/// the light of the probes around it, and where the draw is lightmapped its
/// lightmap coordinates as well; a batch of an unlit material has neither.
#[derive(Debug, Default)]
pub(crate) enum BatchLight {
    #[default]
    None,
    /// Lightmap coordinates as stored, unsigned normalised, and the probe
    /// light, whose irradiance stands in wherever the baker left the lightmap
    /// unlit (`probes::unbaked`); all zero without probe volumes.
    Lightmap {
        coordinates: Vec<[u16; 2]>,
        light: Vec<[u8; 4]>,
    },
    /// Irradiance as `(rgb / 255)^2 * 4` and the visible share of the sun.
    Vertex(Vec<[u8; 4]>),
    /// As `Vertex`, its irradiance baked into the draws' own vertex streams
    /// rather than sampled from the probes, which give the share of the sun.
    Stream(Vec<[u8; 4]>),
}

impl<S: AssetSource> Assembler<'_, S> {
    fn material(&mut self, name: &str) -> Result<Rc<ResolvedMaterial>> {
        if let Some(material) = self.materials.get(name) {
            return Ok(Rc::clone(material));
        }
        let resolved = match self.source.data(name) {
            Ok(data) => material::resolve(name, data.as_ref())
                .unwrap_or(ResolvedMaterial::Skip(SkipReason::Unsupported)),
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => ResolvedMaterial::Skip(SkipReason::Unreadable),
        };
        let resolved = Rc::new(resolved);
        self.materials.insert(name.to_owned(), Rc::clone(&resolved));
        Ok(resolved)
    }

    pub(super) fn place(
        &mut self,
        draw: &Draw,
        placement: &Placement<'_>,
        painted: &Painted<'_>,
    ) -> Result<()> {
        let name = placement.material;
        if name.is_empty() || draw.triangles.is_empty() {
            return Ok(());
        }
        let resolved = self.material(name)?;
        let surface = match resolved.as_ref() {
            ResolvedMaterial::Surface(surface) if !(self.sky && surface.is_effect_sheet()) => {
                Ok(surface)
            }
            // The sky's effect sheets are haze and glow cards: drawn without
            // their masks and fades they turn the upper sky grey.
            ResolvedMaterial::Surface(_) => Err(SkipReason::SkyHaze),
            &ResolvedMaterial::Skip(reason) => Err(reason),
        };
        let surface = match surface {
            Ok(surface) => surface,
            Err(reason) => {
                self.report
                    .skip_material(name, reason, draw.triangles.len() as u64);
                return Ok(());
            }
        };

        self.triangles += draw.triangles.len();
        if self.triangles > MAX_TRIANGLES {
            return Err(too_many_triangles(self.triangles as u64));
        }
        let transform = placement.transform;
        let placed = draw
            .positions
            .iter()
            .map(|&position| {
                let mut placed = transform.apply(position);
                placed[2] += surface.lift;
                if placed.iter().any(|value| !value.is_finite()) {
                    return Err(invalid("placed vertex is not finite"));
                }
                Ok(placed)
            })
            .collect::<Result<Vec<_>>>()?;
        let unlit = surface.unlit;
        // The lightmap wins over a stream the draw's flag asks for, and loses to
        // one an override marks (`WorldLightingInfo.CreateShaderArguments`,
        // `RenderableMesh.UseBakedLightingFromVertexStream`).
        let lightmappable = self.lightmapped && !draw.lightmap_uvs.is_empty();
        let streamed = !unlit && !painted.lighting.is_empty() && (painted.forced || !lightmappable);
        let lightmapped = !unlit && !streamed && lightmappable;
        // Water and decals are layered by rank, not by distance.
        let sorted = surface.alpha == AlphaMode::Blend
            && surface.water.is_none()
            && !placement.overlay
            && !surface.overlay;
        let batch = self
            .batches
            .entry((
                placement.overlay_order,
                name.to_owned(),
                placement.overlay,
                u8::from(lightmapped) + 2 * u8::from(streamed),
                sorted.then(|| sort_cell(&placed)),
            ))
            .or_insert_with(|| MapRenderBatch {
                material: name.to_owned(),
                surface: surface.clone(),
                overlay: placement.overlay,
                overlay_order: placement.overlay_order,
                positions: Vec::new(),
                normals: Vec::new(),
                uvs: Vec::new(),
                tints: Vec::new(),
                uvs2: Vec::new(),
                paint: Vec::new(),
                colors: Vec::new(),
                light: if unlit {
                    BatchLight::None
                } else if streamed {
                    BatchLight::Stream(Vec::new())
                } else if lightmapped {
                    // Its light is baked like the vertex light below.
                    BatchLight::Lightmap {
                        coordinates: Vec::new(),
                        light: Vec::new(),
                    }
                } else {
                    // Baked once everything is placed.
                    BatchLight::Vertex(Vec::new())
                },
                shadows: Vec::new(),
                back_light: Vec::new(),
                triangles: Vec::new(),
            });
        match &mut batch.light {
            BatchLight::Lightmap { coordinates, .. } => {
                coordinates.extend_from_slice(&draw.lightmap_uvs);
            }
            BatchLight::Stream(light) => light.extend_from_slice(&painted.lighting),
            BatchLight::None | BatchLight::Vertex(_) => {}
        }
        self.report.lighting.vertex_lit_draws += usize::from(streamed);
        self.report.lighting.flagged_vertex_light_draws += usize::from(!unlit && draw.stream_lit);
        self.report.lighting.unread_vertex_light_draws +=
            usize::from(!unlit && !lightmapped && draw.stream_lit && painted.lighting.is_empty());
        self.report.lighting.draws_without_lightmap_uv +=
            usize::from(!unlit && draw.unread_lightmap_uvs);
        let first = u32::try_from(batch.positions.len())
            .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
        // A mirrored placement turns the faces inside out unless the winding is
        // reversed with it.
        let mirrored = transform.determinant() < 0.0;
        let triangles = draw
            .triangles
            .iter()
            .map(|&[a, b, c]| if mirrored { [a, c, b] } else { [a, b, c] })
            .collect::<Vec<_>>();
        if !unlit {
            batch
                .normals
                .extend(placed_normals(draw, &transform, &placed, &triangles));
        }
        batch.positions.extend(placed);
        let second = surface.uv_set == 2 && !draw.second_uvs.is_empty();
        batch
            .uvs
            .extend_from_slice(if second { &draw.second_uvs } else { &draw.uvs });
        let mut has_uv = if surface.water.is_some() {
            true
        } else if surface.uv_set == 2 {
            second
        } else {
            draw.has_uv
        };
        // Streams are only kept for the materials that sample them, and every
        // draw of such a batch fills them.
        let vertices = draw.positions.len();
        let blend = surface.blend.as_deref();
        if blend.is_some_and(samples_second_set) {
            has_uv &= !draw.second_uvs.is_empty();
            extend(&mut batch.uvs2, &draw.second_uvs, [0.0; 2], vertices);
        }
        // One height layer alone is not weighted, only coloured by the paint.
        let layered = match blend {
            Some(Blend::Height { layers, .. }) => layers.len() > 1,
            Some(Blend::Mask { .. }) => true,
            _ => false,
        };
        if layered || surface.water.is_some() {
            extend(&mut batch.paint, &painted.paint, UNPAINTED, vertices);
        }
        if matches!(blend, Some(Blend::Height { .. })) {
            extend(&mut batch.colors, &painted.colors, [255; 4], vertices);
        }
        if layered && painted.paint.is_empty() {
            self.report.unpainted_blend_triangles += draw.triangles.len() as u64;
        }
        let tint = std::array::from_fn(|channel| {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the byte range first"
            )]
            let byte = (placement.tint[channel] * draw.tint[channel] * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            byte
        });
        batch
            .tints
            .extend(std::iter::repeat_n(tint, draw.positions.len()));
        batch.triangles.extend(
            triangles
                .iter()
                .map(|triangle| triangle.map(|vertex| first + vertex)),
        );

        self.report.placed_draws += 1;
        self.report.transformed_draws += usize::from(transform != Transform::IDENTITY);
        self.report.mirrored_draws += usize::from(mirrored);
        self.report.draws_without_uv += usize::from(!has_uv);
        Ok(())
    }
}

/// The cell of [`SORT_CELL`] that holds the centre of a draw's bounds.
fn sort_cell(placed: &[[f32; 3]]) -> [i32; 3] {
    let (low, high) = placed.iter().fold(
        ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
        |(low, high), point| {
            (
                std::array::from_fn(|axis| low[axis].min(point[axis])),
                std::array::from_fn(|axis| high[axis].max(point[axis])),
            )
        },
    );
    #[allow(
        clippy::cast_possible_truncation,
        reason = "placed vertices are finite and within the map"
    )]
    std::array::from_fn(|axis| (f32::midpoint(low[axis], high[axis]) / SORT_CELL).floor() as i32)
}

/// The unit normals of a draw's vertices as placed. Stored normals turn with
/// the inverse transpose of the placement: its cofactor matrix, negated where
/// it mirrors. Without them, the faces around each vertex give it their
/// area-weighted normal, wound as drawn. Up where neither says anything.
fn placed_normals(
    draw: &Draw,
    transform: &Transform,
    placed: &[[f32; 3]],
    triangles: &[[u32; 3]],
) -> Vec<[f32; 3]> {
    if draw.normals.is_empty() {
        return face_normals(placed, triangles);
    }
    let [x, y, z] = transform.0.map(|row| [row[0], row[1], row[2]]);
    let sign = if transform.determinant() < 0.0 {
        -1.0
    } else {
        1.0
    };
    let rows = [cross(y, z), cross(z, x), cross(x, y)].map(|row| row.map(|part| part * sign));
    draw.normals
        .iter()
        .map(|&normal| unit(rows.map(|row| dot(row, normal))))
        .collect()
}

/// Each vertex's normal from the faces around it, weighted by their area and
/// wound as drawn; up where no face says anything.
fn face_normals(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut sums = vec![[0.0; 3]; positions.len()];
    for triangle in triangles {
        let [a, b, c] = triangle.map(|vertex| positions[vertex as usize]);
        let face = cross(sub(b, a), sub(c, a));
        for &vertex in triangle {
            let sum: &mut [f32; 3] = &mut sums[vertex as usize];
            *sum = std::array::from_fn(|axis| sum[axis] + face[axis]);
        }
    }
    sums.into_iter().map(unit).collect()
}

fn unit(vector: [f32; 3]) -> [f32; 3] {
    let length = dot(vector, vector).sqrt();
    if length > 0.0 && length.is_finite() {
        vector.map(|part| part / length)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Whether a blend reads the second coordinate set besides the first.
fn samples_second_set(blend: &Blend<String>) -> bool {
    match blend {
        Blend::Mask { .. } => false,
        Blend::Decal { .. } => true,
        Blend::Height {
            layers, overlay, ..
        } => {
            layers.iter().any(|layer| layer.params.uv_set == 2)
                || overlay.as_ref().is_some_and(|o| o.params.uv_set == 2)
        }
    }
}

/// Append a draw's values of a stream, or what an absent stream reads as.
fn extend<T: Copy>(stream: &mut Vec<T>, values: &[T], absent: T, vertices: usize) {
    if values.is_empty() {
        stream.extend(std::iter::repeat_n(absent, vertices));
    } else {
        stream.extend_from_slice(values);
    }
}

#[cfg(test)]
mod tests;
