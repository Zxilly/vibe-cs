//! Physical economy accessories: `StatTrak` counters, `NameTag` plates, and
//! hanging Charms mounted at the installed weapon's MDAT attachment points.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{
    Source,
    cosmetics_spec::{CharmSpec, NativeStickerFinishKind},
    loader::assemble_accessory,
    model_invalid, read_model,
    skinned::Assembled,
    types::NativeModelAttachment,
};
use crate::{
    Kv3Value, Resource, Result, SourceAssetError, decode_kv3,
    map_render::{
        model::Model,
        pose::{Bone, Motion, world},
    },
};

const NAMETAG: &str = "weapons/models/shared/nametag/nametag_module.vmdl";
const STATTRAK: &str = "weapons/models/shared/stattrak/stattrak_module.vmdl";
const STATTRAK_KNIFE: &str = "weapons/models/shared/stattrak/stattrak_module_knife.vmdl";
pub(super) const CHARM_SWING: &str = "vibe_charm_swing";

pub(super) struct Accessories {
    pub(super) stattrak: bool,
    pub(super) name_tag: bool,
    pub(super) charm: Option<CharmSpec>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "accessory", content = "id")]
enum Accessory {
    StatTrak,
    NameTag,
    Charm(u32),
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "reason", content = "entry")]
enum Omission {
    MissingMount,
    UnknownCharm,
    MissingVpkEntry(String),
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct AccessoryDiagnostic {
    #[serde(flatten)]
    accessory: Accessory,
    #[serde(flatten)]
    omission: Omission,
}

fn optional_accessory<T>(load: Result<T>) -> Result<std::result::Result<T, Omission>> {
    match load {
        Ok(part) => Ok(Ok(part)),
        Err(SourceAssetError::EntryNotFound(entry)) => Ok(Err(Omission::MissingVpkEntry(entry))),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy)]
struct Attachment<'a> {
    bone: &'a str,
    offset: [f32; 3],
    rotation: [f32; 4],
}

fn first<const LEN: usize>(value: &Kv3Value, key: &str) -> Option<[f32; LEN]> {
    value.get(key)?.array().ok()?.first()?.vector().ok()
}

fn attachment_value(data: &Kv3Value) -> Option<Attachment<'_>> {
    if data.get("m_nInfluences")?.index().ok()? != 1 {
        return None;
    }
    let bone = data
        .get("m_influenceNames")?
        .array()
        .ok()?
        .first()?
        .string()
        .ok()?;
    let offset = first(data, "m_vInfluenceOffsets")?;
    let rotation = first(data, "m_vInfluenceRotations")?;
    Some(Attachment {
        bone,
        offset,
        rotation,
    })
}

/// Read the attachment table of the MDAT of each chosen mesh. The control
/// mapping preserves body-specific mounts when HD and legacy differ.
pub(super) fn selected_attachments(
    resource: &Resource<'_>,
    meshes: &[&crate::map_render::model::Mesh],
    bones: &[Bone],
) -> Result<Vec<NativeModelAttachment>> {
    let Some(control) = resource.unique(*b"CTRL")? else {
        return Ok(Vec::new());
    };
    let control = decode_kv3(control.data)?;
    let mut attachments = BTreeMap::new();
    for entry in control.field("embedded_meshes")?.array()? {
        let (index, block) = if entry.get("vbib_block").is_some() {
            ("mesh_index", "data_block")
        } else {
            ("m_nMeshIndex", "m_nDataBlock")
        };
        let index = entry.field(index)?.index()?;
        if !meshes.iter().any(|mesh| mesh.index == index) {
            continue;
        }
        let mdat = decode_kv3(resource.block(entry.field(block)?.index()?)?)?;
        let Some(entries) = mdat.get("m_attachments") else {
            continue;
        };
        for entry in entries.array()? {
            let name = entry.field("key")?.string()?;
            let Some(attachment) = attachment_value(entry.field("value")?) else {
                continue;
            };
            let Some(bone_index) = bones
                .iter()
                .position(|bone| bone.name.eq_ignore_ascii_case(attachment.bone))
            else {
                continue;
            };
            attachments
                .entry(name.to_owned())
                .or_insert_with(|| NativeModelAttachment {
                    name: name.to_owned(),
                    bone_index,
                    local_position: attachment.offset,
                    local_rotation: attachment.rotation,
                });
        }
    }
    Ok(attachments.into_values().collect())
}

/// The named mount on the body variant being drawn, in model space.
fn mounted(
    attachments: &[NativeModelAttachment],
    world: &[Motion],
    name: &str,
    legacy: bool,
) -> Option<(Motion, usize)> {
    let find = |name: &str| {
        attachments
            .iter()
            .find(|attachment| attachment.name == name)
    };
    let variant = if legacy {
        find(&format!("{name}_legacy"))
    } else {
        None
    };
    let attachment = variant.or_else(|| find(name))?;
    let bone = attachment.bone_index;
    let placement = Motion {
        translation: attachment.local_position,
        rotation: attachment.local_rotation,
        scale: 1.0,
    };
    Some((world[bone].after(placement), bone))
}

pub(super) fn assemble_weapon_accessories(
    source: &Source,
    model: &Model,
    legacy: bool,
    accessories: &Accessories,
    edge: u32,
    assembled: &mut Assembled,
) -> Result<Vec<AccessoryDiagnostic>> {
    let mut diagnostics = Vec::new();
    if !accessories.stattrak && !accessories.name_tag && accessories.charm.is_none() {
        return Ok(diagnostics);
    }
    let poses = model
        .skeleton
        .iter()
        .map(|bone| bone.bind)
        .collect::<Vec<_>>();
    let transforms = world(model.skeleton.iter().map(|bone| bone.parent), &poses);
    let mut build = |accessory, name, path: Option<&str>, offset| -> Result<()> {
        let omission = if let Some((mut mount, parent)) =
            mounted(&assembled.attachments, &transforms, name, legacy)
        {
            if let Some(path) = path {
                let charm = accessories
                    .charm
                    .filter(|_| matches!(accessory, Accessory::Charm(_)));
                if let Some(offset) = offset {
                    // Economy coordinates are already in the weapon model's bind
                    // space. The selected body mount supplies rotation and parent.
                    mount.translation = offset;
                }
                optional_accessory(append_accessory(
                    source,
                    path,
                    mount,
                    (parent, transforms[parent]),
                    charm,
                    edge,
                    assembled,
                ))?
                .err()
            } else {
                Some(Omission::UnknownCharm)
            }
        } else {
            Some(Omission::MissingMount)
        };
        if let Some(omission) = omission {
            let diagnostic = AccessoryDiagnostic {
                accessory,
                omission,
            };
            diagnostics.push(diagnostic);
        }
        Ok(())
    };

    if accessories.stattrak {
        let knife = model
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.draws)
            .any(|draw| draw.material.contains("/knife/"));
        let path = if knife { STATTRAK_KNIFE } else { STATTRAK };
        build(Accessory::StatTrak, "stattrak", Some(path), None)?;
    }
    if accessories.name_tag {
        build(Accessory::NameTag, "nametag", Some(NAMETAG), None)?;
    }
    if let Some(charm) = accessories.charm {
        let schema = source.schema()?;
        build(
            Accessory::Charm(charm.id),
            "keychain",
            schema.charms.get(&charm.id).map(String::as_str),
            charm
                .anchor
                .filter(|values| values.iter().all(|axis| axis.abs() <= 256.0)),
        )?;
    }
    Ok(diagnostics)
}

fn append_accessory(
    source: &Source,
    path: &str,
    mount: Motion,
    (parent, parent_world): (usize, Motion),
    charm: Option<CharmSpec>,
    edge: u32,
    target: &mut Assembled,
) -> Result<()> {
    let mut model = read_model(source, path)?;
    if model.skeleton.is_empty() {
        model.skeleton.push(Bone {
            name: "root".to_owned(),
            parent: None,
            bind: Motion::IDENTITY,
        });
    }
    let meshes = model
        .meshes
        .iter()
        .filter(|mesh| mesh.shown)
        .collect::<Vec<_>>();
    let mut part = assemble_accessory(
        source,
        &model,
        &meshes,
        edge,
        charm.and_then(|c| c.sticker_id),
    )?;
    let hangs = charm.is_some();
    let placed = if hangs {
        // joint1 is the chain root of the installed pedestal model.
        let joint = model
            .skeleton
            .iter()
            .position(|bone| bone.name == "joint1")
            .unwrap_or(0);
        let bind = model
            .skeleton
            .iter()
            .map(|bone| bone.bind)
            .collect::<Vec<_>>();
        let roots = world(model.skeleton.iter().map(|bone| bone.parent), &bind);
        // Anchor the chain at joint1 and keep the installed hanging pose.
        // Inverting the joint's rotation would put the ornament on its side.
        mount.after(Motion {
            translation: roots[joint].translation.map(|axis| -axis),
            ..Motion::IDENTITY
        })
    } else {
        mount
    };
    let vertex_base =
        u32::try_from(target.positions.len()).map_err(|_| model_invalid("vertex count"))?;
    let index_base =
        u32::try_from(target.triangles.len() * 3).map_err(|_| model_invalid("index count"))?;
    let mat_base = target.materials.len();
    let tex_base = target.textures.len();
    let bone = u8::try_from(if hangs { target.bones.len() } else { parent })
        .map_err(|_| model_invalid("accessory bone"))?;
    if hangs {
        // The chain root follows the selected weapon bone until the POV pass
        // adds swing.
        target.bones.push(Bone {
            name: CHARM_SWING.to_owned(),
            parent: Some(parent),
            bind: parent_world.inverse().after(mount),
        });
        target.inverse_binds.push(mount.inverse().rows());
        target.attachments.push(NativeModelAttachment {
            name: CHARM_SWING.to_owned(),
            bone_index: usize::from(bone),
            local_position: Motion::IDENTITY.translation,
            local_rotation: Motion::IDENTITY.rotation,
        });
    }
    let part_verts = part.positions.len();
    target
        .positions
        .extend(part.positions.into_iter().map(|point| placed.apply(point)));
    let orientation = Motion {
        translation: [0.0; 3],
        scale: placed.scale.signum(),
        ..placed
    };
    target.normals.extend(
        part.normals
            .into_iter()
            .map(|normal| normal.map(|n| orientation.apply(n))),
    );
    target.uvs.append(&mut part.uvs);
    target.sss_curvatures.append(&mut part.sss_curvatures);
    if part.has_uvs2 {
        target.has_uvs2 = true;
    }
    if part.uvs2.len() == part_verts {
        target.uvs2.append(&mut part.uvs2);
    } else {
        target
            .uvs2
            .extend(std::iter::repeat_n([0.0, 0.0], part_verts));
    }
    target
        .joints
        .extend(part.joints.into_iter().map(|_| [bone, 0, 0, 0]));
    target.weights.append(&mut part.weights);
    target.triangles.extend(
        part.triangles
            .into_iter()
            .map(|indices| indices.map(|i| i + vertex_base)),
    );
    target.draws.extend(part.draws.into_iter().map(|mut draw| {
        draw.first_index += index_base;
        draw.material += mat_base;
        draw
    }));
    target
        .materials
        .extend(part.materials.into_iter().map(|mut material| {
            for texture in [
                &mut material.albedo,
                &mut material.normal,
                &mut material.ao,
                &mut material.roughness_metalness,
                &mut material.anisotropic_gloss,
            ]
            .into_iter()
            .flatten()
            {
                *texture += tex_base;
            }
            for finish in &mut material.sticker_finishes {
                finish.projection_texture += tex_base;
                match &mut finish.kind {
                    NativeStickerFinishKind::Holo {
                        spectrum_texture, ..
                    } => *spectrum_texture += tex_base,
                    NativeStickerFinishKind::Glitter {
                        flake_normal_texture,
                        color_texture,
                        ..
                    } => {
                        *flake_normal_texture += tex_base;
                        *color_texture += tex_base;
                    }
                }
            }
            if let Some(skin) = &mut material.skin_sss {
                skin.mask += tex_base;
                skin.diffuse_falloff += tex_base;
            }
            if let Some(eyes) = &mut material.eyeballs {
                eyes.albedo += tex_base;
                eyes.mask += tex_base;
            }
            material
        }));
    target.textures.append(&mut part.textures);
    Ok(())
}

#[cfg(test)]
mod tests;
