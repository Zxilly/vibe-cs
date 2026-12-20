//! Entity models at the start of a round. Breakables and rotating doors keep
//! their own geometry, with lighting baked in the spawn pose.
//!
//! Follows `ValveResourceFormat` `EntityTransformHelper.cs`,
//! `EntityLump.cs` and the entity classes of its renderer
//! (`BaseModelEntity.cs`, `FuncBrush.cs`, `PropDynamic.cs`), revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Entity inputs and map scripts are not run. Besides replayed doors and
//! breakables, only `func_rotating` entities that start on keep moving (they
//! spin at `maxspeed`), and `holdanimation`, body group choices and model
//! states are not read.
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use super::{
    Assembler, AssetSource, MapRender, MapRenderBatch, MapRenderReport, ModelSkip, Packages,
    Placement, Transform,
    entities::{self, Entity},
    items,
    lighting::{basis, probe_sun_channel},
    model::{Model, material_overrides},
    pose::{Pose, Rig},
    probes::{Blocks, Probes},
    streams::Painted,
};
use crate::{
    BatchLight, Resource, Result, SourceAssetError, VpkArchive, decode_kv3,
    map_scene::{DynamicProp, DynamicPropIdentity, DynamicPropKind},
};

/// The classes whose models are part of the picture. Triggers, volumes and the
/// other classes that name a model are not drawn in the game either.
const DRAWN: [&str; 17] = [
    "func_brush",
    "func_breakable",
    "func_breakable_surf",
    "func_button",
    "func_door",
    "func_door_rotating",
    "func_movelinear",
    "func_physbox",
    "func_rotating",
    "func_tracktrain",
    "prop_door_rotating",
    "prop_dynamic",
    "prop_dynamic_override",
    "prop_physics",
    "prop_physics_multiplayer",
    "prop_physics_override",
    "prop_static",
];
/// The keys that name the animation a model spawns in, first match wins.
const ANIMATION_KEYS: [&str; 3] = ["startinganim", "defaultanim", "idleanim"];
/// The pose of a model whose entity names no animation it has.
const REFERENCE_POSE: &str = "ref";

impl<S: AssetSource> Assembler<'_, S> {
    /// Place the model of every entity that shows one.
    pub(super) fn entities(&mut self, entities: &[Entity]) -> Result<()> {
        let kinds = if self.sky {
            vec![None; entities.len()]
        } else {
            prop_kinds(self.source, entities)?
        };
        for (entity, kind) in entities.iter().zip(kinds) {
            if kind.is_some() {
                continue;
            }
            let name = entity.path("model");
            if name.is_empty() {
                continue;
            }
            if !DRAWN.contains(&entity.class()) {
                self.undrawn_entity(entity);
            } else if hidden(entity) {
                self.report.hidden_entities += 1;
            } else if let Some(model) = self.entity_model(entity, &name)?
                && let Some(transform) = self.entity_transform(entity)
            {
                self.entity(entity, &model, transform)?;
            }
        }
        Ok(())
    }

    fn undrawn_entity(&mut self, entity: &Entity) {
        *self
            .report
            .undrawn_entity_classes
            .entry(entity.class().to_owned())
            .or_default() += 1;
    }

    /// Counts collision-only brushes as undrawn and unavailable models as skips.
    fn entity_model(&mut self, entity: &Entity, name: &str) -> Result<Option<Rc<Model>>> {
        let reason = match self.model(name) {
            Ok(Some(model)) if !model.meshes.is_empty() => return Ok(Some(model)),
            Ok(Some(_)) => match collision_only_brush(self.source, name) {
                Ok(true) => {
                    self.undrawn_entity(entity);
                    return Ok(None);
                }
                Err(error) if error.is_package_fault() => return Err(error),
                _ => ModelSkip::NoEmbeddedMeshes,
            },
            Ok(None) => ModelSkip::NotInstalled,
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => ModelSkip::Unreadable,
        };
        self.skip_model(name, reason, 1);
        Ok(None)
    }

    fn entity_transform(&mut self, entity: &Entity) -> Option<Transform> {
        let Some(transform) = placed(entity) else {
            self.report.unreadable_entities += 1;
            return None;
        };
        if transform.determinant() == 0.0 {
            self.report.degenerate_placements += 1;
            return None;
        }
        Some(transform)
    }

    fn entity(&mut self, entity: &Entity, model: &Model, transform: Transform) -> Result<()> {
        let posed = self.pose(entity, model);
        let skin = material_overrides(&model.material_groups, &skin_name(entity));
        let placement = Placement {
            transform,
            distance_fade: Placement::fade(
                model,
                transform,
                entity.number("fademindist").unwrap_or(-1.0),
                entity.number("fademaxdist").unwrap_or(0.0),
            ),
            tint: tint(entity),
            material: "",
            overlay: false,
            overlay_order: 0,
        };
        for mesh in model.meshes.iter().filter(|mesh| mesh.shown) {
            let transform = match posed {
                Some(pose) if mesh.skinned => transform.after(&pose),
                _ => transform,
            };
            for draw in &mesh.draws {
                let material = skin
                    .get(draw.material.as_str())
                    .copied()
                    .unwrap_or(&draw.material);
                self.place(
                    draw,
                    &Placement {
                        transform,
                        material,
                        ..placement
                    },
                    &Painted::of(draw),
                )?;
            }
        }
        self.report.entity_models += 1;
        Ok(())
    }

    fn dynamic_props(
        &mut self,
        entities: &[Entity],
        kinds: Vec<Option<DynamicPropKind>>,
        probes: &Probes,
    ) -> Result<Vec<DynamicProp<Vec<MapRenderBatch>>>> {
        let mut props = Vec::new();
        let mut blocks = Blocks::new();
        for (entity_index, (entity, kind)) in entities.iter().zip(kinds).enumerate() {
            let Some(kind) = kind else {
                continue;
            };
            let Some(transform) = self.entity_transform(entity) else {
                continue;
            };
            let model = entity.path("model");
            if !model.is_empty()
                && let Some(resource) = self.entity_model(entity, &model)?
            {
                self.entity(entity, &resource, transform)?;
            }
            let pivot_origin = transform.0.map(|row| row[3]);
            let initial_angles = entity.vector("angles").unwrap_or_default();
            let axes = basis(initial_angles);
            let mut geometry = std::mem::take(&mut self.batches)
                .into_values()
                .collect::<Vec<_>>();
            for batch in &mut geometry {
                let outside = probes.bake(&mut blocks, batch);
                let counts = &mut self.report.lighting;
                let vertices = batch.positions.len() as u64;
                counts.outside_probe_vertices += outside;
                match batch.light {
                    BatchLight::None => counts.unlit_vertices += vertices,
                    BatchLight::Lightmap { .. } => counts.lightmapped_vertices += vertices,
                    BatchLight::Vertex(_) => counts.probe_lit_vertices += vertices,
                }
                // Undo only the rigid part. Scale, winding, the model's spawn
                // pose and all of its shading streams stay with the mesh.
                for position in &mut batch.positions {
                    let offset = std::array::from_fn::<_, 3, _>(|i| position[i] - pivot_origin[i]);
                    *position = axes.map(|axis| (0..3).map(|i| offset[i] * axis[i]).sum());
                }
                for normal in &mut batch.normals {
                    *normal = axes.map(|axis| (0..3).map(|i| normal[i] * axis[i]).sum());
                }
                for tangent in &mut batch.tangents {
                    let turned: [f32; 3] =
                        axes.map(|axis| (0..3).map(|i| tangent[i] * axis[i]).sum());
                    tangent[..3].copy_from_slice(&turned);
                }
            }
            props.push(DynamicProp {
                identity: DynamicPropIdentity {
                    entity_index,
                    hammer_unique_id: entity_name(entity, "hammeruniqueid"),
                    kind,
                    classname: entity.class().to_owned(),
                    name: entity_name(entity, "targetname"),
                    model: (!model.is_empty()).then_some(model),
                    pivot_origin,
                    initial_angles,
                    initially_visible: !hidden(entity),
                    health: entity.number("health"),
                    spawnflags: spawnflags(entity),
                    distance: entity.number("distance"),
                    angular_velocity: rotating::spin(entity)
                        .filter(|_| kind == DynamicPropKind::Rotating),
                },
                geometry,
            });
        }
        Ok(props)
    }

    /// The movement the entity's spawn animation gives the skinned meshes.
    fn pose(&mut self, entity: &Entity, model: &Model) -> Option<Transform> {
        match spawn_pose(entity, model.rig.as_ref()?) {
            Pose::Moved(transform) => {
                self.report.posed_entities += 1;
                Some(transform)
            }
            Pose::Unreadable => {
                self.report.unposed_entities += 1;
                None
            }
            Pose::Missing => None,
        }
    }
}

/// `MapBuilder` can emit a physics-only VMDL for a brush in a drawn entity
/// class, even with normal render settings. Check its mesh declarations and
/// embedded physics before classifying an empty model as a collider.
fn collision_only_brush(source: &mut impl AssetSource, name: &str) -> Result<bool> {
    let Some(bytes) = source.compiled(name)? else {
        return Ok(false);
    };
    let resource = Resource::parse(&bytes)?;
    let Some(physics) = resource.unique(*b"PHYS")? else {
        return Ok(false);
    };
    if physics.data.is_empty()
        || resource.matching(*b"RERL").next().is_some()
        || resource.matching(*b"EXTL").next().is_some()
    {
        return Ok(false);
    }
    let control = decode_kv3(resource.required(*b"CTRL")?.data)?;
    let Some(embedded) = control.get("embedded_physics") else {
        return Ok(false);
    };
    let index = embedded.field("phys_data_block")?.index()?;
    if !std::ptr::eq(resource.block(index)?, physics.data)
        || !items(&control, "embedded_meshes")?.is_empty()
    {
        return Ok(false);
    }
    let data = decode_kv3(resource.required(*b"DATA")?.data)?;
    Ok(data.field("m_refMeshes")?.array()?.is_empty() && items(&data, "m_ExtParts")?.is_empty())
}

impl MapRender {
    /// Assemble the props separately from the static world. They use the same
    /// placement and lighting routines, with a separate batch list per entity.
    pub(crate) fn dynamic_props(
        &self,
        packages: &[&VpkArchive],
        map_name: &str,
        report: &mut MapRenderReport,
    ) -> Result<Vec<DynamicProp<Vec<MapRenderBatch>>>> {
        let mut source = Packages(packages);
        let name = format!("maps/{map_name}/world.vwrld");
        let world = source
            .data(&name)?
            .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))?;
        let entities = entities::read(&mut source, &world, report)?;
        let kinds = prop_kinds(&mut source, &entities)?;
        if kinds.iter().all(Option::is_none) {
            return Ok(Vec::new());
        }
        let probes = Probes::load(
            &mut source,
            &entities,
            probe_sun_channel(&entities),
            &mut report.lighting,
        )?;
        let mut assembler = Assembler {
            source: &mut source,
            models: HashMap::default(),
            materials: HashMap::default(),
            batches: BTreeMap::default(),
            triangles: 0,
            lightmapped: self.lighting.lightmap.is_some(),
            sky: false,
            report: std::mem::take(report),
        };
        let props = assembler.dynamic_props(&entities, kinds, &probes)?;
        *report = assembler.report;
        Ok(props)
    }
}

/// Source 2 also authors breakable windows, shutters and vent covers as
/// `prop_dynamic` models with a break list or break commands in their model data.
fn prop_kinds(
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Result<Vec<Option<DynamicPropKind>>> {
    let mut model_keys = HashMap::new();
    entities
        .iter()
        .map(|entity| {
            Ok(match entity.class() {
                "func_breakable" | "func_breakable_surf" | "func_shatterglass" => {
                    Some(DynamicPropKind::Breakable)
                }
                "prop_door_rotating" | "func_door_rotating" => Some(DynamicPropKind::RotatingDoor),
                "func_rotating" => rotating::spin(entity).map(|_| DynamicPropKind::Rotating),
                "prop_dynamic"
                | "prop_dynamic_override"
                | "prop_physics"
                | "prop_physics_multiplayer"
                | "prop_physics_override" => {
                    let model = entity.path("model");
                    if model.is_empty() {
                        return Ok(None);
                    }
                    let (breakable, window) = match model_keys.entry(model) {
                        std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            let data = match source.data(entry.key()) {
                                Ok(data) => data,
                                Err(error) if error.is_package_fault() => return Err(error),
                                Err(_) => None,
                            };
                            let keys = data
                                .as_ref()
                                .and_then(|data| data.get("m_modelInfo"))
                                .and_then(|info| info.get("m_keyValueText"))
                                .and_then(|keys| keys.string().ok())
                                .unwrap_or_default();
                            *entry.insert(breakable_model(keys))
                        }
                    };
                    (breakable
                        && (window
                            || matches!(entity.class(), "prop_dynamic" | "prop_dynamic_override")))
                    .then_some(DynamicPropKind::Breakable)
                }
                _ => None,
            })
        })
        .collect()
}

fn breakable_model(keys: &str) -> (bool, bool) {
    let value = |key| {
        keys.match_indices(key).find_map(|(at, key)| {
            if !keys[..at].ends_with(char::is_whitespace) {
                return None;
            }
            keys[at + key.len()..]
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
        })
    };
    let breakable = value("prop_data").is_some()
        && ["break_list", "break_command_list"].into_iter().any(|key| {
            value(key)
                .and_then(|value| value.strip_prefix('['))
                .is_some_and(|list| list.trim_start().starts_with('{'))
        });
    let window = value("base").is_some_and(|base| base.starts_with("\"Glass.Window\""));
    (breakable, window)
}

fn entity_name(entity: &Entity, key: &str) -> Option<String> {
    let name = entity.text(key);
    (!name.is_empty()).then(|| name.to_owned())
}

fn spawnflags(entity: &Entity) -> Option<u32> {
    let number = entity.number("spawnflags")?;
    if number.fract() != 0.0 || !(f64::from(i32::MIN)..=f64::from(u32::MAX)).contains(&number) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, reason = "validated 32-bit integer")]
    super::word(number as i64).ok()
}

/// Frame 0 of the animation the entity names, else of the reference pose.
pub(super) fn spawn_pose(entity: &Entity, rig: &Rig) -> Pose {
    let authored = ANIMATION_KEYS
        .iter()
        .map(|key| entity.text(key))
        .find(|name| !name.is_empty());
    match authored.map(|name| rig.pose(name)) {
        Some(Pose::Missing) | None => rig.pose(REFERENCE_POSE),
        Some(pose) => pose,
    }
}

/// Whether the entity starts out unseen.
fn hidden(entity: &Entity) -> bool {
    entity.flag("startdisabled")
        // The engine meaning of these keys.
        || entity.text("rendermode") == "kRenderNone"
        || entity.number("rendermode") == Some(10.0)
        || entity.number("renderamt") == Some(0.0)
}

/// `p' = R (scales * p) + origin` with `R = Rz(yaw) Ry(pitch) Rx(roll)`. `None`
/// when one of the three is given but cannot be read, as a number too large to
/// hold: the entity would stand somewhere else.
fn placed(entity: &Entity) -> Option<Transform> {
    let read = |key: &str, absent: [f32; 3]| match entity.vector(key) {
        Some(value) => Some(value),
        None => (!entity.has(key)).then_some(absent),
    };
    let origin = read("origin", [0.0; 3])?;
    let scales = read("scales", [1.0; 3])?;
    // Forward, left and up: the images of the three axes.
    let axes = basis(read("angles", [0.0; 3])?);
    Transform(std::array::from_fn(|row| {
        [
            axes[0][row] * scales[0],
            axes[1][row] * scales[1],
            axes[2][row] * scales[2],
            origin[row],
        ]
    }))
    .finite()
    .ok()
}

/// `rendercolor` as sRGB bytes and `renderamt` as opacity.
fn tint(entity: &Entity) -> [f32; 4] {
    let [r, g, b] = entity
        .vector::<3>("rendercolor")
        .unwrap_or([255.0; 3])
        .map(|byte| (byte / 255.0).clamp(0.0, 1.0));
    #[allow(clippy::cast_possible_truncation, reason = "an opacity")]
    let alpha = entity.number("renderamt").unwrap_or(255.0) as f32 / 255.0;
    [r, g, b, alpha.clamp(0.0, 1.0)]
}

/// The material group, written as text or as a number.
fn skin_name(entity: &Entity) -> String {
    match entity.text("skin") {
        "" => entity
            .number("skin")
            .map(|number| number.to_string())
            .unwrap_or_default(),
        name => name.to_owned(),
    }
}

mod rotating;

#[cfg(test)]
mod tests;
