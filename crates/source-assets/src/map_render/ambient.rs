//! Ambient placements from compiled VENTS. Coordinates and angles use Source
//! axes. VPCFs contribute literal spawn bounds, motion and resource names.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{AssetSource, entities::Entity, lighting::basis};
use crate::{Kv3Value, Result};
#[cfg(test)]
use {super::items, crate::SourceAssetError};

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
    for entity in entities {
        if !matches!(
            entity.class(),
            "info_particle_system" | "path_particle_rope_clientside"
        ) {
            continue;
        }
        let name = entity.path("effect_name");
        if name.is_empty() || effects.contains_key(&name) {
            continue;
        }
        let data = match source.data(name.trim_end_matches("_c")) {
            Ok(data) => data,
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => None,
        };
        effects.insert(
            name,
            data.as_ref().map_or_else(Effect::default, Effect::read),
        );
    }
    Ok(extract(entities, &effects))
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

#[derive(Debug, Default)]
struct Effect {
    bounds: Option<[Point; 2]>,
    tint: Option<Point>,
    velocity: Option<Point>,
    texture: Option<String>,
    material: Option<String>,
}

impl Effect {
    fn read(data: &Kv3Value) -> Self {
        let initializers = array(data, "m_Initializers");
        let renderers = array(data, "m_Renderers");
        let init = |class| {
            initializers
                .iter()
                .find(|entry| string(entry, "_class") == Some(class))
        };
        let bounds = init("C_INIT_CreateWithinBox")
            .and_then(|entry| {
                Some([
                    vector(entry.get("m_vecMin")?)?,
                    vector(entry.get("m_vecMax")?)?,
                ])
            })
            .or_else(|| {
                let sphere = init("C_INIT_CreateWithinSphereTransform")?;
                let radius = scalar(sphere.get("m_fRadiusMax")?)?;
                (radius > 0.0).then_some([[-radius; 3], [radius; 3]])
            })
            .or_else(|| {
                Some([
                    vector(data.get("m_BoundingBoxMin")?)?,
                    vector(data.get("m_BoundingBoxMax")?)?,
                ])
            });
        let velocity = init("C_INIT_VelocityRandom").and_then(|entry| {
            let min = vector(entry.get("m_LocalCoordinateSystemSpeedMin")?)?;
            let max = vector(entry.get("m_LocalCoordinateSystemSpeedMax")?)?;
            let scale = init("C_INIT_ScaleVelocity")
                .and_then(|op| vector(op.get("m_vecScale")?))
                .unwrap_or([1.0; 3]);
            Some(std::array::from_fn(|axis| {
                (min[axis] + max[axis]) * 0.5 * scale[axis]
            }))
        });
        Self {
            bounds: bounds.filter(|[min, max]| (0..3).all(|axis| min[axis] <= max[axis])),
            tint: data.get("m_ConstantColor").and_then(|color| {
                let values = color.array().ok()?.first_chunk::<3>()?;
                Some(std::array::from_fn(|axis| {
                    unit_color(scalar(&values[axis]).unwrap_or(255.0))
                }))
            }),
            velocity,
            texture: renderers
                .iter()
                .find_map(|renderer| {
                    array(renderer, "m_vecTexturesInput")
                        .iter()
                        .find_map(|entry| string(entry, "m_hTexture"))
                        .or_else(|| string(renderer, "m_hTexture"))
                })
                .map(str::to_owned),
            material: renderers
                .iter()
                .find_map(|renderer| string(renderer, "m_hMaterial"))
                .map(str::to_owned),
        }
    }
}

fn array<'a>(data: &'a Kv3Value, key: &str) -> &'a [Kv3Value] {
    data.get(key)
        .and_then(|value| value.array().ok())
        .unwrap_or_default()
}

fn string<'a>(data: &'a Kv3Value, key: &str) -> Option<&'a str> {
    data.get(key)?
        .string()
        .ok()
        .filter(|value| !value.is_empty())
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "particle coordinates use finite single precision"
)]
fn scalar(value: &Kv3Value) -> Option<f32> {
    let number = value
        .get("m_flLiteralValue")
        .unwrap_or(value)
        .float()
        .ok()? as f32;
    number.is_finite().then_some(number)
}

fn vector(value: &Kv3Value) -> Option<Point> {
    if let Ok(values) = value.array() {
        let [x, y, z] = values.first_chunk::<3>()?;
        return Some([scalar(x)?, scalar(y)?, scalar(z)?]);
    }
    if let Some(literal) = value.get("m_vLiteralValue") {
        return vector(literal);
    }
    Some([
        scalar(value.get("m_FloatComponentX")?)?,
        scalar(value.get("m_FloatComponentY")?)?,
        scalar(value.get("m_FloatComponentZ")?)?,
    ])
}

fn unit_color(value: f32) -> f32 {
    value.clamp(0.0, 255.0) / 255.0
}

fn extract(entities: &[Entity], effects: &BTreeMap<String, Effect>) -> MapAmbientBundle {
    let mut bundle = MapAmbientBundle::default();
    let mut named = BTreeMap::new();
    for entity in entities {
        let name = entity.text("targetname");
        if !name.is_empty() {
            // Hammer can assign one name to many compiled placements. A link
            // with multiple candidates must never invent a cable endpoint.
            named
                .entry(name.to_ascii_lowercase())
                .and_modify(|value| *value = None)
                .or_insert(Some(entity));
        }
    }
    for entity in entities {
        match entity.class() {
            "env_wind" if bundle.wind.is_none() => bundle.wind = Some(wind(entity)),
            "info_particle_system" => bundle.emitters.extend(emitter(entity, effects)),
            "path_particle_rope_clientside" if active(entity) => {
                ropes(entity, &named, effects, &mut bundle.ropes)
            }
            _ => {}
        }
    }
    bundle
}

fn kind(effect: &str) -> MapParticleKind {
    let name = effect.rsplit('/').next().unwrap_or(effect);
    if effect.starts_with("particles/rain_fx/") {
        MapParticleKind::Rain
    } else if name.starts_with("waterfall_") {
        MapParticleKind::Waterfall
    } else if name.contains("steam") {
        MapParticleKind::Steam
    } else if name.starts_with("env_dust_emote") {
        MapParticleKind::DustMotes
    } else if name.starts_with("dust_fog_volume") {
        MapParticleKind::DustFog
    } else if name.starts_with("dust_devil_paper") {
        MapParticleKind::PaperDevil
    } else {
        MapParticleKind::Other
    }
}

fn emitter(entity: &Entity, effects: &BTreeMap<String, Effect>) -> Option<MapParticleEmitter> {
    let position = entity.vector("origin")?;
    let name = entity.path("effect_name");
    let effect = effects.get(&name)?;
    let tint = entity
        .vector("tint_cp_color")
        .unwrap_or([255.0; 3])
        .map(unit_color);
    let base_tint = effect.tint.unwrap_or([1.0; 3]);
    let snapshot = entity.path("snapshot_file");
    Some(MapParticleEmitter {
        position,
        angles: entity.vector("angles").unwrap_or_default(),
        effect_name: name.clone(),
        kind: kind(&name),
        bounds: effect.bounds,
        scale: entity.vector("scales").unwrap_or([1.0; 3]),
        tint: std::array::from_fn(|axis| tint[axis] * base_tint[axis]),
        start_active: entity.flag("start_active"),
        velocity: effect.velocity,
        texture: effect.texture.clone(),
        snapshot: (!snapshot.is_empty()).then_some(snapshot),
    })
}

fn active(entity: &Entity) -> bool {
    !entity.has("start_active") || entity.flag("start_active")
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Entity::number already checks the finite f32 range"
)]
fn number(entity: &Entity, key: &str, default: f32) -> f32 {
    entity.number(key).map_or(default, |value| value as f32)
}

fn wind(entity: &Entity) -> MapWind {
    let range = |min, max, default_min, default_max| {
        let min = number(entity, min, default_min).max(0.0);
        [min, number(entity, max, default_max).max(min)]
    };
    let [min_speed, max_speed] = range("minwind", "maxwind", 0.0, 0.0);
    MapWind {
        direction: basis(entity.vector("angles").unwrap_or_default())[0],
        min_speed,
        max_speed,
        gust_interval: range("mingustdelay", "maxgustdelay", 10.0, 20.0),
        gust_speed: range("mingust", "maxgust", min_speed, max_speed),
        gust_duration: number(entity, "gustduration", 5.0).max(0.0),
    }
}

fn packed_numbers(text: &str) -> Option<Vec<f32>> {
    text.split(|c: char| c.is_ascii_whitespace() || matches!(c, '[' | ']' | ','))
        .filter(|token| !token.is_empty())
        .map(|token| token.parse::<f32>().ok().filter(|value| value.is_finite()))
        .collect()
}

fn rope_nodes(entity: &Entity) -> Option<Vec<Point>> {
    let origin: Point = entity.vector("origin")?;
    let axes = basis(entity.vector("angles").unwrap_or_default());
    let scales = entity.vector("scales").unwrap_or([1.0; 3]);
    // Hammer packs local position, incoming tangent and outgoing tangent in
    // each nine-number record. The exported curve uses the placed positions.
    let packed = packed_numbers(entity.text("pathnodes"))?;
    let (nodes, remainder) = packed.as_chunks::<9>();
    if !remainder.is_empty() {
        return None;
    }
    nodes
        .iter()
        .map(|node| {
            let point = std::array::from_fn(|axis| {
                origin[axis]
                    + (0..3)
                        .map(|i| axes[i][axis] * scales[i] * node[i])
                        .sum::<f32>()
            });
            point.iter().all(|value| value.is_finite()).then_some(point)
        })
        .collect()
}

fn named_path(entity: &Entity, named: &BTreeMap<String, Option<&Entity>>) -> Vec<Point> {
    let mut nodes = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = entity;
    loop {
        let Some(point) = current.vector("origin") else {
            break;
        };
        nodes.push(point);
        if !std::ptr::eq(current, entity) && current.class() == "path_particle_rope_clientside" {
            // That rope owns its outgoing span.
            break;
        }
        let mut target = current.text("nextkey");
        if target.is_empty() {
            target = current.text("target");
        }
        let target = target.to_ascii_lowercase();
        if target.eq_ignore_ascii_case(entity.text("targetname")) {
            if entity.flag("closed_loop") && nodes.len() > 1 {
                nodes.push(nodes[0]);
            }
            break;
        }
        if !visited.insert(target.clone()) {
            break;
        }
        let Some(Some(next)) = named.get(&target) else {
            break;
        };
        current = next;
    }
    nodes
}

fn ropes(
    entity: &Entity,
    named: &BTreeMap<String, Option<&Entity>>,
    effects: &BTreeMap<String, Effect>,
    out: &mut Vec<MapRopeSegment>,
) {
    let Some(mut nodes) = rope_nodes(entity) else {
        return;
    };
    if nodes.len() < 2 {
        nodes = named_path(entity, named);
    }
    let closes = nodes.len() >= 2 && entity.flag("closed_loop");
    if closes && nodes.first() != nodes.last() {
        nodes.push(nodes[0]);
    }
    if nodes.len() < 2 {
        return;
    }
    let width = 2.0 * number(entity, "radius", number(entity, "width", 1.0) * 0.5);
    if !width.is_finite() || width <= 0.0 {
        return;
    }
    let radius = packed_numbers(entity.text("pathnoderadiusscales")).unwrap_or_default();
    let height = packed_numbers(entity.text("pathnoderadiusheightscales")).unwrap_or_default();
    let node_colors = packed_numbers(entity.text("pathnodecolors")).unwrap_or_default();
    let (node_colors, _) = node_colors.as_chunks::<3>();
    let color = entity
        .vector("color_tint")
        .unwrap_or([255.0; 3])
        .map(unit_color);
    let material = entity.path("ropematerial");
    let material = if material.is_empty() {
        effects
            .get(&entity.path("effect_name"))
            .and_then(|effect| effect.material.clone())
    } else {
        Some(material)
    };
    let slack = number(entity, "slack", 0.0).max(0.0);
    let spacing = number(entity, "particle_spacing", 24.0).max(1.0);
    for (index, &[start, end]) in nodes.array_windows::<2>().enumerate() {
        let length = (0..3)
            .map(|axis| (end[axis] - start[axis]).powi(2))
            .sum::<f32>()
            .sqrt();
        if !length.is_finite() || length < 0.001 {
            continue;
        }
        let end_index = if closes && index + 1 == nodes.len() - 1 {
            0
        } else {
            index + 1
        };
        let scale = |node: usize| {
            let radius = radius.get(node).copied().unwrap_or(1.0).max(0.0);
            [radius, height.get(node).copied().unwrap_or(radius).max(0.0)]
        };
        let node_color = |node: usize| {
            node_colors
                .get(node)
                .copied()
                .unwrap_or([1.0; 3])
                .map(|value: f32| value.clamp(0.0, 1.0))
        };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped segment count"
        )]
        let subdivisions = (length / spacing).ceil().clamp(6.0, 64.0) as u8;
        out.push(MapRopeSegment {
            start,
            end,
            slack,
            width,
            radius_scales: [scale(index), scale(end_index)],
            color,
            node_colors: [node_color(index), node_color(end_index)],
            material: material.clone(),
            subdivisions,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Cs2AssetStore, SkyPackage, VpkArchive,
        map_render::{Packages, sky},
    };

    fn entity(class: &str, fields: &[(&str, &str)]) -> Entity {
        let properties = [("classname", class)]
            .into_iter()
            .chain(fields.iter().copied())
            .map(|(key, value)| (key.to_owned(), Kv3Value::String(value.to_owned())))
            .collect();
        Entity::new(&properties)
    }

    #[test]
    fn places_packed_rope_nodes_and_loop_with_authored_style() {
        let rope = entity(
            "path_particle_rope_clientside",
            &[
                ("origin", "10 20 30"),
                ("angles", "0 90 0"),
                ("scales", "2 1 1"),
                (
                    "pathNodes",
                    "[[0,0,0,0,0,0,0,0,0,],[40,0,0,0,0,0,0,0,0,],[40,30,0,0,0,0,0,0,0,],]",
                ),
                ("radius", "0.5"),
                ("particle_spacing", "10"),
                ("Slack", "0.75"),
                ("closed_loop", "1"),
                ("color_tint", "255 0 0"),
                ("RopeMaterial", "materials\\cable\\rope2.vmat"),
                ("pathNodeRadiusScales", "[1, 2, 3]"),
                ("pathNodeRadiusHeightScales", "[1, 4, 5]"),
                ("pathNodeColors", "[[1,1,1], [0.5,1,0.75], [0.25,1,1]]"),
            ],
        );
        let bundle = extract(&[rope], &BTreeMap::new());
        let [first, second, third] = bundle.ropes.as_slice() else {
            panic!("expected three spans")
        };
        assert_eq!(first.start, [10.0, 20.0, 30.0]);
        assert!((first.end[0] - 10.0).abs() < 0.001 && (first.end[1] - 100.0).abs() < 0.001);
        assert_eq!(first.end, second.start);
        assert_eq!(third.end, first.start);
        assert_eq!(first.subdivisions, 8);
        assert_eq!(first.color, [1.0, 0.0, 0.0]);
        assert_eq!(first.node_colors, [[1.0; 3], [0.5, 1.0, 0.75]]);
        assert_eq!(third.node_colors[1], [1.0; 3]);
        assert_eq!(first.radius_scales, [[1.0, 1.0], [2.0, 4.0]]);
        assert_eq!(third.radius_scales[1], [1.0, 1.0]);
        assert_eq!(first.width, 1.0);
        assert_eq!(first.slack, 0.75);
        assert_eq!(
            first.material.as_deref(),
            Some("materials/cable/rope2.vmat")
        );
    }

    #[test]
    fn follows_named_endpoints_without_guessing_for_duplicate_names_or_cycles() {
        let entities = [
            entity(
                "path_particle_rope_clientside",
                &[("origin", "0 0 0"), ("nextkey", "A")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "10 0 0"), ("targetname", "a"), ("target", "b")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "20 0 0"), ("targetname", "b"), ("nextkey", "a")],
            ),
            entity(
                "path_particle_rope_clientside",
                &[("origin", "0 0 0"), ("target", "duplicate")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "10 10 0"), ("targetname", "duplicate")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "10 20 0"), ("targetname", "Duplicate")],
            ),
            entity(
                "path_particle_rope_clientside",
                &[("origin", "0 0 0"), ("pathNodes", "[[1,2,3]]")],
            ),
        ];
        let bundle = extract(&entities, &BTreeMap::new());
        assert_eq!(bundle.ropes.len(), 2);
        assert_eq!(bundle.ropes[0].end, [10.0, 0.0, 0.0]);
        assert_eq!(bundle.ropes[1].end, [20.0, 0.0, 0.0]);
    }

    #[test]
    fn retains_spawn_state_transform_and_authored_wind() {
        let effect = "particles/maps/de_dust/dust_devil_paper.vpcf";
        let data = BTreeMap::from([(
            effect.to_owned(),
            Effect {
                bounds: Some([[-3.0; 3], [3.0; 3]]),
                ..Default::default()
            },
        )]);
        let entities = [
            entity(
                "info_particle_system",
                &[
                    ("effect_name", effect),
                    ("origin", "1 2 3"),
                    ("angles", "4 5 6"),
                    ("start_active", "0"),
                    ("scales", "2 3 4"),
                    ("tint_cp_color", "255 0 255"),
                ],
            ),
            entity(
                "env_wind",
                &[
                    ("angles", "0 90 0"),
                    ("minwind", "15"),
                    ("maxwind", "20"),
                    ("mingustdelay", "5"),
                    ("maxgustdelay", "12"),
                ],
            ),
        ];
        let bundle = extract(&entities, &data);
        let emitter = &bundle.emitters[0];
        assert_eq!(emitter.kind, MapParticleKind::PaperDevil);
        assert_eq!(emitter.position, [1.0, 2.0, 3.0]);
        assert_eq!(emitter.angles, [4.0, 5.0, 6.0]);
        assert_eq!(emitter.scale, [2.0, 3.0, 4.0]);
        assert_eq!(emitter.bounds, Some([[-3.0; 3], [3.0; 3]]));
        assert_eq!(emitter.tint, [1.0, 0.0, 1.0]);
        assert!(!emitter.start_active);
        let wind = bundle.wind.unwrap();
        assert!(wind.direction[0].abs() < 0.001 && wind.direction[1] > 0.999);
        assert_eq!([wind.min_speed, wind.max_speed], [15.0, 20.0]);
        assert_eq!(wind.gust_interval, [5.0, 12.0]);
    }

    #[test]
    fn ambient_real_install() {
        let Some(installation) = std::env::var_os("VIBE_CS2_INSTALL") else {
            eprintln!("skipping installed VPK check: set VIBE_CS2_INSTALL");
            return;
        };
        let store = Cs2AssetStore::open(installation).unwrap();
        for (map, rope_entities, rope_spans, emitters) in [
            ("de_mirage", 84, 84, 2),
            ("de_dust2", 117, 117, 0),
            ("de_nuke", 69, 66, 2),
            ("de_train", 16, 46, 97),
            ("de_overpass", 11, 34, 34),
            ("de_anubis", 10, 7, 2),
            ("de_ancient", 0, 0, 3),
            ("de_inferno", 28, 32, 2),
        ] {
            let paths = store.map_scene_sources(map).unwrap();
            let archives = paths
                .packages
                .iter()
                .map(|path| VpkArchive::open(path).unwrap())
                .collect::<Vec<_>>();
            let packages = archives.iter().collect::<Vec<_>>();
            let mut source = Packages(&packages);
            let ambient = read(&mut source, map).unwrap();
            let entities = lump_entities(
                &mut source,
                &format!("maps/{map}/entities/default_ents.vents"),
            )
            .unwrap();
            let rope_count = entities
                .iter()
                .filter(|ent| ent.class() == "path_particle_rope_clientside")
                .count();
            eprintln!(
                "{map}: {rope_count} rope entities, {} spans, {} emitters ({} active), wind={}",
                ambient.ropes.len(),
                ambient.emitters.len(),
                ambient
                    .emitters
                    .iter()
                    .filter(|emitter| emitter.start_active)
                    .count(),
                ambient.wind.is_some()
            );
            assert_eq!(rope_count, rope_entities, "{map} rope entities");
            assert_eq!(ambient.ropes.len(), rope_spans, "{map} rope spans");
            assert_eq!(ambient.emitters.len(), emitters, "{map} emitters");
            assert_eq!(ambient.wind.is_some(), map != "de_ancient", "{map} wind");
            let effects = |kind| {
                ambient
                    .emitters
                    .iter()
                    .filter(move |emitter| emitter.kind == kind)
            };
            match map {
                "de_mirage" => {
                    assert_eq!(
                        effects(MapParticleKind::DustFog).next().unwrap().bounds,
                        Some([[-64.0, -64.0, -16.0], [64.0, 64.0, 16.0]])
                    );
                    assert_eq!(effects(MapParticleKind::PaperDevil).count(), 1);
                }
                "de_train" => {
                    let rain = effects(MapParticleKind::Rain)
                        .filter(|emitter| emitter.effect_name.ends_with("/rain_volume.vpcf"))
                        .collect::<Vec<_>>();
                    assert_eq!(rain.len(), 15);
                    assert!(
                        rain.iter()
                            .all(|emitter| emitter.bounds == Some([[-70.0; 3], [70.0; 3]])
                                && emitter.texture.as_deref()
                                    == Some("materials/particle/glow_square_01_edgeblur.vtex"))
                    );
                }
                "de_overpass" => {
                    assert_eq!(effects(MapParticleKind::DustMotes).count(), 8);
                    assert_eq!(
                        effects(MapParticleKind::Steam)
                            .filter(|emitter| emitter
                                .effect_name
                                .ends_with("/bunker_steam_vertical_path.vpcf")
                                && emitter.snapshot.is_some())
                            .count(),
                        4
                    );
                }
                "de_anubis" => assert_eq!(effects(MapParticleKind::Waterfall).count(), 2),
                "de_ancient" => assert_eq!(
                    effects(MapParticleKind::Waterfall)
                        .filter(|emitter| !emitter.start_active)
                        .count(),
                    3
                ),
                "de_nuke" => {
                    let name = sky::reference(&entities).unwrap().map_name.unwrap();
                    let sky_archive = match paths.sky.unwrap() {
                        SkyPackage::Loose(path) => VpkArchive::open(path).unwrap(),
                        SkyPackage::Nested { package, entry } => {
                            archives[package].open_nested(&entry).unwrap().unwrap()
                        }
                    };
                    let sky_packages = [&sky_archive]
                        .into_iter()
                        .chain(packages.iter().copied())
                        .collect::<Vec<_>>();
                    let mut source = Packages(&sky_packages);
                    let sky = read(&mut source, &name).unwrap();
                    let sky_entities = lump_entities(
                        &mut source,
                        &format!("maps/{name}/entities/default_ents.vents"),
                    )
                    .unwrap();
                    let sky_rope_count = sky_entities
                        .iter()
                        .filter(|entity| entity.class() == "path_particle_rope_clientside")
                        .count();
                    eprintln!(
                        "{map} sky: {sky_rope_count} rope entities, {} spans, {} emitters",
                        sky.ropes.len(),
                        sky.emitters.len()
                    );
                    assert_eq!(sky_rope_count, 14);
                    assert_eq!(sky.ropes.len(), 76);
                }
                _ => {}
            }
        }
    }
}
