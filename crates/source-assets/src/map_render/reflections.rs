//! Compact HDR octahedral atlas built from the installed prefiltered BC6H
//! cube-array levels. Cubes and projection boxes use Source coordinates.
use rayon::prelude::*;

use super::{
    AssetSource,
    baked_texture::{BakedTexture, Shape},
    entities::Entity,
    lighting::{basis, compiled, unusable},
    probes::rgb9e5,
};
use crate::{
    Result,
    bc6h::decode_bc6h_block,
    map_scene::{
        LocalIbl, REFLECTION_EDGE, REFLECTION_MAX_PROBES, REFLECTION_MAX_SLICES, REFLECTION_MIPS,
        ReflectionProbe, reflection_columns,
    },
};

pub(super) const MAX_SLICES: u16 = REFLECTION_MAX_SLICES;

pub(super) fn load(
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Result<Option<LocalIbl<Vec<u8>>>> {
    let Some(name) = entities
        .iter()
        .map(|entity| entity.path("cubemaptexture"))
        .find(|name| name.ends_with("/cubemaps/env_cubemap_array.vtex"))
    else {
        return Ok(None);
    };
    let bytes = compiled(source, &name)?;
    let texture = BakedTexture::read(&bytes, Shape::Reflections)?;
    let mip_count = u8::try_from(REFLECTION_MIPS).expect("reflection mip count fits u8");
    if texture.width != texture.height || texture.levels < mip_count {
        return Err(unusable("reflection cube faces or mip count"));
    }
    let mut probes = entities
        .iter()
        .filter(|entity| {
            matches!(
                entity.class(),
                "env_cubemap_box" | "env_combined_light_probe_volume"
            ) && entity.path("cubemaptexture") == name
                && !entity.flag("startdisabled")
                && entity.text("customcubemaptexture").is_empty()
        })
        .filter_map(|entity| probe(entity, texture.slices))
        .collect::<Vec<_>>();
    let mut cube_axes = vec![None; usize::from(texture.slices)];
    for probe in &mut probes {
        let slice = usize::from(probe.slice);
        cube_axes[slice] = Some(probe.rows);
        probe.normalization = texture
            .radiance_sh
            .get(slice)
            .map(|coefficients| normalization(coefficients, probe.rows));
    }
    if probes.is_empty() || probes.len() > REFLECTION_MAX_PROBES {
        return Err(unusable("invalid reflection probe count"));
    }
    // Small local boxes take precedence over room/exterior volumes of the same priority.
    probes.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| volume(a).total_cmp(&volume(b)))
    });
    let columns = reflection_columns(texture.slices);
    let mips = (0..mip_count)
        .map(|level| {
            // Use the full roughness span even though the output has fewer mips.
            let source_level = level * (texture.levels - 1) / (mip_count - 1);
            let edge = usize::from((texture.width >> source_level).max(1));
            Ok(atlas(
                &texture.level(source_level)?,
                edge,
                REFLECTION_EDGE >> level,
                columns,
                &cube_axes,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(LocalIbl {
        slices: texture.slices,
        probes,
        mips,
    }))
}

fn volume(probe: &ReflectionProbe) -> f32 {
    (0..3).map(|i| probe.maxs[i] - probe.mins[i]).product()
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "validated authored index and priority"
)]
fn probe(entity: &Entity, slices: u16) -> Option<ReflectionProbe> {
    let index = entity.number("array_index").unwrap_or(0.0);
    if !(0.0..f64::from(slices)).contains(&index) || index.fract() != 0.0 {
        return None;
    }
    let origin = entity.vector("origin")?;
    let rows = basis(entity.vector("angles").unwrap_or([0.0; 3]));
    let mins = entity.vector::<3>("box_mins")?;
    let maxs = entity.vector::<3>("box_maxs")?;
    if (0..3).any(|i| maxs[i] <= mins[i]) {
        return None;
    }
    let (projection_mins, projection_maxs) = entity
        .vector::<3>("boxproject_mins")
        .zip(entity.vector::<3>("boxproject_maxs"))
        .filter(|(low, high)| (0..3).all(|i| high[i] > low[i]))
        .unwrap_or((mins, maxs));
    let edge_fade = entity.vector::<3>("edge_fade_dists").unwrap_or([0.0; 3]);
    Some(ReflectionProbe {
        normalization: None,
        slice: index as u16,
        origin,
        rows,
        mins,
        maxs,
        projection_mins,
        projection_maxs,
        edge_fade: edge_fade.map(|edge| edge.max(0.0)),
        priority: entity.number("indoor_outdoor_level").unwrap_or(0.0) as i32,
    })
}

/// Evaluate the first two bands of the recorded cube radiance convolved with
/// a diffuse cosine lobe. The resulting coefficients are in Source space.
fn normalization(coefficients: &[f32; 27], axes: [[f32; 3]; 3]) -> [f32; 4] {
    let luma = |band| {
        coefficients[band] * 0.2125
            + coefficients[9 + band] * 0.7154
            + coefficients[18 + band] * 0.0721
    };
    let constant = luma(0) * 0.282_095;
    if constant <= 0.0 {
        return [0.0, 0.0, 0.0, 0.01];
    }
    let local = [-luma(3), -luma(1), luma(2)].map(|value| value * 0.325_735);
    let linear = std::array::from_fn::<_, 3, _>(|axis| {
        (0..3).map(|row| axes[row][axis] * local[row]).sum::<f32>()
    });
    let length =
        (constant * constant + linear.iter().map(|value| value * value).sum::<f32>()).sqrt();
    let scale = (constant * 0.99 / length).min(1.0);
    [
        linear[0] * scale,
        linear[1] * scale,
        linear[2] * scale,
        constant,
    ]
}

fn atlas(
    blocks: &[u8],
    face: usize,
    tile: usize,
    columns: usize,
    cube_axes: &[Option<[[f32; 3]; 3]>],
) -> Vec<u8> {
    let face_bytes = face.div_ceil(4).pow(2) * 16;
    let tile_data = blocks
        .par_chunks_exact(face_bytes * 6)
        .zip(cube_axes.par_iter().copied())
        .map(|(cube, axes)| octahedron(cube, face, tile, face_bytes, axes))
        .collect::<Vec<_>>();
    let row_bytes = columns * tile * 4;
    let mut bytes = vec![0; row_bytes * columns * tile];
    for (i, data) in tile_data.iter().enumerate() {
        let start = (i / columns) * tile * row_bytes + (i % columns) * tile * 4;
        for (row, pixels) in data.chunks_exact(tile * 4).enumerate() {
            let from = start + row * row_bytes;
            bytes[from..from + pixels.len()].copy_from_slice(pixels);
        }
    }
    bytes
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "coordinates of bounded mip tiles and face texels"
)]
fn octahedron(
    cube: &[u8],
    face: usize,
    tile: usize,
    face_bytes: usize,
    axes: Option<[[f32; 3]; 3]>,
) -> Vec<u8> {
    let blocks_per_row = face.div_ceil(4);
    let mut decoded = vec![[0.0; 3]; 6 * face * face];
    for (side, blocks) in cube.chunks_exact(face_bytes).enumerate() {
        for (i, block) in blocks.as_chunks::<16>().0.iter().enumerate() {
            let [x, y] = [i % blocks_per_row * 4, i / blocks_per_row * 4];
            let values = decode_bc6h_block(block);
            for row in 0..4.min(face - y) {
                let len = 4.min(face - x);
                let start = side * face * face + (y + row) * face + x;
                decoded[start..start + len].copy_from_slice(&values[row * 4..row * 4 + len]);
            }
        }
    }
    let mut pixels = Vec::with_capacity(tile * tile * 4);
    let coordinate = |index| ((index as f32 + 0.5) / tile as f32 - 0.125) / 0.375 - 1.0;
    for y in 0..tile {
        for x in 0..tile {
            let world_direction = from_oct(coordinate(x), coordinate(y));
            // The PC environment shader samples the capture in the probe's
            // coordinate frame. Atlas callers supply Source world directions.
            let direction = axes.map_or(world_direction, |rows| {
                rows.map(|r| {
                    r[0].mul_add(
                        world_direction[0],
                        r[1].mul_add(world_direction[1], r[2] * world_direction[2]),
                    )
                })
            });
            let (side, uv) = cube_face(direction);
            let position = uv
                .map(|v| (f32::midpoint(v, 1.0) * face as f32 - 0.5).clamp(0.0, (face - 1) as f32));
            let low = position.map(|v| v.floor() as usize);
            let high = low.map(|v| (v + 1).min(face - 1));
            let t = position.map(f32::fract);
            let texel = |x, y| decoded[side * face * face + y * face + x];
            let lerp = |a: f32, b: f32, t| (b - a).mul_add(t, a);
            let rgb = std::array::from_fn(|channel| {
                lerp(
                    lerp(
                        texel(low[0], low[1])[channel],
                        texel(high[0], low[1])[channel],
                        t[0],
                    ),
                    lerp(
                        texel(low[0], high[1])[channel],
                        texel(high[0], high[1])[channel],
                        t[0],
                    ),
                    t[1],
                )
            });
            pixels.extend_from_slice(&rgb9e5(rgb).to_le_bytes());
        }
    }
    pixels
}

fn from_oct(mut x: f32, mut y: f32) -> [f32; 3] {
    // Reflect each gutter through the paired octahedral edge.
    if x.abs() > 1.0 {
        x = (2.0 - x.abs()).copysign(x);
        y = -y;
    }
    if y.abs() > 1.0 {
        y = (2.0 - y.abs()).copysign(y);
        x = -x;
    }
    let z = 1.0 - x.abs() - y.abs();
    if z < 0.0 {
        [(1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y), z]
    } else {
        [x, y, z]
    }
}

/// The same GL face selection and orientation as the uploaded sky cube.
fn cube_face([x, y, z]: [f32; 3]) -> (usize, [f32; 2]) {
    let [abs_x, abs_y, abs_z] = [x.abs(), y.abs(), z.abs()];
    if abs_x >= abs_y && abs_x >= abs_z {
        if x > 0.0 {
            (0, [-z / abs_x, -y / abs_x])
        } else {
            (1, [z / abs_x, -y / abs_x])
        }
    } else if abs_y >= abs_z {
        if y > 0.0 {
            (2, [x / abs_y, z / abs_y])
        } else {
            (3, [x / abs_y, -z / abs_y])
        }
    } else if z > 0.0 {
        (4, [x / abs_z, -y / abs_z])
    } else {
        (5, [-x / abs_z, -y / abs_z])
    }
}

#[cfg(test)]
mod tests {
    use super::{cube_face, from_oct};

    #[test]
    fn octahedron_centres_and_gutter_preserve_cube_directions() {
        for (uv, face) in [
            ([1.0, 0.0], 0),
            ([-1.0, 0.0], 1),
            ([0.0, 1.0], 2),
            ([0.0, -1.0], 3),
            ([0.0, 0.0], 4),
            ([1.0, 1.0], 5),
        ] {
            assert_eq!(cube_face(from_oct(uv[0], uv[1])).0, face);
        }
        assert_eq!(from_oct(1.125, 0.25), from_oct(0.875, -0.25));
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    /// `wgpu::Limits::downlevel_defaults().max_texture_dimension_2d`, the
    /// smallest 2D texture edge the renderer can be handed.
    const DOWNLEVEL_MAX_TEXTURE_EDGE: usize = 2048;

    #[test]
    fn octahedral_atlas_holds_every_slice_within_gpu_limits() {
        for slices in 1..=MAX_SLICES {
            let columns = reflection_columns(slices);
            assert!(columns * columns >= usize::from(slices), "{slices} slices");
            assert!(columns * REFLECTION_EDGE <= DOWNLEVEL_MAX_TEXTURE_EDGE);
        }
        // The densest shipped array, de_inferno's 116 cubes of 256-texel faces:
        // 11 columns of 128-texel tiles, 1408 texels a side.
        assert_eq!(reflection_columns(116) * REFLECTION_EDGE, 1408);
        // Every stored mip keeps at least a 4-texel BC-sized tile.
        const { assert!(REFLECTION_EDGE >> (REFLECTION_MIPS - 1) >= 4) };
    }
}
