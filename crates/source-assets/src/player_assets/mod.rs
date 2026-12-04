//! Players for the 3D preview, built from the installed game package: one
//! [player kit](build_player_kit) of skeleton, clips and weapon table, an
//! [agent](build_agent_appearance) per character and appearance, and a
//! [weapon](build_weapon_appearance) per item and skin. [`format`] describes
//! both kinds. Nothing is written or cached.
//!
//! An agent is the meshes its default mesh groups show (third-person body and
//! gloves). Every agent's bones that the animation skeleton also has carry the
//! same bind pose, so the kit's clips pose each one by bone name; a model bone
//! the clips do not name follows its parent at bind.
//!
//! A held weapon uses the model's default body unless its paint selects an
//! alternate body. Models without a body group use their default mesh groups.
use crate::{Cs2AssetStore, Result, SourceAssetError, VpkArchive, read_compiled_resource};

mod decorations;
mod format;
mod items;
mod kit;
mod nm;
#[cfg(test)]
mod real_install;
mod skinned;
mod skins;
mod stickers;
#[cfg(test)]
mod tests;

use format::{MODEL, ModelRole, parse_kit, parse_model};
use skinned::{Colour, assemble, assemble_parts, encode, inverse_bind_world};
use skins::{PaintBake, PaintKit, bake_glove_paint, bake_paint};

/// Parts of the cache keys: raise one whenever the same packages would give
/// different bytes of that kind.
pub const PLAYER_KIT_REVISION: u32 = 4;
pub const AGENT_REVISION: u32 = 10;
pub const WEAPON_REVISION: u32 = 18;
/// No player asset is larger.
pub const PLAYER_ASSET_MAX_BYTES: usize = 64 * 1024 * 1024;
const PLAYER_TEXTURE_MAX_BYTES: usize = 192 * 1024 * 1024;

/// Colour textures of agents are at most this wide.
const AGENT_EDGE: u32 = 512;
/// The same for weapons, and the edge of a skin bake.
const WEAPON_EDGE: u32 = 256;
const VIEWMODEL_EDGE: u32 = 1024;
const WEAPON_FINISH_EDGE: u32 = 2048;
const LEGACY_BODY: &str = "body_legacy";
const HD_BODY: &str = "body_hd";
const WEAPON_ROOT: &str = "weapon";

/// The game package and what is read from it.
pub(crate) struct Source<'a> {
    store: &'a Cs2AssetStore,
    package: &'a VpkArchive,
}

impl Source<'_> {
    /// A compiled resource by its source name, such as `a/b.vmdl`.
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        read_compiled_resource(&[self.package], name)
    }

    fn schema(&self) -> Result<std::sync::Arc<crate::cosmetics::ItemSchema>> {
        self.store.item_schema()
    }
}

/// Every file a player asset is read from, whether it exists or not: whoever
/// caches one fingerprints them all.
pub fn player_asset_packages(store: &Cs2AssetStore) -> [std::path::PathBuf; 1] {
    [store.content_root().join("pak01_dir.vpk")]
}

fn with_source<T>(store: &Cs2AssetStore, build: impl FnOnce(&Source) -> Result<T>) -> Result<T> {
    let package = store
        .package()
        .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".to_owned()))?;
    build(&Source {
        store,
        package: &package,
    })
}

/// The installation's player kit, validated.
pub fn build_player_kit(store: &Cs2AssetStore) -> Result<Vec<u8>> {
    let bytes = with_source(store, kit::build)?;
    validate_player_kit(&bytes)?;
    Ok(bytes)
}

/// Builds the validated third-person agent of a character item definition
/// (`m_nPawnCharacterDefIndex`) with its chosen body group and optional glove
/// model. A glove tuple is item, paint kit, seed and wear.
pub fn build_agent_appearance(
    store: &Cs2AssetStore,
    character: u16,
    mesh_group_mask: Option<u64>,
    glove: Option<(u16, u32, u32, f32)>,
) -> Result<Vec<u8>> {
    build_agent_for_role(
        store,
        character,
        mesh_group_mask,
        glove,
        ModelRole::ThirdPerson,
    )
}

fn build_agent_for_role(
    store: &Cs2AssetStore,
    character: u16,
    mesh_group_mask: Option<u64>,
    glove: Option<(u16, u32, u32, f32)>,
    role: ModelRole,
) -> Result<Vec<u8>> {
    let bytes = with_source(store, |source| {
        let schema = source.schema()?;
        let model_path = schema
            .items
            .get(&character)
            .and_then(|item| item.model_player.as_deref())
            .filter(|model| model.starts_with("agents/models/"))
            .ok_or_else(|| MODEL.invalid(format!("item {character} is not an agent")))?;
        let model_bytes = source.read(model_path)?;
        let model = parse_model_bytes(&model_bytes, model_path)?;
        let glove_item = glove.and_then(|(item, ..)| {
            schema
                .items
                .get(&item)?
                .model_player
                .as_deref()
                .filter(|path| path.starts_with("agents/models/shared/arms/"))
        });
        let glove_model = glove_item
            .map(|path| read_model(source, path))
            .transpose()?;
        let first_person = role == ModelRole::FirstPerson;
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
        let paint = glove.and_then(|(_, kit, seed, wear)| {
            Some((schema.paint_kits.get(&kit)?.name.as_str(), seed, wear))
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
            &model_bytes,
            &meshes,
            role,
            false,
        )?;
        encode(assembled)
    })?;
    validate_agent(&bytes)?;
    Ok(bytes)
}

fn mesh_group(model: &crate::map_render::model::Model, name: &str) -> u64 {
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

fn require_group(model: &crate::map_render::model::Model, name: &str) -> Result<u64> {
    let mask = mesh_group(model, name);
    if mask == 0 {
        return Err(MODEL.invalid(format!("missing mesh group {name}")));
    }
    Ok(mask)
}

fn group_meshes(
    model: &crate::map_render::model::Model,
    groups: Option<u64>,
) -> Vec<&crate::map_render::model::Mesh> {
    model
        .meshes
        .iter()
        .filter(|mesh| match groups.zip(mesh.groups) {
            Some((groups, mask)) => mask & groups != 0,
            None => mesh.shown,
        })
        .collect()
}

fn agent_groups(
    model: &crate::map_render::model::Model,
    mask: Option<u64>,
    glove: bool,
) -> Option<u64> {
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

#[cfg(test)]
fn build_weapon(
    store: &Cs2AssetStore,
    item: u16,
    paint: Option<(u32, u32, f32)>,
) -> Result<Vec<u8>> {
    build_weapon_appearance(store, item, paint, [None; 5], false, false, None)
}

/// Builds and validates the weapon of an item definition, with installed
/// decals and native accessory attachment points. Paint is `(kit, seed, wear)`;
/// wear is rounded to two decimals. The installed schema supplies the paint kit.
pub fn build_weapon_appearance(
    store: &Cs2AssetStore,
    item: u16,
    paint: Option<(u32, u32, f32)>,
    sticker_slots: [Option<[u32; 7]>; 5],
    stattrak: bool,
    name_tag: bool,
    charm: Option<(u32, Option<[f32; 3]>)>,
) -> Result<Vec<u8>> {
    build_weapon_for_role(
        store,
        item,
        paint,
        sticker_slots,
        stattrak,
        name_tag,
        charm,
        ModelRole::ThirdPerson,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "appearance inputs and the model role"
)]
fn build_weapon_for_role(
    store: &Cs2AssetStore,
    item: u16,
    paint: Option<(u32, u32, f32)>,
    sticker_slots: [Option<[u32; 7]>; 5],
    stattrak: bool,
    name_tag: bool,
    charm: Option<(u32, Option<[f32; 3]>)>,
    role: ModelRole,
) -> Result<Vec<u8>> {
    let bytes = with_source(store, |source| {
        let schema = source.schema()?;
        let model_path = schema
            .items
            .get(&item)
            .and_then(|item| item.model_player.as_deref())
            .filter(|model| model.starts_with("weapons/models/"))
            .ok_or_else(|| MODEL.invalid(format!("item {item} is not a weapon")))?;
        let painted = paint
            .filter(|&(kit, ..)| kit != 0)
            .and_then(|(id, seed, wear)| {
                let kit = schema.paint_kits.get(&id)?;
                Some((
                    PaintKit {
                        name: &kit.name,
                        composite_material_path: kit.composite_material_path.as_deref(),
                        wear_remap_min: kit.wear_remap_min,
                        wear_remap_max: kit.wear_remap_max,
                    },
                    kit.use_legacy_model,
                    seed,
                    (wear * 100.0).round() / 100.0,
                ))
            });
        let model_bytes = source.read(model_path)?;
        let model = parse_model_bytes(&model_bytes, model_path)?;
        let meshes = weapon_body(&model, painted.as_ref().map(|&(_, legacy, ..)| legacy));
        let legacy_group = mesh_group(&model, LEGACY_BODY);
        let legacy = meshes
            .iter()
            .any(|mesh| mesh.groups.is_some_and(|mask| mask & legacy_group != 0));
        let root = model
            .skeleton
            .iter()
            .position(|bone| bone.name.eq_ignore_ascii_case(WEAPON_ROOT))
            .ok_or_else(|| MODEL.invalid(format!("item {item} has no bone {WEAPON_ROOT}")))?;
        let finish = painted.is_some() || sticker_slots.iter().any(Option::is_some);
        let edge = if role == ModelRole::FirstPerson && finish {
            WEAPON_FINISH_EDGE
        } else if role == ModelRole::FirstPerson {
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
        assembled.attach = Some(inverse_bind_world(&assembled.bones, root));
        decorations::assemble_weapon_accessories(
            source,
            &model,
            legacy,
            &decorations::Accessories {
                stattrak,
                name_tag,
                charm,
            },
            edge.min(VIEWMODEL_EDGE),
            &mut assembled,
        )?;
        encode(assembled)
    })?;
    validate_weapon(&bytes)?;
    Ok(bytes)
}

fn model_metadata(
    assembled: &mut skinned::Assembled,
    path: &str,
    bytes: &[u8],
    meshes: &[&crate::map_render::model::Mesh],
    role: ModelRole,
    weapon: bool,
) -> Result<()> {
    let resource = crate::Resource::parse(bytes)?;
    let data = crate::decode_kv3(resource.required(*b"DATA")?.data)?;
    let rig_refs = data
        .get("m_vecNmSkeletonRefs")
        .map(crate::Kv3Value::array)
        .transpose()?
        .unwrap_or_default();
    let rig = rig_refs.iter().find_map(|value| {
        let path = value.string().ok()?;
        let matches = if weapon {
            path.starts_with("animation/skeletons/weapons/")
        } else if role == ModelRole::FirstPerson {
            path == kit::VIEWMODEL
        } else {
            path == kit::SKELETON
        };
        matches.then(|| path.to_owned())
    });
    assembled.role = role;
    path.clone_into(&mut assembled.model_path);
    assembled.rig = rig;
    assembled.attachments = decorations::selected_attachments(&resource, meshes, &assembled.bones)?;
    Ok(())
}

impl Cs2AssetStore {
    /// Build the in-eye arms and optional economy gloves from the installed
    /// agent model's native first-person mesh groups.
    pub fn build_first_person_agent(
        &self,
        character: u16,
        glove: Option<(u16, u32, u32, f32)>,
    ) -> Result<Vec<u8>> {
        build_agent_for_role(self, character, None, glove, ModelRole::FirstPerson)
    }

    /// Build the shared weapon rig with the first-person texture tier.
    pub fn build_first_person_weapon(
        &self,
        item: u16,
        paint: Option<(u32, u32, f32)>,
        sticker_slots: [Option<[u32; 7]>; 5],
        stattrak: bool,
        name_tag: bool,
        charm: Option<(u32, Option<[f32; 3]>)>,
    ) -> Result<Vec<u8>> {
        build_weapon_for_role(
            self,
            item,
            paint,
            sticker_slots,
            stattrak,
            name_tag,
            charm,
            ModelRole::FirstPerson,
        )
    }
}

fn read_model(source: &Source, name: &str) -> Result<crate::map_render::model::Model> {
    parse_model_bytes(&source.read(name)?, name)
}

fn parse_model_bytes(bytes: &[u8], name: &str) -> Result<crate::map_render::model::Model> {
    crate::map_render::model::Model::parse(bytes, crate::map_render::model::Skinning::Read)
        .map_err(|error| MODEL.invalid(format!("{name}: {error}")))
}

/// The meshes of one weapon body.
fn weapon_body(
    model: &crate::map_render::model::Model,
    legacy: Option<bool>,
) -> Vec<&crate::map_render::model::Mesh> {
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
struct Unpainted;

impl Colour for Unpainted {
    fn bake(&self, _: &str) -> Result<Option<PaintBake>> {
        Ok(None)
    }
}

struct GlovePaint<'a> {
    package: &'a VpkArchive,
    paint: Option<(&'a str, u32, f32)>,
    edge: u32,
}

impl Colour for GlovePaint<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        let Some((kit, seed, wear)) = self.paint else {
            return Ok(None);
        };
        if !material.starts_with("characters/models/shared/arms/glove_") {
            return Ok(None);
        }
        bake_glove_paint(self.package, material, kit, seed, wear, self.edge)
    }
}

struct Painted<'a> {
    source: &'a Source<'a>,
    stickers: &'a [stickers::Sticker],
    paint: Option<(&'a PaintKit<'a>, u32, f32)>,
    edge: u32,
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

/// Check a kit read back from disk: container, checksum, views and references.
pub fn validate_player_kit(bytes: &[u8]) -> Result<()> {
    parse_kit(bytes).map(drop)
}

/// The same for an agent.
pub fn validate_agent(bytes: &[u8]) -> Result<()> {
    parse_model(bytes, false).map(drop)
}

/// The same for a weapon.
pub fn validate_weapon(bytes: &[u8]) -> Result<()> {
    parse_model(bytes, true).map(drop)
}
