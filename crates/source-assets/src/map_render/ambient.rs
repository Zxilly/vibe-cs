//! Ambient placements from compiled VENTS. Coordinates and angles use Source
//! axes. VPCFs contribute literal spawn bounds, motion and resource names.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    AssetSource,
    entities::Entity,
    lighting::{basis, fog_entity},
};
use crate::{NativeRopeSegment, NativeSpriteSheet, Result, map_scene::FogLayer};
#[cfg(test)]
use {super::items, crate::SourceAssetError};

mod cable;
mod effect;
mod glow;
mod media;
mod placement;
mod trail;
mod vpcf;

pub use trail::NativeTrail;

#[cfg(test)]
mod tests;

use effect::{ParticleLayer, ParticlePlayback, load_effect};
use media::{cable_material, read_snapshot, read_spritecard, sprite_mask};
use placement::{control_points, emitter, named_entities, place_other_entity};

type Point = [f32; 3];

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct MapAmbientBundle {
    pub emitters: Vec<MapParticleEmitter>,
    pub spritecards: BTreeMap<String, NativeSpriteSheet>,
    pub ropes: Vec<NativeRopeSegment>,
    pub wind: Option<MapWind>,
    pub gradient_fog: Option<FogLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MapParticleKind {
    Rain,
    Waterfall,
    Steam,
    DustMotes,
    DustFog,
    PaperDevil,
    Other,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MapParticleEmitter {
    pub position: Point,
    pub angles: Point,
    pub effect_name: String,
    pub kind: MapParticleKind,
    /// Unscaled bounds in emitter-local Source axes.
    pub bounds: Option<[Point; 2]>,
    pub scale: Point,
    /// sRGB, in 0..=1.
    pub tint: Point,
    pub start_active: bool,
    pub velocity: Option<Point>,
    pub texture: Option<String>,
    pub snapshot: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MapWind {
    pub direction: Point,
    pub min_speed: f32,
    pub max_speed: f32,
    pub gust_interval: [f32; 2],
    pub gust_speed: [f32; 2],
    pub gust_duration: f32,
}

/// Read the main lump. Call `read_lump` with the sky world's own package and
/// lump path for a separately placed 3D sky.
#[cfg(test)]
fn read(source: &mut impl AssetSource, map: &str) -> Result<MapAmbientBundle> {
    read_lump(source, &format!("maps/{map}/entities/default_ents.vents"))
}

#[cfg(test)]
fn read_lump(source: &mut impl AssetSource, lump: &str) -> Result<MapAmbientBundle> {
    let entities = lump_entities(source, lump)?;
    read_entities(source, &entities)
}

pub(super) fn read_entities(
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Result<MapAmbientBundle> {
    let mut effects = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for entity in entities {
        if !matches!(
            entity.class(),
            "info_particle_system" | "env_particle_glow" | "path_particle_rope_clientside"
        ) {
            continue;
        }
        load_effect(
            source,
            &entity.path("effect_name"),
            &mut effects,
            &mut visiting,
        )?;
    }
    let mut materials = BTreeSet::new();
    let mut checked_materials = BTreeSet::new();
    for entity in entities
        .iter()
        .filter(|entity| entity.class() == "path_particle_rope_clientside")
    {
        let path = entity.path("ropematerial");
        if !path.is_empty()
            && checked_materials.insert(path.clone())
            && optional_asset(source.compiled(path.trim_end_matches("_c")))?.is_some()
        {
            materials.insert(path);
        }
    }
    let named = named_entities(entities);
    let mut bundle = MapAmbientBundle {
        gradient_fog: fog_entity(entities, "env_gradient_fog", false).map(|(_, layer)| layer),
        ..MapAmbientBundle::default()
    };
    let mut sprites = BTreeMap::new();
    for entity in entities {
        if !matches!(entity.class(), "info_particle_system" | "env_particle_glow") {
            place_other_entity(entity, &named, &effects, &materials, &mut bundle);
            continue;
        }
        let Some(mut emitter) = emitter(entity, &effects) else {
            continue;
        };
        let effect = &effects[&emitter.effect_name];
        let mut control_points = control_points(entity, &named);
        let glow = glow::read(entity, effect.glow.as_ref(), &mut control_points);
        if let Some(glow) = &glow {
            emitter.texture = glow
                .texture_override
                .clone()
                .or_else(|| emitter.texture.clone());
        }
        if let Some(control) = control_points.get(&0)
            && let Some(angles) = control.angles
        {
            emitter.angles = angles;
            emitter.position = control.value;
        }
        if effect.layers.is_empty() && glow.is_none() {
            bundle.emitters.push(emitter);
            continue;
        }
        let snapshot = emitter
            .snapshot
            .as_deref()
            .map(|path| read_snapshot(source, path))
            .transpose()?
            .flatten();
        let mut masks = BTreeMap::new();
        // Spawn-time inactivity is an entity property. Keep the authored
        // spritecards available for emitters started by map I/O.
        for path in glow
            .iter()
            .flat_map(|glow| glow.renderers.iter().map(|r| r.texture.as_str()))
            .chain(effect.layers.iter().flat_map(ParticleLayer::trail_textures))
            .chain(
                effect
                    .layers
                    .iter()
                    .filter(|layer| layer.sheet.is_some())
                    .filter_map(|layer| layer.texture.as_deref()),
            )
        {
            if !bundle.spritecards.contains_key(path)
                && let Some(texture) = read_spritecard(source, path)?
            {
                bundle.spritecards.insert(path.to_owned(), texture);
            }
        }
        if emitter.start_active {
            for path in effect
                .layers
                .iter()
                .filter(|layer| layer.sheet.is_none() && layer.trail.is_none())
                .filter_map(|layer| layer.texture.as_deref())
            {
                if !sprites.contains_key(path) {
                    let compiled = optional_asset(source.compiled(path.trim_end_matches("_c")))?;
                    sprites.insert(path, compiled.as_deref().and_then(sprite_mask));
                }
                if let Some(mask) = sprites[path].clone() {
                    masks.insert(path, mask);
                }
            }
        }
        let playback = ParticlePlayback {
            layers: if glow.is_some() { &[] } else { &effect.layers },
            snapshot,
            masks,
            control_points,
            glow,
        };
        // Keep the material resource path before the playback fragment.
        let texture = emitter.texture.get_or_insert_with(String::new);
        texture.push_str("#vpcf1=");
        texture.push_str(
            &serde_json::to_string(&playback).map_err(|error| super::invalid(error.to_string()))?,
        );
        bundle.emitters.push(emitter);
    }
    let mut cable_materials = BTreeMap::new();
    for rope in &mut bundle.ropes {
        let Some(path) = &rope.material else {
            continue;
        };
        if !cable_materials.contains_key(path) {
            cable_materials.insert(path.clone(), cable_material(source, path)?);
        }
        rope.cable_material = cable_materials[path];
    }
    Ok(bundle)
}

fn optional_asset<T>(value: Result<Option<T>>) -> Result<Option<T>> {
    match value {
        Err(error) if !error.is_package_fault() => Ok(None),
        value => value,
    }
}

#[cfg(test)]
fn lump_entities(source: &mut impl AssetSource, lump: &str) -> Result<Vec<Entity>> {
    let data = source
        .data(lump)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{lump}_c")))?;
    Ok(items(&data, "m_entityKeyValues")?
        .iter()
        .filter_map(|record| record.get("keyValues3Data")?.get("values")?.object().ok())
        .map(Entity::new)
        .collect())
}
