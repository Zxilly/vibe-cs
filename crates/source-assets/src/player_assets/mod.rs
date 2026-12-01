//! Players for the 3D preview, built from the installed game package: one
//! [player kit](build_player_kit) of skeleton, clips and weapon table, an
//! [agent](build_agent) per character, and a [weapon](build_weapon) per item
//! and skin. [`format`] describes both kinds. Nothing is written or cached.
//!
//! An agent is the meshes its default mesh groups show (third-person body and
//! gloves). Every agent's bones that the animation skeleton also has carry the
//! same bind pose, so the kit's clips pose each one by bone name; a model bone
//! the clips do not name follows its parent at bind.
//!
//! A weapon is one body: `body_legacy` when a skin asks for it or, unskinned,
//! whenever the model has one, else `body_hd`; a model without both is drawn
//! whole. Its vertices stay in model space at bind on bone 0, the root bone
//! `weapon`, which follows the player's `wpn` bone. The Dual Berettas' second
//! pistol is therefore not posed apart.
use crate::{Cs2AssetStore, Result, SourceAssetError, VpkArchive, read_compiled_resource};

mod format;
mod items;
mod kit;
mod nm;
#[cfg(test)]
mod real_install;
mod skinned;
mod skins;
#[cfg(test)]
mod tests;

use format::{MODEL, parse_kit, parse_model};
use skinned::{Colour, assemble, encode, inverse_bind_world};
use skins::{PaintBake, PaintKit, bake_paint};

/// Parts of the cache keys: raise one whenever the same packages would give
/// different bytes of that kind.
pub const PLAYER_KIT_REVISION: u32 = 1;
pub const AGENT_REVISION: u32 = 2;
pub const WEAPON_REVISION: u32 = 3;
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

/// The agent of a character item definition (`m_nPawnCharacterDefIndex`),
/// validated.
pub fn build_agent(store: &Cs2AssetStore, character: u16) -> Result<Vec<u8>> {
    let bytes = with_source(store, |source| {
        let schema = source.schema()?;
        let model = schema
            .items
            .get(&character)
            .and_then(|item| item.model_player.as_deref())
            .filter(|model| model.starts_with("agents/models/"))
            .ok_or_else(|| MODEL.invalid(format!("item {character} is not an agent")))?;
        let model = read_model(source, model)?;
        let meshes = model
            .meshes
            .iter()
            .filter(|mesh| mesh.shown)
            .collect::<Vec<_>>();
        encode(assemble(
            source, &model, &meshes, false, AGENT_EDGE, &Unpainted,
        )?)
    })?;
    validate_agent(&bytes)?;
    Ok(bytes)
}

/// The weapon of an item definition, painted with `(paint kit, seed, wear)`
/// when the kit is not 0, validated. The wear counts to two decimals; a kit the
/// installed schema does not know is drawn unskinned.
pub fn build_weapon(
    store: &Cs2AssetStore,
    item: u16,
    paint: Option<(u32, u32, f32)>,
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
        let model = read_model(source, model)?;
        let legacy = painted.as_ref().is_none_or(|&(_, legacy, ..)| legacy);
        let meshes = weapon_body(&model, legacy);
        let root = model
            .skeleton
            .iter()
            .position(|bone| bone.name.eq_ignore_ascii_case(WEAPON_ROOT))
            .ok_or_else(|| MODEL.invalid(format!("item {item} has no bone {WEAPON_ROOT}")))?;
        let colour = Painted {
            package: source.package,
            paint: painted
                .as_ref()
                .map(|(kit, _, seed, wear)| (kit, *seed, *wear)),
        };
        let mut assembled = assemble(source, &model, &meshes, true, WEAPON_EDGE, &colour)?;
        assembled.attach = Some(inverse_bind_world(&assembled.bones, root));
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

struct Painted<'a> {
    package: &'a VpkArchive,
    paint: Option<(&'a PaintKit<'a>, u32, f32)>,
}

impl Colour for Painted<'_> {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>> {
        match self.paint {
            Some((kit, seed, wear)) => {
                bake_paint(self.package, material, kit, seed, wear, WEAPON_EDGE)
            }
            None => Ok(None),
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
