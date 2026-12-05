//! The 2D sky: the cube of the `env_sky` that shows, behind everything.
//!
//! Follows `ValveResourceFormat` `EnvSky.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Not drawn: the sun disc parameters of the sky material, and the sky fog that
//! an `env_fog_controller` drives, which none of the six surveyed maps places.
use super::{AssetSource, MapRender, entities::Entity};
use crate::{
    Kv3Value, Result, SourceAssetError, VtexCubeFormat,
    map_scene::{Encoding, MAX_CUBE_EDGE, SceneBackdrop, SceneCube},
    material::srgb_to_linear,
    read_vtex_cube,
};

/// The `env_sky` that shows: the last enabled one of the 3D skybox, else of the
/// map, as each replaces the one before.
fn shown<'a>(sky: &'a [Entity], map: &'a [Entity]) -> Option<&'a Entity> {
    let enabled = |entity: &&Entity| {
        entity.class() == "env_sky"
            && !entity.flag("startdisabled")
            && (!entity.has("enabled") || entity.flag("enabled"))
            && !entity.text("skyname").is_empty()
    };
    sky.iter()
        .rfind(enabled)
        .or_else(|| map.iter().rfind(enabled))
}

/// The 2D sky of a map, with `sky` the entities of its 3D skybox. One that
/// cannot be read is recorded; only a package fault fails.
pub(super) fn add_backdrop(
    render: &mut MapRender,
    source: &mut impl AssetSource,
    sky: &[Entity],
    map: &[Entity],
) -> Result<()> {
    let Some(entity) = shown(sky, map) else {
        return Ok(());
    };
    match backdrop(source, entity) {
        Ok(backdrop) => render.backdrop = Some(backdrop),
        Err(error) if error.is_package_fault() => return Err(error),
        Err(error) => {
            let name = entity.path("skyname");
            render.report.backdrop_fallback = Some(format!("{name}: {error}"));
        }
    }
    Ok(())
}

fn backdrop(source: &mut impl AssetSource, entity: &Entity) -> Result<SceneBackdrop> {
    let (cube, exposure) = sky_material(source, &entity.path("skyname"))?;
    #[allow(clippy::cast_possible_truncation, reason = "a brightness")]
    let scale = (exposure.exp2() * brightness(entity)) as f32;
    let tint = entity.vector::<3>("tint_color").unwrap_or([255.0; 3]);
    let intensity = tint.map(|byte| srgb_to_linear((byte / 255.0).max(0.0)) * scale);
    if intensity.iter().any(|value| !value.is_finite()) {
        return Err(super::invalid("sky brightness is not finite"));
    }
    Ok(SceneBackdrop {
        cube,
        intensity,
        yaw: yaw(entity),
    })
}

/// An `env_sky`'s brightness scale; one where it is unset or not positive.
pub(super) fn brightness(entity: &Entity) -> f64 {
    entity
        .number("brightnessscale")
        .filter(|&scale| scale > 0.0)
        .unwrap_or(1.0)
}

/// Only the turn about the vertical axis is ever set.
pub(super) fn yaw(entity: &Entity) -> f32 {
    entity.vector::<3>("angles").map_or(0.0, |[_, yaw, _]| yaw)
}

/// The cube of a sky material, and the exposure bias the sky is drawn with,
/// a power of two: CS2 adds the render-only bias to the material's own.
pub(super) fn sky_material(source: &mut impl AssetSource, name: &str) -> Result<(SceneCube, f64)> {
    let material = source
        .data(name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))?;
    let texture = parameter(&material, "m_textureParams", "m_pValue", "g_tSkyTexture")?
        .ok_or_else(|| super::invalid("material names no sky texture"))?
        .string()?
        .to_owned();
    let mut exposure = 0.0;
    for bias in ["g_flBrightnessExposureBias", "g_flRenderOnlyExposureBias"] {
        if let Some(value) = parameter(&material, "m_floatParams", "m_flValue", bias)? {
            exposure += value.float()?;
        }
    }
    Ok((cube(source, texture)?, exposure))
}

/// A cube texture's levels that are shipped.
pub(super) fn cube(source: &mut impl AssetSource, name: String) -> Result<SceneCube> {
    let bytes = source
        .compiled(&name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))?;
    let cube = read_vtex_cube(&bytes, 0, MAX_CUBE_EDGE)?;
    Ok(SceneCube {
        name,
        encoding: match cube.format {
            VtexCubeFormat::Bc6h => Encoding::Bc6h,
            VtexCubeFormat::Bc1 => Encoding::Bc1,
        },
        source_size: cube.source_size,
        size: cube.size,
        levels: cube.levels,
    })
}

/// The value of a material parameter.
fn parameter<'a>(
    material: &'a Kv3Value,
    list: &str,
    value: &str,
    name: &str,
) -> Result<Option<&'a Kv3Value>> {
    for item in super::items(material, list)? {
        if item.field("m_name")?.string()? == name {
            return item.field(value).map(Some);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
