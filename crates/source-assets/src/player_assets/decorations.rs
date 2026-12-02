//! Physical economy accessories: use the installed weapon's attach points and
//! the same installed models the game displays. Player asset assembly puts
//! the resulting rigid vertices in the weapon's bind space.
use super::{
    Source, Unpainted, WEAPON_EDGE,
    format::MODEL,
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

fn attachment<'a>(mesh: &'a Kv3Value, name: &str) -> Option<Attachment<'a>> {
    let entries = mesh.get("m_attachments")?.array().ok()?;
    let data = entries.iter().find_map(|entry| {
        let key = entry.get("key")?.string().ok()?;
        (key == name).then(|| entry.get("value")).flatten()
    })?;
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

/// The named mount on the body variant being drawn, in model space.
fn mounted(
    meshes: &[Kv3Value],
    model: &Model,
    world: &[Motion],
    name: &str,
    legacy: bool,
) -> Option<(Motion, usize)> {
    let find = |name: &str| meshes.iter().find_map(|mesh| attachment(mesh, name));
    let variant = if legacy {
        find(&format!("{name}_legacy"))
    } else {
        None
    };
    let attachment = variant.or_else(|| find(name))?;
    let bone = model
        .skeleton
        .iter()
        .position(|bone| bone.name == attachment.bone)?;
    let placement = Motion {
        translation: attachment.offset,
        rotation: attachment.rotation,
        scale: 1.0,
    };
    Some((world[bone].after(placement), bone))
}

pub(super) fn assemble_weapon_accessories(
    source: &Source,
    model_bytes: &[u8],
    model: &Model,
    legacy: bool,
    accessories: &Accessories,
    assembled: &mut Assembled,
) -> Result<()> {
    if !accessories.stattrak && !accessories.name_tag && accessories.charm.is_none() {
        return Ok(());
    }
    let resource = Resource::parse(model_bytes)?;
    let meshes = resource
        .matching(*b"MDAT")
        .map(|mesh| decode_kv3(mesh.data))
        .collect::<Result<Vec<_>>>()?;
    let poses = model
        .skeleton
        .iter()
        .map(|bone| bone.bind)
        .collect::<Vec<_>>();
    let transforms = world(model.skeleton.iter().map(|bone| bone.parent), &poses);
    if accessories.stattrak
        && let Some((mount, bone)) = mounted(&meshes, model, &transforms, "stattrak", legacy)
    {
        let knife = model
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.draws)
            .any(|draw| draw.material.contains("/knife/"));
        let path = if knife { STATTRAK_KNIFE } else { STATTRAK };
        append_accessory(source, path, mount, bone, false, assembled)?;
    }
    if accessories.name_tag
        && let Some((mount, bone)) = mounted(&meshes, model, &transforms, "nametag", legacy)
    {
        append_accessory(source, NAMETAG, mount, bone, false, assembled)?;
    }
    if let Some((id, offset)) = accessories.charm
        && let Some((mut mount, bone)) = mounted(&meshes, model, &transforms, "keychain", legacy)
        && let Some(path) = source.schema()?.charms.get(&id)
    {
        if let Some(offset) = offset.filter(|values| values.iter().all(|axis| axis.abs() <= 256.0))
        {
            mount.translation = transforms[bone].apply(offset);
        }
        append_accessory(source, path, mount, bone, true, assembled)?;
    }
    Ok(())
}

fn append_accessory(
    source: &Source,
    path: &str,
    mount: Motion,
    bone: usize,
    hangs: bool,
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
    let mut part = assemble(source, &model, &meshes, true, WEAPON_EDGE, &Unpainted)?;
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
        mount.after(roots[joint].inverse())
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
            ]
            .into_iter()
            .flatten()
            {
                *texture += tex_base;
            }
            material
        }));
    target.textures.append(&mut part.textures);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{Cs2AssetStore, player_assets};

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
                let base = weapon.triangles.len();
                assemble_weapon_accessories(
                    source,
                    &bytes,
                    &model,
                    false,
                    &Accessories {
                        stattrak,
                        name_tag: nametag,
                        charm,
                    },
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
