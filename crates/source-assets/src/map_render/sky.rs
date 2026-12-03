//! The two skies of a map: the 3D skybox, a second small map that a
//! `skybox_reference` names, and the 2D sky cube behind everything.
//!
//! Follows `ValveResourceFormat` `SpawnGroupLoader.cs`, `SkyTransform.cs`,
//! `SkyCamera.cs` and `EnvSky.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! The sky pass extracts effect sheets from the world separately from the
//! backdrop's sun disc parameters.
use super::{
    AssetSource, BatchLight, LightingFallback, MapRender, entities::Entity, probes, world,
};
use crate::{
    Kv3Value, Result, SourceAssetError,
    map_scene::{SceneBackdrop, SkyCamera},
    material::srgb_to_linear,
    read_vtex_cube,
};

#[path = "sky_effects.rs"]
#[allow(
    dead_code,
    reason = "consumed when the sky effect pass is wired to the scene artifact"
)]
pub(crate) mod effects;

/// Larger sky faces are not shipped.
const MAX_BACKDROP_EDGE: u32 = 512;

/// The 3D skybox as assembled, in its own coordinates.
#[derive(Debug)]
pub(crate) struct SkyRender {
    /// Where the map places it, in map space.
    pub(crate) reference: [f32; 3],
    pub(crate) camera: SkyCamera,
    /// Its batches, lit per vertex if at all, and its own sun.
    pub(crate) render: MapRender,
}

/// What a map says about the 3D skybox it uses.
#[derive(Debug, PartialEq)]
pub(crate) struct SkyReference {
    pub(crate) origin: [f32; 3],
    /// The name the sky's own world is filed under, as in
    /// `maps/<name>/world.vwrld`; `None` when the entity names no usable map.
    pub(crate) map_name: Option<String>,
}

/// The first `skybox_reference` that names a map.
pub(super) fn reference(entities: &[Entity]) -> Option<SkyReference> {
    let entity = entities.iter().find(|entity| {
        entity.class() == "skybox_reference" && !entity.text("targetmapname").is_empty()
    })?;
    Some(SkyReference {
        origin: entity.vector("origin").unwrap_or([0.0; 3]),
        map_name: map_name(&entity.path("targetmapname")).map(str::to_owned),
    })
}

/// The name inside `maps/<name>.vmap`. It becomes part of a path on disk, so
/// only plain components are let through.
fn map_name(target: &str) -> Option<&str> {
    let name = target.strip_prefix("maps/")?.strip_suffix(".vmap")?;
    let plain = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    };
    name.split('/').all(plain).then_some(name)
}

/// Assemble the 3D skybox that `entities` refer to into `render`. Whatever
/// stops that is recorded and leaves the map without it; only a package fault
/// fails the map.
pub(super) fn add_world(
    render: &mut MapRender,
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Result<Vec<Entity>> {
    let Some(reference) = reference(entities) else {
        return Ok(Vec::new());
    };
    let Some(name) = reference.map_name else {
        render.report.sky_fallback = Some("skybox_reference names no usable map".to_owned());
        return Ok(Vec::new());
    };
    let (mut sky, sky_entities) = match world(source, &name, true) {
        Ok(sky) => sky,
        Err(error) if error.is_package_fault() => return Err(error),
        Err(error) => {
            render.report.sky_fallback = Some(format!("{name}: {error}"));
            return Ok(Vec::new());
        }
    };
    light_per_vertex(&mut sky);
    // The map's tone curve draws the sky too.
    sky.report
        .lighting
        .fallbacks
        .remove(&LightingFallback::Tonemap);
    render.sky = Some(Box::new(SkyRender {
        reference: reference.origin,
        camera: camera(&sky_entities),
        render: sky,
    }));
    Ok(sky_entities)
}

/// The point the sky is viewed from. Without a `sky_camera` that is its origin
/// at one to one.
fn camera(entities: &[Entity]) -> SkyCamera {
    let camera = entities
        .iter()
        .find(|entity| entity.class() == "sky_camera");
    #[allow(clippy::cast_possible_truncation, reason = "a small whole number")]
    let scale = camera
        .and_then(|camera| camera.number("scale"))
        .map_or(1.0, |scale| scale.trunc() as f32);
    SkyCamera {
        origin: camera
            .and_then(|camera| camera.vector("origin"))
            .unwrap_or([0.0; 3]),
        scale: if scale > 0.0 { scale } else { 1.0 },
    }
}

/// The sky has no lightmap in the scene, so its own is sampled once per vertex,
/// with the probes standing in where it is unlit.
fn light_per_vertex(sky: &mut MapRender) {
    let Some(lightmap) = sky.lighting.lightmap.take() else {
        return;
    };
    let mut sampler = probes::LightmapSampler::new(&lightmap);
    for batch in &mut sky.batches {
        let BatchLight::Lightmap { coordinates, light } = &batch.light else {
            continue;
        };
        let light = coordinates
            .iter()
            .zip(light)
            .map(|(&coordinate, &probes)| sampler.vertex(coordinate, probes))
            .collect();
        batch.light = BatchLight::Vertex(light);
    }
}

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
    let name = entity.path("skyname");
    let missing = |name: &str| SourceAssetError::EntryNotFound(format!("{name}_c"));
    let material = source.data(&name)?.ok_or_else(|| missing(&name))?;
    let texture = parameter(&material, "m_textureParams", "m_pValue", "g_tSkyTexture")?
        .ok_or_else(|| super::invalid("material names no sky texture"))?
        .string()?
        .to_owned();
    let cube = read_vtex_cube(
        &source
            .compiled(&texture)?
            .ok_or_else(|| missing(&texture))?,
        MAX_BACKDROP_EDGE,
    )?;
    let mut exposure = 0.0;
    for bias in ["g_flBrightnessExposureBias", "g_flRenderOnlyExposureBias"] {
        if let Some(value) = parameter(&material, "m_floatParams", "m_flValue", bias)? {
            exposure += value.float()?;
        }
    }
    let brightness = entity
        .number("brightnessscale")
        .filter(|&scale| scale > 0.0)
        .unwrap_or(1.0);
    #[allow(clippy::cast_possible_truncation, reason = "a brightness")]
    let scale = (exposure.exp2() * brightness) as f32;
    let tint = entity.vector::<3>("tint_color").unwrap_or([255.0; 3]);
    let intensity = tint.map(|byte| srgb_to_linear((byte / 255.0).max(0.0)) * scale);
    if intensity.iter().any(|value| !value.is_finite()) {
        return Err(super::invalid("sky brightness is not finite"));
    }
    Ok(SceneBackdrop {
        size: cube.size,
        levels: cube.levels,
        intensity,
        // Only the turn about the vertical axis is ever set.
        yaw: entity.vector::<3>("angles").map_or(0.0, |[_, yaw, _]| yaw),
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
