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
//! A weapon is one body: `body_legacy` when a skin asks for it or, unskinned,
//! whenever the model has one, else `body_hd`; a model without both is drawn
//! whole. The Dual Berettas keep the game's per-pistol joint weights. Other
//! weapons are rigid and follow the player's `wpn` bone.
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

use format::{MODEL, parse_kit, parse_model};
use skinned::{Colour, assemble, assemble_parts, encode, inverse_bind_world};
use skins::{PaintBake, PaintKit, bake_glove_paint, bake_paint};

/// Parts of the cache keys: raise one whenever the same packages would give
/// different bytes of that kind.
pub const PLAYER_KIT_REVISION: u32 = 2;
pub const AGENT_REVISION: u32 = 3;
pub const WEAPON_REVISION: u32 = 10;
/// No player asset is larger.
pub const PLAYER_ASSET_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Colour textures of agents are at most this wide.
const AGENT_EDGE: u32 = 512;
/// The same for weapons, and the edge of a skin bake.
const WEAPON_EDGE: u32 = 256;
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
    let bytes = with_source(store, |source| {
        let schema = source.schema()?;
        let model = schema
            .items
            .get(&character)
            .and_then(|item| item.model_player.as_deref())
            .filter(|model| model.starts_with("agents/models/"))
            .ok_or_else(|| MODEL.invalid(format!("item {character} is not an agent")))?;
        let model = read_model(source, model)?;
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
        let groups = agent_groups(&model, mesh_group_mask, glove_model.is_some());
        let meshes = model
            .meshes
            .iter()
            .filter(|mesh| {
                groups
                    .zip(mesh.groups)
                    .map_or(mesh.shown, |(groups, mesh_groups)| {
                        groups & mesh_groups != 0
                    })
            })
            .collect::<Vec<_>>();
        let Some(glove_model) = glove_model.as_ref() else {
            return encode(assemble(
                source, &model, &meshes, false, AGENT_EDGE, &Unpainted,
            )?);
        };
        let glove_meshes = glove_model
            .meshes
            .iter()
            .filter(|mesh| mesh.shown)
            .collect::<Vec<_>>();
        let paint = glove.and_then(|(_, kit, seed, wear)| {
            Some((schema.paint_kits.get(&kit)?.name.as_str(), seed, wear))
        });
        let colour = GlovePaint {
            package: source.package,
            paint,
        };
        encode(assemble_parts(
            source,
            &model,
            &[(&model, &meshes), (glove_model, &glove_meshes)],
            false,
            AGENT_EDGE,
            &colour,
        )?)
    })?;
    validate_agent(&bytes)?;
    Ok(bytes)
}

fn agent_groups(
    model: &crate::map_render::model::Model,
    mask: Option<u64>,
    glove: bool,
) -> Option<u64> {
    let names = model.mesh_groups.iter().take(64).enumerate();
    let group = |name: &str| {
        names
            .clone()
            .find(|(_, group)| {
                group
                    .rsplit_once("#&")
                    .is_some_and(|(_, label)| label == name)
            })
            .map_or(0, |(index, _)| 1_u64 << index)
    };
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
    let bytes = with_source(store, |source| {
        let schema = source.schema()?;
        let model = schema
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
        let model_bytes = source.read(model)?;
        let model = crate::map_render::model::Model::parse(
            &model_bytes,
            crate::map_render::model::Skinning::Read,
        )?;
        let legacy = painted.as_ref().is_none_or(|&(_, legacy, ..)| legacy);
        let meshes = weapon_body(&model, legacy);
        let root = model
            .skeleton
            .iter()
            .position(|bone| bone.name.eq_ignore_ascii_case(WEAPON_ROOT))
            .ok_or_else(|| MODEL.invalid(format!("item {item} has no bone {WEAPON_ROOT}")))?;
        let decals = stickers::Sticker::read(source, &model_bytes, &meshes, sticker_slots)?;
        let colour = Painted {
            source,
            stickers: &decals,
            paint: painted
                .as_ref()
                .map(|(kit, _, seed, wear)| (kit, *seed, *wear)),
        };
        let dual = model
            .skeleton
            .iter()
            .any(|bone| bone.name.eq_ignore_ascii_case("weapon_hand_l"));
        let mut assembled = assemble(source, &model, &meshes, !dual, WEAPON_EDGE, &colour)?;
        assembled.attach = Some(inverse_bind_world(&assembled.bones, root));
        decorations::assemble_weapon_accessories(
            source,
            &model_bytes,
            &model,
            legacy,
            &decorations::Accessories {
                stattrak,
                name_tag,
                charm,
            },
            &mut assembled,
        )?;
        encode(assembled)
    })?;
    validate_weapon(&bytes)?;
    Ok(bytes)
}

fn read_model(source: &Source, name: &str) -> Result<crate::map_render::model::Model> {
    crate::map_render::model::Model::parse(
        &source.read(name)?,
        crate::map_render::model::Skinning::Read,
    )
    .map_err(|error| MODEL.invalid(format!("{name}: {error}")))
}

/// The meshes of one weapon body.
fn weapon_body(
    model: &crate::map_render::model::Model,
    legacy: bool,
) -> Vec<&crate::map_render::model::Mesh> {
    let named = |name: &str| model.meshes.iter().find(|mesh| mesh.name == name);
    match (named(LEGACY_BODY), named(HD_BODY)) {
        (Some(old), Some(new)) => vec![if legacy { old } else { new }],
        _ => model.meshes.iter().filter(|mesh| mesh.shown).collect(),
    }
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
}

impl Colour for GlovePaint<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        let Some((kit, seed, wear)) = self.paint else {
            return Ok(None);
        };
        if !material.starts_with("characters/models/shared/arms/glove_") {
            return Ok(None);
        }
        bake_glove_paint(self.package, material, kit, seed, wear, WEAPON_EDGE)
    }
}

struct Painted<'a> {
    source: &'a Source<'a>,
    stickers: &'a [stickers::Sticker],
    paint: Option<(&'a PaintKit<'a>, u32, f32)>,
}

impl Colour for Painted<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        let painted = self
            .paint
            .map(|(kit, seed, wear)| {
                bake_paint(self.source.package, material, kit, seed, wear, WEAPON_EDGE)
            })
            .transpose()?
            .flatten();
        if self.stickers.is_empty() || material.contains("sticker_gaps") {
            return Ok(painted);
        }
        stickers::bake(self.source, material, painted, self.stickers, WEAPON_EDGE)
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
