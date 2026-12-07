//! Ambient placements from compiled VENTS. Coordinates and angles use Source
//! axes. VPCFs contribute literal spawn bounds, motion and resource names.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{AssetSource, entities::Entity, lighting::basis};
use crate::Result;
#[cfg(test)]
use {super::items, crate::SourceAssetError};

mod effect;
mod media;
mod placement;
mod vpcf;

#[cfg(test)]
mod tests;

use effect::{ParticlePlayback, load_effect};
use media::{cable_material, read_snapshot, sprite_mask};
use placement::{control_points, emitter, named_entities, place_other_entity};

type Point = [f32; 3];

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct MapAmbientBundle {
    pub emitters: Vec<MapParticleEmitter>,
    pub ropes: Vec<MapRopeSegment>,
    pub wind: Option<MapWind>,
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
pub(crate) struct MapRopeSegment {
    pub start: Point,
    pub end: Point,
    /// Authored separation multiplier. Zero denotes a taut span.
    pub slack: f32,
    /// Base diameter in Source units.
    pub width: f32,
    /// Per-endpoint horizontal and vertical radius multipliers.
    pub radius_scales: [[f32; 2]; 2],
    /// sRGB, in 0..=1.
    pub color: Point,
    pub node_colors: [Point; 2],
    pub material: Option<String>,
    pub subdivisions: u8,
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
            "info_particle_system" | "path_particle_rope_clientside"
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
    let mut bundle = MapAmbientBundle::default();
    let mut sprites = BTreeMap::new();
    for entity in entities {
        if entity.class() != "info_particle_system" {
            place_other_entity(entity, &named, &effects, &materials, &mut bundle);
            continue;
        }
        let Some(mut emitter) = emitter(entity, &effects) else {
            continue;
        };
        let effect = &effects[&emitter.effect_name];
        let control_points = control_points(entity, &named);
        if let Some(control) = control_points.get(&0)
            && let Some(angles) = control.angles
        {
            emitter.angles = angles;
            emitter.position = control.value;
        }
        if effect.layers.is_empty() {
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
        if emitter.start_active {
            for path in effect
                .layers
                .iter()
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
            layers: &effect.layers,
            snapshot,
            masks,
            control_points,
        };
        // VMSC v12/v13 transport this string verbatim. Keep the resource path
        // before the fragment and leave the emitter schema and identity intact.
        let texture = emitter.texture.get_or_insert_with(String::new);
        texture.push_str("#vpcf1=");
        texture.push_str(
            &serde_json::to_string(&playback).map_err(|error| super::invalid(error.to_string()))?,
        );
        bundle.emitters.push(emitter);
    }
    let mut cable_materials = BTreeMap::new();
    for rope in &mut bundle.ropes {
        let Some(path) = &mut rope.material else {
            continue;
        };
        if !cable_materials.contains_key(path) {
            cable_materials.insert(path.clone(), cable_material(source, path)?);
        }
        if let Some(channels) = cable_materials[path] {
            // Like the VPCF fragment above, keep the authored path before the
            // data fragment so this fits the existing VMSC material string.
            path.push_str("#cables=");
            let values = channels.map(|channel| channel.to_string());
            path.push_str(&values.join(","));
        }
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
