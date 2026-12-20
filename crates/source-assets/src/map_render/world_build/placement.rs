//! Placing decoded draw calls into material-grouped render batches.
use crate::{
    Result, SkipReason, SourceAssetError,
    map_scene::{Blend, SurfaceLayer},
    material::ResolvedMaterial,
};

use super::{
    super::{
        BatchLight, DrawMembership, MAX_TRIANGLES, MapRenderBatch, SkippedMaterial, UNPAINTED,
        WorldVisibility,
        model::{Draw, Model},
        streams::Painted,
    },
    Assembler, AssetSource, Transform, invalid, too_many_triangles,
};

pub(in crate::map_render) struct Placement<'a> {
    pub(in crate::map_render) distance_fade: Option<[f32; 5]>,
    pub(in crate::map_render) transform: Transform,
    pub(in crate::map_render) tint: [f32; 4],
    pub(in crate::map_render) material: &'a str,
    pub(in crate::map_render) overlay: bool,
    pub(in crate::map_render) overlay_order: i32,
}

impl<S: AssetSource> Assembler<'_, S> {
    pub(in crate::map_render) fn place(
        &mut self,
        draw: &Draw,
        placement: &Placement<'_>,
        painted: &Painted<'_>,
    ) -> Result<()> {
        self.place_with_visibility(draw, placement, painted, None)
    }

    pub(in crate::map_render) fn place_with_visibility(
        &mut self,
        draw: &Draw,
        placement: &Placement<'_>,
        painted: &Painted<'_>,
        visibility: Option<(&mut WorldVisibility, &[u16])>,
    ) -> Result<()> {
        let name = placement.material;
        if name.is_empty() || draw.triangles.is_empty() {
            return Ok(());
        }
        let resolved = self.material(name)?;
        let surface = match &resolved.0 {
            ResolvedMaterial::Surface(surface)
                if !(self.sky && surface.shader == "csgo_effects") =>
            {
                Ok(surface.as_ref())
            }
            // The sky's effect sheets are haze and glow cards: drawn without
            // their masks and fades they turn the upper sky grey.
            ResolvedMaterial::Surface(_) => Err(SkipReason::SkyHaze),
            &ResolvedMaterial::Skip(reason) => Err(reason),
        };
        let surface = match surface {
            Ok(surface) => surface,
            Err(reason) => {
                let skipped = self
                    .report
                    .skipped_materials
                    .entry(name.to_owned())
                    .or_insert(SkippedMaterial {
                        reason,
                        triangles: 0,
                    });
                skipped.triangles = skipped
                    .triangles
                    .saturating_add(draw.triangles.len() as u64);
                return Ok(());
            }
        };

        self.triangles += draw.triangles.len();
        if self.triangles > MAX_TRIANGLES {
            return Err(too_many_triangles(self.triangles as u64));
        }
        let lightmapped = !surface.unlit && self.lightmapped && !draw.lightmap_uvs.is_empty();
        let unlit = surface.unlit;
        let authored_normals = !draw.normals.is_empty()
            && (resolved.1.effects.foliage.is_some() || draw.has_smooth_normals());
        let batch = self
            .batches
            .entry((
                placement.overlay_order,
                name.to_owned(),
                placement.overlay,
                lightmapped,
                authored_normals,
                placement.distance_fade.map(|fade| fade.map(f32::to_bits)),
            ))
            .or_insert_with(|| MapRenderBatch {
                distance_fade: placement.distance_fade,
                material: name.to_owned(),
                surface: surface.clone(),
                response: resolved.1.clone(),
                overlay: placement.overlay,
                overlay_order: placement.overlay_order,
                positions: Vec::new(),
                normals: Vec::new(),
                tangents: Vec::new(),
                uvs: Vec::new(),
                tints: Vec::new(),
                uvs2: Vec::new(),
                paint: Vec::new(),
                colors: Vec::new(),
                light: if unlit {
                    BatchLight::None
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
                triangles: Vec::new(),
            });
        if let BatchLight::Lightmap { coordinates, .. } = &mut batch.light {
            coordinates.extend_from_slice(&draw.lightmap_uvs);
        }
        self.report.lighting.draws_without_lightmap_uv +=
            usize::from(!unlit && draw.unread_lightmap_uvs);
        let first = u32::try_from(batch.positions.len())
            .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
        let transform = placement.transform;
        let mirrored = transform.determinant() < 0.0;
        if authored_normals {
            let matrix = transform.normal_transform(mirrored);
            batch.normals.extend(
                draw.normals.iter().map(|normal| {
                    matrix.map(|row| row.iter().zip(normal).map(|(a, b)| a * b).sum())
                }),
            );
        }
        if !draw.tangents.is_empty() || !batch.tangents.is_empty() {
            // Earlier draws of the batch that had none read as zero.
            batch.tangents.resize(first as usize, [0.0; 4]);
            if draw.tangents.is_empty() {
                batch
                    .tangents
                    .extend(std::iter::repeat_n([0.0; 4], draw.positions.len()));
            } else {
                batch.tangents.extend(
                    draw.tangents
                        .iter()
                        .map(|&tangent| transform.place_tangent(tangent, mirrored)),
                );
            }
        }
        for &position in &draw.positions {
            let mut placed = transform.apply(position);
            placed[2] += surface.lift;
            if placed.iter().any(|value| !value.is_finite()) {
                return Err(invalid("placed vertex is not finite"));
            }
            batch.positions.push(placed);
        }
        let second = surface.second_uv_set && !draw.second_uvs.is_empty();
        let uv_factor = surface.uv_model_scale_axes.map(|axis| {
            axis.map_or(1.0, |axis| {
                transform
                    .0
                    .map(|row| row[axis])
                    .iter()
                    .map(|v| v * v)
                    .sum::<f32>()
                    .sqrt()
            })
        });
        let scale_uv = |uv: [f32; 2]| [uv[0] * uv_factor[0], uv[1] * uv_factor[1]];
        let primary = if second { &draw.second_uvs } else { &draw.uvs };
        batch.uvs.extend(primary.iter().copied().map(scale_uv));
        let mut has_uv = if surface.water.is_some() {
            true
        } else if surface.second_uv_set {
            second
        } else {
            draw.has_uv
        };
        // Streams are only kept for the materials that sample them, and every
        // draw of such a batch fills them.
        let vertices = draw.positions.len();
        let blend = surface.blend.as_deref();
        let blend_uv2 = blend.is_some_and(samples_second_set);
        if blend_uv2
            || batch
                .response
                .effects
                .self_illum
                .as_ref()
                .is_some_and(|effect| effect.use_secondary_uv)
            || batch
                .response
                .detail
                .iter()
                .any(|detail| detail.uv_set == 2 || detail.mask_uv_set == 2)
            || surface
                .surface_layers
                .iter()
                .flat_map(SurfaceLayer::coordinates)
                .any(|(set, _)| set == 2)
        {
            has_uv &= !blend_uv2 || !draw.second_uvs.is_empty();
            let alternate = if second { &draw.uvs } else { &draw.second_uvs };
            if blend_uv2
                && surface.uv_model_scale_axes.iter().any(Option::is_some)
                && !alternate.is_empty()
            {
                batch.uvs2.extend(alternate.iter().copied().map(scale_uv));
            } else {
                extend(&mut batch.uvs2, alternate, [0.0; 2], vertices);
            }
        }
        let layered = matches!(blend, Some(Blend::Height { .. } | Blend::Mask { .. }));
        if layered || surface.water.is_some() || surface.wetness.is_some() {
            extend(&mut batch.paint, &painted.paint, UNPAINTED, vertices);
        }
        if matches!(blend, Some(Blend::Height { .. })) || surface.shader == "csgo_effects" {
            extend(&mut batch.colors, &painted.colors, [255; 4], vertices);
        } else if batch
            .response
            .effects
            .foliage
            .as_ref()
            .is_some_and(|effect| effect.wind.is_some())
        {
            extend(&mut batch.colors, &painted.colors, [0; 4], vertices);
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
        // A mirrored placement turns the faces inside out unless the winding is
        // reversed with it.
        batch
            .triangles
            .extend(draw.triangles.iter().map(|&[a, b, c]| {
                let [b, c] = if mirrored { [c, b] } else { [b, c] };
                [first + a, first + b, first + c]
            }));
        if let Some((world, clusters)) =
            visibility.filter(|(_, clusters)| !clusters.is_empty() && !clusters.contains(&0))
        {
            let end_vertex = u32::try_from(batch.positions.len())
                .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
            world
                .draws
                .entry(batch.key())
                .or_default()
                .push(DrawMembership {
                    first_vertex: first,
                    end_vertex,
                    clusters: clusters.to_vec(),
                });
        }

        self.report.placed_draws += 1;
        self.report.transformed_draws += usize::from(transform != Transform::IDENTITY);
        self.report.mirrored_draws += usize::from(mirrored);
        self.report.draws_without_uv += usize::from(!has_uv);
        Ok(())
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

impl Placement<'_> {
    /// `[x, y, z, start, end]`: the centre of the model's shown meshes where
    /// placed, and the authored fade distances. `None` without a positive end;
    /// a negative start fades nothing before the end.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "authored single-precision distances"
    )]
    pub(in crate::map_render) fn fade(
        model: &Model,
        transform: Transform,
        start: f64,
        end: f64,
    ) -> Option<[f32; 5]> {
        (end > 0.0 && end <= f64::from(f32::MAX)).then(|| {
            // Baked placements can hold world-space vertices with an identity
            // transform, so the centre comes from the placed vertices.
            let mut low = [f32::INFINITY; 3];
            let mut high = [f32::NEG_INFINITY; 3];
            for position in model
                .meshes
                .iter()
                .filter(|mesh| mesh.shown)
                .flat_map(|mesh| &mesh.draws)
                .flat_map(|draw| &draw.positions)
            {
                let placed = transform.apply(*position);
                for axis in 0..3 {
                    low[axis] = low[axis].min(placed[axis]);
                    high[axis] = high[axis].max(placed[axis]);
                }
            }
            let [x, y, z] = if low[0].is_finite() {
                std::array::from_fn(|axis| low[axis].midpoint(high[axis]))
            } else {
                transform.apply([0.0; 3])
            };
            let start = if start < 0.0 { end } else { start.min(end) };
            [x, y, z, start as f32, end as f32]
        })
    }
}
