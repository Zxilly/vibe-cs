//! Probe volume sampling, vertex baking, actor grids, and native `RGB9_E5` extraction.
use rayon::prelude::*;

use crate::{
    Result,
    bc6h::decode_bc6h_block,
    map_scene::{ACTOR_GRID_MAX_CELLS, ACTOR_GRID_MAX_EDGE, ActorLighting, bounds},
};

use super::{
    super::{BatchLight, MapRenderBatch, lighting::unusable},
    ACTOR_GRID_STEP, Blocks, DIAGONAL, PROBE_LIFT, Probes, Sample, UNPROBED_IRRADIANCE,
    atlas::Cache,
    encode, encode_grid, normals, rgb9e5,
    volume::Volume,
};

impl Probes {
    /// Average the six faces of the local ambient cube for moving actors. Use
    /// a coarser grid if the map bounds would otherwise make the artifact huge.
    pub(in crate::map_render) fn actor_lighting(
        &self,
        batches: &[MapRenderBatch],
    ) -> Option<ActorLighting<Vec<[u8; 4]>>> {
        if self.volumes.is_empty() {
            return None;
        }
        // Outdoor volumes can span several times the bounds of playable
        // geometry. Allocate probes only around the world the player inhabits.
        let (low, high) = bounds(
            batches
                .iter()
                .flat_map(|batch| batch.positions.iter().copied()),
        );
        let ranges: [[f32; 2]; 3] =
            std::array::from_fn(|axis| [low[axis] - ACTOR_GRID_STEP, high[axis] + ACTOR_GRID_STEP]);
        if ranges.iter().flatten().any(|value| !value.is_finite()) {
            return None;
        }
        let origin = ranges.map(|[low, _]| low);
        let mut step = f64::from(ACTOR_GRID_STEP);
        let dimensions = loop {
            let cells =
                ranges.map(|[low, high]| ((f64::from(high) - f64::from(low)) / step).ceil() + 1.0);
            if cells
                .iter()
                .all(|&count| count <= f64::from(ACTOR_GRID_MAX_EDGE))
                && cells.iter().product::<f64>() <= f64::from(ACTOR_GRID_MAX_CELLS)
            {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "bounded whole cell counts"
                )]
                break cells.map(|count| count as u32);
            }
            step *= 2.0;
        };
        #[allow(
            clippy::cast_possible_truncation,
            reason = "step covers finite Source map coordinates"
        )]
        let step = step as f32;
        if !step.is_finite() {
            return None;
        }
        let [width, height, depth] = dimensions.map(|n| n as usize);
        let mut data = vec![[0; 4]; width * height * depth];
        // Each sampler keeps a 7.5 MiB block cache. Budget at least 4096
        // cells per cache and split whole rows across the map workers.
        let chunks = (data.len() / 4096).clamp(1, rayon::current_num_threads());
        let rows_per_chunk = (height * depth).div_ceil(chunks);
        let fill = |(index, cells): (usize, &mut [[u8; 4]])| {
            let mut blocks = Blocks::new();
            for (offset, row) in cells.chunks_exact_mut(width).enumerate() {
                let line = index * rows_per_chunk + offset;
                let (y, z) = (line % height, line / height);
                for (x, cell) in row.iter_mut().enumerate() {
                    #[allow(
                        clippy::cast_precision_loss,
                        reason = "the grid has at most 262144 cells"
                    )]
                    let point =
                        std::array::from_fn(|axis| origin[axis] + [x, y, z][axis] as f32 * step);
                    let (a, _) = self.sample(&mut blocks, point, [DIAGONAL; 3]);
                    let (b, _) = self.sample(&mut blocks, point, [-DIAGONAL; 3]);
                    *cell = encode_grid(Sample {
                        irradiance: std::array::from_fn(|i| {
                            f32::midpoint(a.irradiance[i], b.irradiance[i])
                        }),
                        sun: a.sun,
                    });
                }
            }
        };
        if chunks == 1 {
            fill((0, &mut data));
        } else {
            data.par_chunks_mut(width * rows_per_chunk)
                .enumerate()
                .for_each(fill);
        }
        Some(ActorLighting {
            origin,
            step,
            dimensions,
            data,
        })
    }

    /// The light at `point` on a surface facing `normal`, and whether a volume
    /// contains the point. Outside all of them the nearest one answers.
    ///
    /// The volumes holding the point are taken in priority order, each
    /// weighted by its edge fade (`Volume::fade`) out of what the ones before
    /// it left, so an inner volume fades into the one around it across its
    /// `edge_fade_dists` instead of snapping at its faces. The last holds the
    /// rest, so the light never fades toward unprobed.
    pub(in crate::map_render) fn sample(
        &self,
        blocks: &mut Blocks,
        point: [f32; 3],
        normal: [f32; 3],
    ) -> (Sample, bool) {
        let holding = self
            .volumes
            .iter()
            .filter(|volume| volume.contains(point))
            .count();
        if holding == 0 {
            let Some(volume) = self
                .volumes
                .iter()
                .min_by(|a, b| a.distance(point).total_cmp(&b.distance(point)))
            else {
                let sample = Sample {
                    irradiance: [UNPROBED_IRRADIANCE; 3],
                    sun: 1.0,
                };
                return (sample, false);
            };
            return (self.sample_volume(blocks, volume, point, normal), false);
        }
        let mut irradiance = [0.0; 3];
        let mut sun = 0.0;
        let mut left = 1.0_f32;
        let holding_volumes = self.volumes.iter().filter(|volume| volume.contains(point));
        for (index, volume) in holding_volumes.enumerate() {
            let share = if index + 1 == holding {
                left
            } else {
                left * volume.fade(point)
            };
            if share <= 0.0 {
                continue;
            }
            let sample = self.sample_volume(blocks, volume, point, normal);
            for (sum, value) in irradiance.iter_mut().zip(sample.irradiance) {
                *sum += share * value;
            }
            sun += share * sample.sun;
            left -= share;
            if left <= 0.0 {
                break;
            }
        }
        (Sample { irradiance, sun }, true)
    }

    /// The ambient cube of one volume at `point`, filtered between its probes.
    fn sample_volume(
        &self,
        blocks: &mut Blocks,
        volume: &Volume,
        point: [f32; 3],
        normal: [f32; 3],
    ) -> Sample {
        // Atlas texel coordinates, held half a texel inside the volume so that
        // filtering never reaches a neighbour's probes.
        let local = volume.local(point);
        #[allow(clippy::cast_precision_loss, reason = "atlas coordinates are small")]
        let at: [f32; 3] = std::array::from_fn(|i| {
            let size = volume.size[i] as f32;
            (local[i] * size).clamp(0.5, size - 0.5) + volume.offset[i] as f32 - 0.5
        });
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "not negative"
        )]
        let base = at.map(|value| value as usize);
        #[allow(clippy::cast_precision_loss, reason = "atlas coordinates are small")]
        let blend: [f32; 3] = std::array::from_fn(|i| at[i] - base[i] as f32);

        let atlas = &self.irradiance[volume.irradiance];
        let face_depth = atlas.depth / 6;
        let mut irradiance = [0.0; 3];
        let mut shadowed = 0.0;
        for corner in 0..8 {
            let step: [usize; 3] = std::array::from_fn(|i| corner >> i & 1);
            let weight: f32 = (0..3)
                .map(|i| {
                    if step[i] == 1 {
                        blend[i]
                    } else {
                        1.0 - blend[i]
                    }
                })
                .product();
            if weight <= 0.0 {
                continue;
            }
            let texel = [
                (base[0] + step[0]).min(atlas.width - 1),
                (base[1] + step[1]).min(atlas.height - 1),
                (base[2] + step[2]).min(face_depth - 1),
            ];
            // An ambient cube: the faces the normal points into, weighted by the
            // square of each of its components.
            for (axis, toward) in normal.into_iter().enumerate() {
                let face = if toward >= 0.0 { axis } else { axis + 3 };
                let address = atlas.address([texel[0], texel[1], texel[2] + face * face_depth]);
                let value = blocks.irradiance.texel(volume.irradiance, address, || {
                    decode_bc6h_block(atlas.block(address.0))
                });
                let share = weight * toward * toward;
                for (sum, value) in irradiance.iter_mut().zip(value) {
                    *sum += share * value;
                }
            }
            if let (Some(shadow), Some(channel)) = (volume.shadow, self.channel) {
                let value = self.shadow_texel(&mut blocks.shadow, shadow, channel, texel);
                shadowed += weight * f32::from(value) / 255.0;
            }
        }
        Sample {
            irradiance,
            sun: 1.0 - shadowed,
        }
    }

    /// Fill the per-vertex light of a lit batch, and say how many of its
    /// vertices lie outside every volume. Without volumes a lightmapped batch
    /// gets no probe light, so that its lightmap stands as it is.
    pub(in crate::map_render) fn bake(
        &self,
        blocks: &mut Blocks,
        batch: &mut MapRenderBatch,
    ) -> u64 {
        let light = match &mut batch.light {
            BatchLight::None => return 0,
            BatchLight::Lightmap { light, .. } if self.volumes.is_empty() => {
                *light = vec![[0; 4]; batch.positions.len()];
                return 0;
            }
            BatchLight::Vertex(light) | BatchLight::Lightmap { light, .. } => light,
        };
        let mut outside = 0;
        *light = normals(&batch.positions, &batch.triangles)
            .into_iter()
            .zip(&batch.positions)
            .map(|(normal, &position)| {
                let point = std::array::from_fn(|i| position[i] + PROBE_LIFT * normal[i]);
                let (sample, inside) = self.sample(blocks, point, normal);
                outside += u64::from(!inside && !self.volumes.is_empty());
                encode(sample)
            })
            .collect();
        outside
    }

    /// Unpack each occupied BC6H probe volume once into in-memory 6-face `RGB9_E5`
    /// ambient cubes and `R8` sun visibility without any container encoding.
    pub(in crate::map_render) fn extract_volumes(
        &self,
    ) -> Result<Vec<crate::map_light_probes::NativeProbeVolume>> {
        use crate::map_light_probes::{
            MAX_PROBE_IRRADIANCE_BYTES, MAX_PROBE_VOLUMES, NativeProbeVolume,
        };

        if self.volumes.len() > MAX_PROBE_VOLUMES {
            return Err(unusable("light probe volume count exceeds limit"));
        }
        let cell_count = |v: &Volume| v.size.into_iter().try_fold(1_usize, usize::checked_mul);
        let _cells = self
            .volumes
            .iter()
            .try_fold(0_usize, |n, v| n.checked_add(cell_count(v)?))
            .filter(|&n| n <= MAX_PROBE_IRRADIANCE_BYTES / 24)
            .ok_or_else(|| unusable("light probe irradiance exceeds budget"))?;

        let mut volumes = Vec::with_capacity(self.volumes.len());
        let mut faces = Cache::<u32>::new();
        let mut shadows = Cache::<u8>::new();
        for volume in &self.volumes {
            let atlas = &self.irradiance[volume.irradiance];
            let face_depth = atlas.depth / 6;
            let count = volume.size[0] * volume.size[1] * volume.size[2];
            let mut irradiance_rgb9e5 = Vec::with_capacity(count * 6);
            let mut sun =
                Vec::with_capacity(if volume.shadow.is_some() && self.channel.is_some() {
                    count
                } else {
                    1
                });
            let shadow = volume.shadow.zip(self.channel);
            for z in 0..volume.size[2] {
                for y in 0..volume.size[1] {
                    for x in 0..volume.size[0] {
                        let at = [
                            volume.offset[0] + x,
                            volume.offset[1] + y,
                            volume.offset[2] + z,
                        ];
                        for face in 0..6 {
                            let address = atlas.address([at[0], at[1], at[2] + face * face_depth]);
                            let color = faces.texel(volume.irradiance, address, || {
                                decode_bc6h_block(atlas.block(address.0)).map(rgb9e5)
                            });
                            irradiance_rgb9e5.push(color);
                        }
                        if let Some((shadow_atlas, channel)) = shadow {
                            sun.push(
                                255 - self.shadow_texel(&mut shadows, shadow_atlas, channel, at),
                            );
                        }
                    }
                }
            }
            if shadow.is_none() {
                sun.push(255);
            }
            let dimensions = volume
                .size
                .map(|axis| u32::try_from(axis).expect("16-bit entity dimension"));
            let sun_dimensions = if sun.iter().all(|&v| v == sun[0]) {
                sun.truncate(1);
                [1; 3]
            } else {
                dimensions
            };
            volumes.push(NativeProbeVolume {
                origin: volume.origin,
                rows: volume.rows,
                scales: volume.scales,
                mins: volume.mins,
                maxs: volume.maxs,
                dimensions,
                irradiance_rgb9e5,
                sun_dimensions,
                sun,
                edge_fade_dists: volume.edge_fade,
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "entity level is a small integer"
                )]
                priority: volume.level as i32,
            });
        }
        Ok(volumes)
    }
}
