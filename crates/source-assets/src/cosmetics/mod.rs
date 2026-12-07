mod catalog;
mod keyvalues;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use crate::{
    Cs2AssetStore, DecodedVtexImage, Result, SourceAssetError, VtexDecodeLimits,
    decode_vtex_to_browser_image_with_limits,
};

use catalog::{build_catalog, item_schema, resolve_path};
pub(crate) use keyvalues::{KvValue, decode_catalog_text, parse_key_values};

pub(crate) const ITEMS_GAME_PATH: &str = "scripts/items/items_game.txt";
const ENGLISH_LOCALIZATION_PATH: &str = "resource/csgo_english.txt";
const CHINESE_LOCALIZATION_PATH: &str = "resource/csgo_schinese.txt";
const MAXIMUM_ITEMS_GAME_BYTES: usize = 16 * 1024 * 1024;
const MAXIMUM_LOCALIZATION_BYTES: usize = 12 * 1024 * 1024;
pub(super) const MAXIMUM_CATALOG_ITEMS: usize = 4_096;
pub(super) const MAXIMUM_CATALOG_PAINTS: usize = 64_000;
pub(super) const MAXIMUM_CATALOG_TOKENS: usize = 1_500_000;
pub(super) const MAXIMUM_CATALOG_DEPTH: usize = 64;
const MAXIMUM_COSMETIC_IMAGE_BYTES: usize = 24 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct CosmeticCatalog {
    pub items: Vec<CosmeticCatalogItem>,
    pub paint_kits: Vec<CosmeticPaintKit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CosmeticCatalogItem {
    pub item_definition_index: u16,
    pub internal_name: String,
    pub display_name: String,
    pub category: CosmeticCatalogCategory,
    pub base_image_path: Option<String>,
    pub paint_kit_ids: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CosmeticCatalogCategory {
    Weapon,
    Knife,
    Gloves,
    Agent,
    Equipment,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CosmeticPaintKit {
    pub id: u32,
    pub internal_name: String,
    pub display_name: String,
    pub wear_min: f32,
    pub wear_max: f32,
    pub image_paths: BTreeMap<u16, String>,
}

impl CosmeticCatalog {
    #[must_use]
    pub fn item(&self, item_definition_index: u16) -> Option<&CosmeticCatalogItem> {
        self.items
            .binary_search_by_key(&item_definition_index, |item| item.item_definition_index)
            .ok()
            .and_then(|index| self.items.get(index))
    }

    #[must_use]
    pub fn paint_kit(&self, id: u32) -> Option<&CosmeticPaintKit> {
        self.paint_kits
            .binary_search_by_key(&id, |paint| paint.id)
            .ok()
            .and_then(|index| self.paint_kits.get(index))
    }

    #[must_use]
    pub fn image_path(&self, item_definition_index: u16, paint_kit: u32) -> Option<&str> {
        if paint_kit == 0 {
            return self
                .item(item_definition_index)
                .and_then(|item| item.base_image_path.as_deref());
        }
        self.paint_kit(paint_kit)
            .and_then(|paint| paint.image_paths.get(&item_definition_index))
            .map(String::as_str)
    }
}

/// What the player assets read of `items_game`: no localisation, no images.
#[derive(Debug, Default)]
pub(crate) struct ItemSchema {
    pub(crate) items: BTreeMap<u16, SchemaItem>,
    pub(crate) paint_kits: BTreeMap<u32, SchemaPaintKit>,
    pub(crate) stickers: BTreeMap<u32, String>,
    pub(crate) charms: BTreeMap<u32, String>,
}

/// One item definition, its prefabs resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SchemaItem {
    /// Such as `weapon_ak47` or `customplayer_ct_map_based`.
    pub(crate) name: String,
    /// The third-person model, such as `weapons/models/ak47/weapon_rif_ak47.vmdl`.
    pub(crate) model_player: Option<String>,
    /// `visuals/player_animation_extension`, such as `ak`.
    pub(crate) animation_extension: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SchemaPaintKit {
    pub(crate) name: String,
    /// The skin is laid out for the model's `body_legacy` mesh group.
    pub(crate) use_legacy_model: bool,
    pub(crate) composite_material_path: Option<String>,
    /// What an item's wear of 0 and 1 stand for; a kit that leaves one out
    /// takes that of kit 0, as the game does.
    pub(crate) wear_remap_min: f32,
    pub(crate) wear_remap_max: f32,
}

type ItemSchemaCache = Mutex<HashMap<(PathBuf, u32), Arc<ItemSchema>>>;

static ITEM_SCHEMA_CACHE: OnceLock<ItemSchemaCache> = OnceLock::new();

impl Cs2AssetStore {
    /// The item definitions, paint kits, stickers, and charms of the installed
    /// game's item schema, parsed on first use and cached per installation.
    pub(crate) fn item_schema(&self) -> Result<Arc<ItemSchema>> {
        let package = self
            .package()
            .ok_or_else(|| SourceAssetError::EntryNotFound(ITEMS_GAME_PATH.to_owned()))?;
        let entry = package
            .entry(ITEMS_GAME_PATH)?
            .ok_or_else(|| SourceAssetError::EntryNotFound(ITEMS_GAME_PATH.to_owned()))?;
        let key = (self.content_root().to_path_buf(), entry.crc32());
        let cache = ITEM_SCHEMA_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock()
            && let Some(schema) = guard.get(&key)
        {
            return Ok(Arc::clone(schema));
        }
        let bytes = package.read(ITEMS_GAME_PATH)?;
        enforce_catalog_size(
            "cosmetic item schema",
            bytes.len(),
            MAXIMUM_ITEMS_GAME_BYTES,
        )?;
        let schema = Arc::new(item_schema(&parse_key_values(&decode_catalog_text(
            &bytes,
        )?)?)?);
        if let Ok(mut guard) = cache.lock() {
            return Ok(Arc::clone(
                guard.entry(key).or_insert_with(|| Arc::clone(&schema)),
            ));
        }
        Ok(schema)
    }

    /// Builds a bounded catalog from the locally installed game's public item schema.
    pub fn cosmetic_catalog(&self) -> Result<CosmeticCatalog> {
        self.cosmetic_catalog_for_locale("en-US")
    }

    /// Builds a bounded catalog using the closest installed localization.
    pub fn cosmetic_catalog_for_locale(&self, locale: &str) -> Result<CosmeticCatalog> {
        let package = self
            .package()
            .ok_or_else(|| SourceAssetError::EntryNotFound(ITEMS_GAME_PATH.to_owned()))?;
        let items_bytes = package.read(ITEMS_GAME_PATH)?;
        enforce_catalog_size(
            "cosmetic item schema",
            items_bytes.len(),
            MAXIMUM_ITEMS_GAME_BYTES,
        )?;
        let preferred_localization = if locale.to_ascii_lowercase().starts_with("zh") {
            CHINESE_LOCALIZATION_PATH
        } else {
            ENGLISH_LOCALIZATION_PATH
        };
        let localization_bytes = package.read(preferred_localization).or_else(|error| {
            if preferred_localization == ENGLISH_LOCALIZATION_PATH {
                Err(error)
            } else {
                package.read(ENGLISH_LOCALIZATION_PATH)
            }
        })?;
        enforce_catalog_size(
            "cosmetic localization",
            localization_bytes.len(),
            MAXIMUM_LOCALIZATION_BYTES,
        )?;
        let items_text = decode_catalog_text(&items_bytes)?;
        let localization_text = decode_catalog_text(&localization_bytes)?;
        let schema = parse_key_values(&items_text)?;
        let localization = parse_key_values(&localization_text)?;
        build_catalog(&package, &schema, &localization)
    }

    /// Decodes one allow-listed inventory texture selected from a generated catalog.
    pub fn cosmetic_image(&self, virtual_path: &str) -> Result<DecodedVtexImage> {
        validate_cosmetic_image_path(virtual_path)?;
        let package = self
            .package()
            .ok_or_else(|| SourceAssetError::EntryNotFound(virtual_path.to_owned()))?;
        let entry = package
            .entry(virtual_path)?
            .ok_or_else(|| SourceAssetError::EntryNotFound(virtual_path.to_owned()))?;
        enforce_catalog_size(
            "cosmetic inventory image",
            usize::try_from(entry.total_size()).unwrap_or(usize::MAX),
            MAXIMUM_COSMETIC_IMAGE_BYTES,
        )?;
        let bytes = package.read(virtual_path)?;
        decode_vtex_to_browser_image_with_limits(
            &bytes,
            VtexDecodeLimits {
                max_resource_size: MAXIMUM_COSMETIC_IMAGE_BYTES,
                max_dimension: 4_096,
                max_pixels: 4_096 * 4_096,
                max_decoded_bytes: 64 * 1024 * 1024,
                max_encoded_bytes: 32 * 1024 * 1024,
                ..VtexDecodeLimits::default()
            },
        )
    }
}

fn validate_cosmetic_image_path(path: &str) -> Result<()> {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let allowed_prefix = normalized.starts_with("panorama/images/econ/");
    let allowed_suffix = normalized.ends_with("_png.vtex_c");
    let safe = !normalized.starts_with('/')
        && !normalized.contains("../")
        && !normalized.contains("//")
        && normalized.len() <= 1_024
        && normalized.is_ascii();
    if allowed_prefix && allowed_suffix && safe && normalized == path {
        Ok(())
    } else {
        Err(SourceAssetError::InvalidCosmeticImagePath(path.to_owned()))
    }
}

pub(super) fn enforce_catalog_size(kind: &'static str, actual: usize, limit: usize) -> Result<()> {
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind,
            actual: u64::try_from(actual).unwrap_or(u64::MAX),
            limit: u64::try_from(limit).unwrap_or(u64::MAX),
        });
    }
    Ok(())
}

pub(crate) fn resolve_field(
    value: &KvValue,
    prefabs: &BTreeMap<String, KvValue>,
    field: &str,
    depth: usize,
) -> Option<String> {
    resolve_path(value, prefabs, &[field], depth)
}

pub(super) fn catalog_error(offset: usize, message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidCosmeticCatalog {
        offset,
        message: message.into(),
    }
}
