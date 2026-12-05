//! The environment maps that water reflects. CS2 bakes one cube for each
//! `env_cubemap`, `env_cubemap_box` and `env_combined_light_probe_volume` into
//! an array; a water surface whose reflection type takes one is given the cube
//! that holds most of its vertices first, in the order the game ranks them.
//!
//! Follows `ValveResourceFormat` `SceneLightingVolume.cs`, `SceneEnvMap.cs`,
//! `Scene.cs` and `envmap.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Not drawn: the per pixel blend of overlapping environment maps across one
//! surface, and their edge fades.
use std::collections::BTreeMap;

use super::{AssetSource, MapRender, entities::Entity, transform::basis};
use crate::{
    Result, SourceAssetError,
    map_scene::{Capture, Encoding, MAX_CAPTURE_EDGE, SceneCube},
    read_vtex_cube,
    vector::dot,
};

/// One environment map: a cube of an array and the box it was baked for.
#[derive(Debug, Clone, PartialEq)]
struct EnvMap {
    texture: String,
    layer: u16,
    origin: [f32; 3],
    /// World to volume rotation, one axis a row.
    rows: [[f32; 3]; 3],
    mins: [f32; 3],
    maxs: [f32; 3],
    /// Inner volumes have higher levels and win over outer ones.
    level: f64,
}

impl EnvMap {
    fn read(entity: &Entity) -> Option<Self> {
        let (mins, maxs) = match entity.class() {
            // A sphere is drawn as the box around it.
            "env_cubemap" => {
                #[allow(clippy::cast_possible_truncation, reason = "a radius in units")]
                let radius = entity.number("influenceradius")? as f32;
                ([-radius; 3], [radius; 3])
            }
            "env_cubemap_box" | "env_combined_light_probe_volume" => (
                entity.vector::<3>("box_mins")?,
                entity.vector::<3>("box_maxs")?,
            ),
            _ => return None,
        };
        let texture = entity.path("cubemaptexture");
        // A custom cube is not part of the world's array.
        if texture.is_empty() || !entity.text("customcubemaptexture").is_empty() {
            return None;
        }
        let layer = u16::try_from(entity.number("array_index").and_then(whole)?).ok()?;
        if (0..3).any(|axis| maxs[axis] <= mins[axis]) {
            return None;
        }
        Some(Self {
            texture,
            layer,
            origin: entity.vector::<3>("origin")?,
            rows: basis(entity.vector("angles").unwrap_or([0.0; 3])),
            mins,
            maxs,
            level: entity.number("indoor_outdoor_level").unwrap_or(0.0),
        })
    }

    fn contains(&self, point: [f32; 3]) -> bool {
        let from: [f32; 3] = std::array::from_fn(|axis| point[axis] - self.origin[axis]);
        (0..3).all(|axis| {
            let local = dot(self.rows[axis], from);
            local >= self.mins[axis] && local <= self.maxs[axis]
        })
    }

    fn volume(&self) -> f32 {
        (0..3)
            .map(|axis| self.maxs[axis] - self.mins[axis])
            .product()
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "checked to be whole and small"
)]
fn whole(value: f64) -> Option<i64> {
    (value.fract() == 0.0 && value.abs() < 1e9).then_some(value as i64)
}

/// The environment maps of a world, inner volumes first, then smaller ones,
/// then by array index, as `Scene.cs` ranks them for lightmap version 8.2.
fn environment_maps(entities: &[Entity]) -> Vec<EnvMap> {
    let mut maps = entities.iter().filter_map(EnvMap::read).collect::<Vec<_>>();
    maps.sort_by(|a, b| {
        b.level
            .total_cmp(&a.level)
            .then_with(|| a.volume().total_cmp(&b.volume()))
            .then_with(|| a.layer.cmp(&b.layer))
    });
    maps
}

/// Gives each water surface of the map that reflects an environment map the
/// one that covers most of its vertices first, and ships those cubes. Water
/// none covers reflects nothing, as in the game. A cube that cannot be read is
/// recorded and its water left without; only a package fault fails.
pub(super) fn add_captures(
    render: &mut MapRender,
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Result<()> {
    let maps = environment_maps(entities);
    // Cubes by texture and layer, `None` for one that cannot be read.
    let mut read = BTreeMap::<(String, u16), Option<(usize, [f32; 4])>>::new();
    let mut problems = Vec::new();
    for batch in &mut render.batches {
        let Some(water) = batch.surface.water.as_mut() else {
            continue;
        };
        if water.params.reflection_type == 0 {
            continue;
        }
        let mut counts = vec![0_usize; maps.len()];
        for &point in &batch.positions {
            if let Some(index) = maps.iter().position(|map| map.contains(point)) {
                counts[index] += 1;
            }
        }
        let Some((best, _)) = counts
            .iter()
            .enumerate()
            .filter(|&(_, &count)| count > 0)
            // The first of equal counts, which ranks higher.
            .min_by_key(|&(index, &count)| (std::cmp::Reverse(count), index))
        else {
            continue;
        };
        let map = &maps[best];
        let key = (map.texture.clone(), map.layer);
        let found = if let Some(&found) = read.get(&key) {
            found
        } else {
            let found = match capture_cube(source, map) {
                Ok((cube, radiance)) => {
                    render.captures.push(cube);
                    Some((render.captures.len() - 1, normalization(radiance, map.rows)))
                }
                Err(error) if error.is_package_fault() => return Err(error),
                Err(error) => {
                    problems.push(format!("{} cube {}: {error}", map.texture, map.layer));
                    None
                }
            };
            read.insert(key, found);
            found
        };
        if let Some((cube, normalization)) = found {
            water.capture = Some(Capture {
                cube,
                origin: map.origin,
                rotation: map.rows,
                mins: map.mins,
                maxs: map.maxs,
                normalization,
            });
        }
    }
    if !problems.is_empty() {
        render.report.capture_fallback = Some(problems.join("; "));
    }
    Ok(())
}

fn capture_cube(
    source: &mut impl AssetSource,
    map: &EnvMap,
) -> Result<(SceneCube, Option<[f32; 27]>)> {
    let bytes = source
        .compiled(&map.texture)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{}_c", map.texture)))?;
    let cube = read_vtex_cube(&bytes, map.layer, MAX_CAPTURE_EDGE)?;
    if cube.format != crate::VtexCubeFormat::Bc6h {
        return Err(super::invalid("environment map is not BC6H"));
    }
    Ok((
        SceneCube {
            name: format!("{}#{}", map.texture, map.layer),
            encoding: Encoding::Bc6h,
            source_size: cube.source_size,
            size: cube.size,
            levels: cube.levels,
        },
        cube.radiance,
    ))
}

/// The capture's luminance along a direction as a constant and a linear term,
/// in world space (`SceneEnvMap.CalculateNormalizationSH`); zero without
/// coefficients.
fn normalization(radiance: Option<[f32; 27]>, rows: [[f32; 3]; 3]) -> [f32; 4] {
    // Y00, and Y1 times two thirds.
    const CONSTANT_BAND: f32 = 0.282_095;
    const LINEAR_BAND: f32 = 0.325_735;
    const MAX_LINEAR_TO_CONSTANT: f32 = 0.99;
    // Rec. 709.
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let Some(radiance) = radiance else {
        return [0.0; 4];
    };
    let luma: [f32; 4] = std::array::from_fn(|band| {
        dot(
            LUMA,
            [radiance[band], radiance[9 + band], radiance[18 + band]],
        )
    });
    let constant = luma[0] * CONSTANT_BAND;
    if constant <= 0.0 {
        return [0.0, 0.0, 0.0, 0.01];
    }
    // The linear band is stored y, z, x, with y and x of opposite sign to the
    // normal's axes.
    let local = [-luma[3], -luma[1], luma[2]].map(|value| value * LINEAR_BAND);
    let linear: [f32; 3] = std::array::from_fn(|axis| {
        local[0] * rows[0][axis] + local[1] * rows[1][axis] + local[2] * rows[2][axis]
    });
    // Keeps the luminance positive along every direction.
    let length = (dot(linear, linear) + constant * constant).sqrt();
    let scale = (constant * MAX_LINEAR_TO_CONSTANT / length).min(1.0);
    [
        linear[0] * scale,
        linear[1] * scale,
        linear[2] * scale,
        constant,
    ]
}

#[cfg(test)]
mod tests;
