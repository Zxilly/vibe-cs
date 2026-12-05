//! The 3D skybox of a map: a second small map that a `skybox_reference`
//! names. [`backdrop`](super::backdrop) reads the 2D sky behind everything.
//!
//! Follows `ValveResourceFormat` `SpawnGroupLoader.cs`, `SkyTransform.cs` and
//! `SkyCamera.cs`, revision de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Not drawn: the haze and glow cards of the 3D skybox. Its fog is picked
//! with the map's, in `fog`.
use super::{
    AssetSource, BatchLight, LightingFallback, MapRender, WorldKind, entities::Entity, lighting,
    probes, world,
};
use crate::{Result, map_scene::SkyCamera};

/// The 3D skybox as assembled, in its own coordinates.
#[derive(Debug)]
pub(crate) struct SkyRender {
    /// Where the map places it, in map space.
    pub(crate) reference: [f32; 3],
    pub(crate) camera: SkyCamera,
    /// Its batches, lit per vertex if at all, and its own sun or the map's.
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
    // A skybox without a sun of its own is lit by the map's
    // (`Renderer.LendSun`).
    let donor = lighting::sun(entities);
    let (mut sky, sky_entities) = match world(source, &name, WorldKind::Sky(donor.as_ref())) {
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

#[cfg(test)]
mod tests;
