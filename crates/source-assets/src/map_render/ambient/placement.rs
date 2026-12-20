use std::collections::{BTreeMap, BTreeSet};

use super::{
    Entity, MapAmbientBundle, MapParticleEmitter, MapParticleKind, MapWind, NativeRopeSegment,
    Point, basis,
    effect::{ControlPoint, Effect},
    vpcf::unit_color,
};

pub(super) type NamedEntities<'a> = BTreeMap<String, Option<&'a Entity>>;

pub(super) fn named_entities(entities: &[Entity]) -> NamedEntities<'_> {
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
    named
}

pub(super) fn control_points(
    entity: &Entity,
    named: &NamedEntities<'_>,
) -> BTreeMap<u8, ControlPoint> {
    let mut points = BTreeMap::new();
    for index in 0..64 {
        let key = format!("cpoint{index}");
        let name = entity.text(&key);
        let target = if name.eq_ignore_ascii_case("!self") {
            Some(entity)
        } else {
            named.get(&name.to_ascii_lowercase()).copied().flatten()
        };
        if let Some(target) = target
            && let Some(value) = target.vector("origin")
        {
            points.insert(
                index,
                ControlPoint {
                    value,
                    angles: Some(target.vector("angles").unwrap_or_default()),
                    parent: entity
                        .control_point_index(&format!("{key}_parent"))
                        .filter(|parent| *parent != index),
                },
            );
        }
    }
    for (index, value) in [
        (
            entity.control_point_index("data_cp"),
            entity.vector("data_cp_value").unwrap_or_default(),
        ),
        (
            entity.control_point_index("tint_cp"),
            entity.vector("tint_cp_color").unwrap_or([255.0; 3]),
        ),
    ] {
        if let Some(index) = index {
            points
                .entry(index)
                .and_modify(|point| point.value = value)
                .or_insert(ControlPoint {
                    value,
                    angles: None,
                    parent: None,
                });
        }
    }
    for (index, value) in (0..64)
        .filter_map(|index| {
            entity
                .vector(&format!("cpoint{index}_value"))
                .map(|value| (index, value))
        })
        .take(4)
    {
        points
            .entry(index)
            .and_modify(|point| point.value = value)
            .or_insert(ControlPoint {
                value,
                angles: None,
                parent: None,
            });
    }
    points
}

pub(super) fn place_other_entity(
    entity: &Entity,
    named: &NamedEntities<'_>,
    effects: &BTreeMap<String, Effect>,
    materials: &BTreeSet<String>,
    bundle: &mut MapAmbientBundle,
) {
    match entity.class() {
        "env_wind" if bundle.wind.is_none() => bundle.wind = Some(wind(entity)),
        "path_particle_rope_clientside" if active(entity) => {
            ropes(entity, named, effects, materials, &mut bundle.ropes);
        }
        _ => {}
    }
}

#[cfg(test)]
pub(super) fn extract(
    entities: &[Entity],
    effects: &BTreeMap<String, Effect>,
    materials: &BTreeSet<String>,
) -> MapAmbientBundle {
    let mut bundle = MapAmbientBundle::default();
    let named = named_entities(entities);
    for entity in entities {
        if entity.class() == "info_particle_system" {
            bundle.emitters.extend(emitter(entity, effects));
        } else {
            place_other_entity(entity, &named, effects, materials, &mut bundle);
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

pub(super) fn emitter(
    entity: &Entity,
    effects: &BTreeMap<String, Effect>,
) -> Option<MapParticleEmitter> {
    let position = entity.vector("origin")?;
    let name = entity.path("effect_name");
    let effect = effects.get(&name)?;
    let base_tint = if effect.layers.is_empty() {
        effect.tint.unwrap_or([1.0; 3])
    } else {
        [1.0; 3]
    };
    let snapshot = entity.path("snapshot_file");
    Some(MapParticleEmitter {
        position,
        angles: entity.vector("angles").unwrap_or_default(),
        effect_name: name.clone(),
        kind: kind(&name),
        bounds: effect.bounds,
        scale: entity.vector("scales").unwrap_or([1.0; 3]),
        tint: base_tint,
        start_active: entity.flag("start_active"),
        velocity: effect.velocity,
        texture: effect
            .texture
            .clone()
            .or_else(|| effect.layers.iter().find_map(|layer| layer.texture.clone())),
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

fn named_path(entity: &Entity, named: &NamedEntities<'_>) -> Vec<Point> {
    let mut nodes = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = entity;
    while let Some(point) = current.vector("origin") {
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
    named: &NamedEntities<'_>,
    effects: &BTreeMap<String, Effect>,
    materials: &BTreeSet<String>,
    out: &mut Vec<NativeRopeSegment>,
) {
    let mut nodes = rope_nodes(entity).unwrap_or_default();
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
    let effect = effects.get(&entity.path("effect_name"));
    let material = entity.path("ropematerial");
    let material = if materials.contains(&material) {
        Some(material)
    } else {
        effect.and_then(|effect| effect.material.clone())
    };
    let slack = number(entity, "slack", 0.0).max(0.0);
    let spacing = number(entity, "particle_spacing", 24.0).max(1.0);
    let simulation_time = number(entity, "max_simulation_time", 0.0);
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
        let segments = (length / spacing).floor().clamp(3.0, 64.0) as u8;
        let mut particles: Vec<Point> = (0..=segments)
            .map(|i| {
                let t = f32::from(i) / f32::from(segments);
                std::array::from_fn(|axis| start[axis] * (1.0 - t) + end[axis] * t)
            })
            .collect();
        if let Some(spring) = effect.and_then(|effect| effect.cable_spring.as_ref()) {
            let rest_length = length * slack / f32::from(segments + 1);
            spring.settle(&mut particles, rest_length, simulation_time);
        }
        out.push(NativeRopeSegment {
            particles,
            width,
            radius_scales: [scale(index), scale(end_index)],
            color,
            node_colors: [node_color(index), node_color(end_index)],
            material: material.clone(),
            cable_material: None,
        });
    }
}
