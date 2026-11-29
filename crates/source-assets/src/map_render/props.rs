//! The models that entities place, as they stand when a round starts: props and
//! brushes, baked into the same batches as the world.
//!
//! Follows `ValveResourceFormat` `EntityTransformHelper.cs`,
//! `EntityLump.cs` and the entity classes of its renderer
//! (`BaseModelEntity.cs`, `FuncBrush.cs`, `PropDynamic.cs`), revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Entity inputs and map scripts are not run, nothing moves afterwards, and
//! `holdanimation`, body group choices and model states are not read.
use std::rc::Rc;

use super::{
    Assembler, AssetSource, ModelSkip, Placement, Transform,
    entities::Entity,
    lighting::basis,
    model::Model,
    pose::{Pose, Rig},
    skin,
    streams::Painted,
};
use crate::Result;

/// The classes whose models are part of the picture. Triggers, volumes and the
/// other classes that name a model are not drawn in the game either.
const DRAWN: [&str; 16] = [
    "func_brush",
    "func_breakable",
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
        for entity in entities {
            let name = entity.path("model");
            if name.is_empty() {
                continue;
            }
            if !DRAWN.contains(&entity.class()) {
                *self
                    .report
                    .undrawn_entity_classes
                    .entry(entity.class().to_owned())
                    .or_default() += 1;
            } else if hidden(entity) {
                self.report.hidden_entities += 1;
            } else if let Some(model) = self.entity_model(&name)? {
                self.entity(entity, &model)?;
            }
        }
        Ok(())
    }

    /// The model of an entity. One that cannot be had is counted: an entity
    /// stands for itself, so the map is not lost with it.
    fn entity_model(&mut self, name: &str) -> Result<Option<Rc<Model>>> {
        let reason = match self.model(name) {
            Ok(Some(model)) if !model.meshes.is_empty() => return Ok(Some(model)),
            Ok(Some(_)) => ModelSkip::NoEmbeddedMeshes,
            Ok(None) => ModelSkip::NotInstalled,
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => ModelSkip::Unreadable,
        };
        self.skip_model(name, reason, 1);
        Ok(None)
    }

    fn entity(&mut self, entity: &Entity, model: &Model) -> Result<()> {
        let Some(transform) = placed(entity) else {
            self.report.unreadable_entities += 1;
            return Ok(());
        };
        if transform.determinant() == 0.0 {
            self.report.degenerate_placements += 1;
            return Ok(());
        }
        let posed = self.pose(entity, model);
        let skin = skin(model, &skin_name(entity));
        let placement = Placement {
            transform,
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

#[cfg(test)]
mod tests;
