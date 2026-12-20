//! Agent and weapon model assembly helpers, mesh-group selection, and paint adapters.

use super::{
    AGENT_EDGE, Source, VIEWMODEL_EDGE, WEAPON_EDGE, WEAPON_FINISH_EDGE,
    cosmetics_spec::{CharmSpec, GloveSpec, PaintSpec, StickerSlotSpec},
    decorations, kit, model_invalid,
    nametag::{self, NametagText},
    physics::{self, NativeRagdollPhysics},
    skinned::{self, Colour, assemble, assemble_parts, inverse_bind_world_rows},
    skins::{PaintBake, PaintKit, bake_glove_paint, bake_paint},
    stickers,
    types::{NativeModelRole, NativeSkinnedModel},
};
use crate::{
    Resource, Result, VpkArchive,
    cosmetics::ItemSchema,
    decode_kv3,
    map_render::model::{Mesh, Model, Skinning, material_overrides},
};

const LEGACY_BODY: &str = "body_legacy";
const HD_BODY: &str = "body_hd";
const WEAPON_ROOT: &str = "weapon";

pub(super) fn agent_model_path<'a>(
    schema: &'a ItemSchema,
    character: u16,
    fallback_path: Option<&'a str>,
) -> Result<&'a str> {
    schema
        .items
        .get(&character)
        .and_then(|item| item.model_player.as_deref())
        .filter(|model| model.starts_with("agents/models/"))
        .or(fallback_path)
        .ok_or_else(|| model_invalid(format!("item {character} is not an agent")))
}

pub(super) fn load_default_agent(
    source: &Source,
    schema: &ItemSchema,
    character: u16,
    fallback_path: &str,
) -> Result<(NativeSkinnedModel, Option<NativeRagdollPhysics>)> {
    let path = agent_model_path(schema, character, Some(fallback_path))?;
    let bytes = source.read(path)?;
    let ragdoll = physics::read(source, &bytes)?;
    let model = load_agent_from_source(
        source,
        path,
        &bytes,
        None,
        None,
        NativeModelRole::ThirdPerson,
    )?;
    Ok((model, ragdoll))
}

pub(super) fn load_agent_from_source(
    source: &Source,
    model_path: &str,
    model_bytes: &[u8],
    mesh_group_mask: Option<u64>,
    glove: Option<GloveSpec>,
    role: NativeModelRole,
) -> Result<NativeSkinnedModel> {
    let schema = source.schema()?;
    let model = parse_model_bytes(model_bytes, model_path)?;
    let glove_item = glove.and_then(|g| {
        schema
            .items
            .get(&g.item_def)?
            .model_player
            .as_deref()
            .filter(|path| path.starts_with("agents/models/shared/arms/"))
    });
    let glove_model = glove_item
        .map(|path| read_model(source, path))
        .transpose()?;
    let first_person = role == NativeModelRole::FirstPerson;
    let groups = if first_person {
        let group = if glove_model.is_some() {
            "firstperson_hide_default_gloves"
        } else {
            "firstperson_default"
        };
        Some(require_group(&model, group)?)
    } else {
        agent_groups(&model, mesh_group_mask, glove_model.is_some())
    };
    let meshes = group_meshes(&model, groups);
    let paint = glove.and_then(|g| {
        let kit = schema.paint_kits.get(&g.paint.kit)?;
        Some((
            kit.composite_material_path
                .clone()
                .unwrap_or_else(|| format!("gloves/paints/{}.vcompmat", kit.name)),
            g.paint.seed,
            g.paint.wear,
        ))
    });
    let colour = GlovePaint {
        package: source.package,
        paint,
        edge: if first_person {
            VIEWMODEL_EDGE
        } else {
            WEAPON_EDGE
        },
    };
    let glove_meshes = glove_model
        .as_ref()
        .map(|gloves| {
            let groups = first_person
                .then(|| require_group(gloves, "firstperson_default"))
                .transpose()?;
            Ok(group_meshes(gloves, groups))
        })
        .transpose()?;
    let arms_edge = if first_person {
        VIEWMODEL_EDGE
    } else {
        AGENT_EDGE
    };
    let mut parts = vec![(&model, meshes.as_slice(), arms_edge)];
    if let Some((glove_model, glove_meshes)) = glove_model.as_ref().zip(glove_meshes.as_ref()) {
        parts.push((glove_model, glove_meshes.as_slice(), colour.edge));
    }
    let mut assembled = assemble_parts(source, &model, &parts, false, &colour)?;
    model_metadata(
        &mut assembled,
        model_path,
        model_bytes,
        &meshes,
        role,
        false,
    )?;
    Ok(assembled.into_model())
}

#[allow(
    clippy::too_many_arguments,
    reason = "appearance inputs and the model role"
)]
pub(super) fn load_weapon_from_source(
    source: &Source,
    item: u16,
    paint: Option<PaintSpec>,
    sticker_slots: [Option<StickerSlotSpec>; 5],
    stattrak: bool,
    name_tag: Option<NametagText>,
    charm: Option<CharmSpec>,
    role: NativeModelRole,
    material_group: Option<&str>,
) -> Result<NativeSkinnedModel> {
    let schema = source.schema()?;
    let model_path = schema
        .items
        .get(&item)
        .and_then(|item| item.model_player.as_deref())
        .filter(|model| model.starts_with("weapons/models/"))
        .ok_or_else(|| model_invalid(format!("item {item} is not a weapon")))?;
    let painted = paint.filter(|p| p.kit != 0).and_then(|p| {
        let kit = schema.paint_kits.get(&p.kit)?;
        Some((
            PaintKit {
                name: &kit.name,
                composite_material_path: kit.composite_material_path.as_deref(),
                wear_remap_min: kit.wear_remap_min,
                wear_remap_max: kit.wear_remap_max,
            },
            kit.use_legacy_model,
            p.seed,
            (p.wear * 100.0).round() / 100.0,
        ))
    });
    let model_bytes = source.read(model_path)?;
    let mut model = parse_model_bytes(&model_bytes, model_path)?;
    if let Some(group) = material_group {
        let overrides = material_overrides(&model.material_groups, group);
        for draw in model.meshes.iter_mut().flat_map(|mesh| &mut mesh.draws) {
            if let Some(&material) = overrides.get(draw.material.as_str()) {
                material.clone_into(&mut draw.material);
            }
        }
    }
    let meshes = weapon_body(&model, painted.as_ref().map(|&(_, legacy, ..)| legacy));
    let legacy_group = mesh_group(&model, LEGACY_BODY);
    let legacy = meshes
        .iter()
        .any(|mesh| mesh.groups.is_some_and(|mask| mask & legacy_group != 0));
    let root = model
        .skeleton
        .iter()
        .position(|bone| bone.name.eq_ignore_ascii_case(WEAPON_ROOT))
        .or_else(|| {
            model.skeleton.iter().position(|bone| {
                bone.name.eq_ignore_ascii_case("weapon_hand_r")
                    || bone.name.eq_ignore_ascii_case("wpnhand_r")
            })
        })
        .ok_or_else(|| model_invalid(format!("item {item} has no bone {WEAPON_ROOT}")))?;
    let finish = painted.is_some() || sticker_slots.iter().any(Option::is_some);
    let edge = if role == NativeModelRole::FirstPerson && finish {
        WEAPON_FINISH_EDGE
    } else if role == NativeModelRole::FirstPerson {
        VIEWMODEL_EDGE
    } else {
        WEAPON_EDGE
    };
    let decals = stickers::Sticker::read(source, &model_bytes, &meshes, sticker_slots, edge)?;
    let colour = Painted {
        source,
        stickers: &decals,
        paint: painted
            .as_ref()
            .map(|(kit, _, seed, wear)| (kit, *seed, *wear)),
        edge,
    };
    let mut assembled = assemble(source, &model, &meshes, false, edge, &colour)?;
    model_metadata(
        &mut assembled,
        model_path,
        &model_bytes,
        &meshes,
        role,
        true,
    )?;
    assembled.attach_inv_bind = inverse_bind_world_rows(&assembled.bones, root);
    decorations::assemble_weapon_accessories(
        source,
        &model,
        legacy,
        &decorations::Accessories {
            stattrak,
            name_tag: name_tag.is_some(),
            charm,
        },
        edge.min(VIEWMODEL_EDGE),
        &mut assembled,
    )?;
    let mut weapon = assembled.into_model();
    if role == NativeModelRole::ThirdPerson && model_path.starts_with("weapons/models/grenade/") {
        weapon.thrown_bones = model.first_frame_bones("thrown")?;
    }
    if let Some(text) = name_tag {
        nametag::engrave_nametag(&mut weapon, &text);
    }
    Ok(weapon)
}

fn model_metadata(
    assembled: &mut skinned::Assembled,
    path: &str,
    bytes: &[u8],
    meshes: &[&Mesh],
    role: NativeModelRole,
    weapon: bool,
) -> Result<()> {
    let resource = Resource::parse(bytes)?;
    let data = decode_kv3(resource.required(*b"DATA")?.data)?;
    let rig_refs = data
        .get("m_vecNmSkeletonRefs")
        .map(crate::Kv3Value::array)
        .transpose()?
        .unwrap_or_default();
    let rig = rig_refs.iter().find_map(|value| {
        let path = value.string().ok()?;
        let matches = if weapon {
            path.starts_with("animation/skeletons/weapons/")
        } else if role == NativeModelRole::FirstPerson {
            path == kit::VIEWMODEL
        } else {
            path == kit::SKELETON
        };
        matches.then(|| path.to_owned())
    });
    assembled.role = role;
    if !weapon {
        assembled.twist_constraints = super::twists::constraints(&data, &assembled.bones)?;
        if role == NativeModelRole::ThirdPerson {
            assembled.ao_capsules = super::ao_proxy::capsules(&data, &assembled.bones)?;
        }
    }
    path.clone_into(&mut assembled.model_path);
    assembled.rig = rig;
    assembled.attachments = decorations::selected_attachments(&resource, meshes, &assembled.bones)?;
    Ok(())
}

fn mesh_group(model: &Model, name: &str) -> u64 {
    model
        .mesh_groups
        .iter()
        .take(64)
        .position(|group| {
            group
                .rsplit_once("#&")
                .map_or(group.as_str(), |(_, label)| label)
                == name
        })
        .map_or(0, |index| 1 << index)
}

fn require_group(model: &Model, name: &str) -> Result<u64> {
    let mask = mesh_group(model, name);
    if mask == 0 {
        return Err(model_invalid(format!("missing mesh group {name}")));
    }
    Ok(mask)
}

fn group_meshes(model: &Model, groups: Option<u64>) -> Vec<&Mesh> {
    model
        .meshes
        .iter()
        .filter(|mesh| match groups.zip(mesh.groups) {
            Some((groups, mask)) => mask & groups != 0,
            None => mesh.shown,
        })
        .collect()
}

pub(super) fn agent_groups(model: &Model, mask: Option<u64>, glove: bool) -> Option<u64> {
    let group = |name| mesh_group(model, name);
    let default = group("thirdperson_default");
    let hidden = group("thirdperson_hide_default_gloves");
    let first = group("firstperson_default") | group("firstperson_hide_default_gloves");
    let selected = mask.filter(|mask| *mask != 0).map(|mask| {
        let extras = mask & !(first | default | hidden);
        let visible = mask & (default | hidden);
        extras
            | if visible == 0 && mask & first != 0 {
                default
            } else {
                visible
            }
    });
    if glove && hidden != 0 {
        return Some((selected.unwrap_or_default() & !default) | hidden);
    }
    selected.filter(|mask| *mask != 0)
}

pub(crate) fn read_model(source: &Source, name: &str) -> Result<Model> {
    parse_model_bytes(&source.read(name)?, name)
}

fn parse_model_bytes(bytes: &[u8], name: &str) -> Result<Model> {
    Model::parse(bytes, Skinning::Read).map_err(|error| model_invalid(format!("{name}: {error}")))
}

/// The meshes of one weapon body.
pub(crate) fn weapon_body(model: &Model, legacy: Option<bool>) -> Vec<&Mesh> {
    let old = mesh_group(model, LEGACY_BODY);
    let new = mesh_group(model, HD_BODY);
    let bodies = old | new;
    let selected = legacy
        .map(|legacy| if legacy { old } else { new })
        .filter(|&mask| mask != 0);
    model
        .meshes
        .iter()
        .filter(|mesh| {
            if bodies == 0 {
                return mesh.shown;
            }
            // Some VMDLs include a separate holster in the default mask. The
            // held-weapon mount consumes the body variant alone.
            mesh.groups.is_some_and(|groups| {
                selected.map_or(mesh.shown && groups & bodies != 0, |body| {
                    groups & body != 0
                })
            })
        })
        .collect()
}

/// Every material keeps its own colour texture.
pub(crate) struct Unpainted;

impl Colour for Unpainted {
    fn bake(&self, _: &str) -> Result<Option<PaintBake>> {
        Ok(None)
    }
}

struct GlovePaint<'a> {
    package: &'a VpkArchive,
    paint: Option<(String, u32, f32)>,
    edge: u32,
}

impl Colour for GlovePaint<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        let Some((composite, seed, wear)) = &self.paint else {
            return Ok(None);
        };
        if !material.starts_with("characters/models/shared/arms/glove_") {
            return Ok(None);
        }
        bake_glove_paint(self.package, material, composite, *seed, *wear, self.edge)
    }
}

struct Painted<'a> {
    source: &'a Source<'a>,
    stickers: &'a [stickers::Sticker],
    paint: Option<(&'a PaintKit<'a>, u32, f32)>,
    edge: u32,
}

pub(super) fn assemble_accessory(
    source: &Source<'_>,
    model: &Model,
    meshes: &[&Mesh],
    edge: u32,
    sticker_id: Option<u32>,
) -> Result<skinned::Assembled> {
    let Some(sticker) = sticker_id else {
        return assemble(source, model, meshes, true, edge, &Unpainted);
    };
    let stickers = stickers::Sticker::display_case(source, meshes, sticker, edge)?;
    let colour = Painted {
        source,
        stickers: &stickers,
        paint: None,
        edge,
    };
    assemble(source, model, meshes, true, edge, &colour)
}

impl Colour for Painted<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        self.paint
            .map(|(kit, seed, wear)| {
                bake_paint(self.source.package, material, kit, seed, wear, self.edge)
            })
            .transpose()
            .map(Option::flatten)
    }

    fn stickers(&self, material: &str) -> &[stickers::Sticker] {
        if material.contains("sticker_gaps") {
            &[]
        } else {
            self.stickers
        }
    }
}
