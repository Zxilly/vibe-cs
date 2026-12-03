//! Physical economy accessories: use the installed weapon's attach points and
//! the same installed models the game displays. Player asset assembly puts
//! the resulting rigid vertices in the weapon's bind space.
use std::collections::BTreeMap;

use super::{
    Source, Unpainted,
    format::{Attachment as NamedAttachment, MODEL},
    read_model,
    skinned::{Assembled, assemble},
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

pub(super) struct Accessories {
    pub(super) stattrak: bool,
    pub(super) name_tag: bool,
    pub(super) charm: Option<(u32, Option<[f32; 3]>)>,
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
) -> Result<Vec<NamedAttachment>> {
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
                .or_insert_with(|| NamedAttachment {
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
    attachments: &[NamedAttachment],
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
) -> Result<()> {
    if !accessories.stattrak && !accessories.name_tag && accessories.charm.is_none() {
        return Ok(());
    }
    let poses = model
        .skeleton
        .iter()
        .map(|bone| bone.bind)
        .collect::<Vec<_>>();
    let transforms = world(model.skeleton.iter().map(|bone| bone.parent), &poses);
    if accessories.stattrak
        && let Some((mount, bone)) =
            mounted(&assembled.attachments, &transforms, "stattrak", legacy)
    {
        let knife = model
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.draws)
            .any(|draw| draw.material.contains("/knife/"));
        let path = if knife { STATTRAK_KNIFE } else { STATTRAK };
        append_accessory(source, path, mount, bone, false, edge, assembled)?;
    }
    if accessories.name_tag
        && let Some((mount, bone)) = mounted(&assembled.attachments, &transforms, "nametag", legacy)
    {
        append_accessory(source, NAMETAG, mount, bone, false, edge, assembled)?;
    }
    if let Some((id, offset)) = accessories.charm
        && let Some((mut mount, bone)) =
            mounted(&assembled.attachments, &transforms, "keychain", legacy)
        && let Some(path) = source.schema()?.charms.get(&id)
    {
        if let Some(offset) = offset.filter(|values| values.iter().all(|axis| axis.abs() <= 256.0))
        {
            // Economy coordinates are already in the weapon model's bind
            // space. The attachment still provides the animated parent.
            mount.translation = offset;
        }
        append_accessory(source, path, mount, bone, true, edge, assembled)?;
    }
    Ok(())
}

fn append_accessory(
    source: &Source,
    path: &str,
    mount: Motion,
    bone: usize,
    hangs: bool,
    edge: u32,
    target: &mut Assembled,
) -> Result<()> {
    let mut model = match read_model(source, path) {
        Ok(model) => model,
        // If an older install lacks the accessory, the weapon can still be
        // drawn. Package faults remain visible at the usual load seam.
        Err(SourceAssetError::EntryNotFound(_)) => return Ok(()),
        Err(error) => return Err(error),
    };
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
    let mut part = assemble(source, &model, &meshes, true, edge, &Unpainted)?;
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
        u32::try_from(target.positions.len()).map_err(|_| MODEL.invalid("vertex count"))?;
    let index_base = target.triangles.len() * 3;
    let mat_base = target.materials.len();
    let tex_base = target.textures.len();
    let bone = u8::try_from(bone).map_err(|_| MODEL.invalid("accessory bone"))?;
    target
        .positions
        .extend(part.positions.into_iter().map(|point| placed.apply(point)));
    target.uvs.append(&mut part.uvs);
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
        draw.first += index_base;
        draw.material += mat_base;
        draw
    }));
    target
        .materials
        .extend(part.materials.into_iter().map(|mut material| {
            for texture in [
                &mut material.texture,
                &mut material.surface.normal,
                &mut material.surface.roughness_metalness,
                &mut material.surface.occlusion,
                &mut material.surface.anisotropic_gloss,
            ]
            .into_iter()
            .flatten()
            {
                *texture += tex_base;
            }
            if let Some(skin) = &mut material.surface.skin_scattering {
                skin.mask += tex_base;
                skin.diffuse_falloff += tex_base;
            }
            material
        }));
    target.textures.append(&mut part.textures);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::WEAPON_EDGE;
    use super::*;
    use crate::{Cs2AssetStore, player_assets};

    // Mirage idle, FalleN's Fire Serpent, replay attributes 300–302.
    const FALLEN_CHARM: [u32; 3] = [1_092_993_635, 1_054_731_433, 1_081_021_402];

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn fallen_charm_stays_on_the_legacy_ak_handguard() {
        let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
        let store = Cs2AssetStore::open(PathBuf::from(root)).expect("installation");
        player_assets::with_source(&store, |source| {
            let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
            let model = read_model(source, path)?;
            let bytes = source.read(path)?;
            let meshes = player_assets::weapon_body(&model, true);
            let mut weapon = assemble(source, &model, &meshes, false, 128, &Unpainted)?;
            weapon.attachments =
                selected_attachments(&Resource::parse(&bytes)?, &meshes, &weapon.bones)?;
            let parent = weapon.attachments.iter().find(|a| a.name == "keychain_legacy").unwrap().bone_index;
            let body_vertices = weapon.positions.len();
            let anchor = FALLEN_CHARM.map(f32::from_bits);
            assemble_weapon_accessories(
                source,
                &model,
                true,
                &Accessories { stattrak: false, name_tag: false, charm: Some((10, Some(anchor))) },
                128,
                &mut weapon,
            )?;
            let distance = |a: [f32; 3], b: [f32; 3]| {
                a.into_iter().zip(b).map(|(a,b)| (a-b).powi(2)).sum::<f32>().sqrt()
            };
            let closest = |points: &[[f32; 3]]| {
                points.iter().map(|&p| distance(p, anchor)).fold(f32::INFINITY, f32::min)
            };
            let handguard_distance = closest(&weapon.positions[..body_vertices]);
            assert!(handguard_distance < 0.05);
            let attachment_distance = closest(&weapon.positions[body_vertices..]);
            println!("recorded anchor {anchor:?}: handguard {handguard_distance:.6} in, charm ring {attachment_distance:.6} in");
            assert!(attachment_distance < 0.15);
            let charm = &weapon.positions[body_vertices..];
            #[allow(clippy::cast_precision_loss, reason = "bounded vertex count")]
            let centre_z = charm.iter().map(|p| p[2]).sum::<f32>() / charm.len() as f32;
            assert!(centre_z < anchor[2] - 0.5, "charm hangs below the ring");
            assert!(weapon.joints[body_vertices..].iter().all(|j| usize::from(j[0]) == parent));
            Ok(())
        }).expect("FalleN charm on the AK handguard");
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn assembles_real_weapon_attachments() {
        let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
        let store = Cs2AssetStore::open(PathBuf::from(root)).expect("installation");
        player_assets::with_source(&store, |source| {
            let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
            let bytes = source.read(path)?;
            let model = read_model(source, path)?;
            for (stattrak, nametag, charm, label) in [
                (true, false, None, "StatTrak"),
                (false, true, None, "name tag"),
                (false, false, Some((24, Some([4.0, 0.5, 1.5]))), "charm 24"),
            ] {
                let meshes = player_assets::weapon_body(&model, false);
                let mut weapon = assemble(source, &model, &meshes, true, WEAPON_EDGE, &Unpainted)?;
                weapon.attachments =
                    selected_attachments(&Resource::parse(&bytes)?, &meshes, &weapon.bones)?;
                let base = weapon.triangles.len();
                assemble_weapon_accessories(
                    source,
                    &model,
                    false,
                    &Accessories {
                        stattrak,
                        name_tag: nametag,
                        charm,
                    },
                    WEAPON_EDGE,
                    &mut weapon,
                )?;
                let additional = weapon.triangles.len() - base;
                assert!(additional > 0, "{label} had no triangles");
                let expected = match label {
                    "StatTrak" => Some(super::super::format::Label::StatTrak),
                    "name tag" => Some(super::super::format::Label::NameTag),
                    _ => None,
                };
                if let Some(expected) = expected {
                    assert!(
                        weapon
                            .materials
                            .iter()
                            .any(|material| material.label == Some(expected)
                                && material.texture.is_some())
                    );
                }
                println!("{label}: {additional} additional triangles");
            }
            Ok(())
        })
        .expect("weapon accessories");
    }
}
