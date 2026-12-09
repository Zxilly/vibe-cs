use std::collections::{BTreeMap, BTreeSet};

use crate::Result;

use super::{
    CosmeticCatalog, CosmeticCatalogCategory, CosmeticCatalogItem, CosmeticPaintKit, ItemSchema,
    KvValue, MAXIMUM_CATALOG_ITEMS, MAXIMUM_CATALOG_PAINTS, SchemaItem, SchemaPaintKit,
    catalog_error, enforce_catalog_size, resolve_field,
};

pub(super) fn build_catalog(
    package: &crate::VpkArchive,
    schema: &KvValue,
    localization: &KvValue,
) -> Result<CosmeticCatalog> {
    let root = schema.child("items_game").unwrap_or(schema);
    let items = root
        .child("items")
        .and_then(KvValue::object)
        .ok_or_else(|| catalog_error(0, "items_game.items is missing"))?;
    let prefabs = root
        .child("prefabs")
        .and_then(KvValue::object)
        .ok_or_else(|| catalog_error(0, "items_game.prefabs is missing"))?;
    let localized_tokens = localization_tokens(localization);
    let mut catalog_items = Vec::new();
    let mut names = Vec::<(String, u16)>::new();
    for (raw_id, item) in items {
        let Ok(id) = raw_id.parse::<u16>() else {
            continue;
        };
        if id == 0 || item.object().is_none() {
            continue;
        }
        let Some(name) = resolve_field(item, prefabs, "name", 0) else {
            continue;
        };
        if name.is_empty() || name == "default" {
            continue;
        }
        let category = category_for(&name, item, prefabs);
        let display_token = resolve_field(item, prefabs, "item_name", 0);
        let display_name = localize(display_token.as_deref(), &localized_tokens)
            .unwrap_or_else(|| humanize(&name));
        let image_inventory = resolve_field(item, prefabs, "image_inventory", 0);
        let base_image_path = image_inventory
            .map(|path| format!("panorama/images/{path}_png.vtex_c"))
            .filter(|path| package.entry(path).ok().flatten().is_some());
        catalog_items.push(CosmeticCatalogItem {
            item_definition_index: id,
            internal_name: name.clone(),
            display_name,
            category,
            base_image_path,
            paint_kit_ids: Vec::new(),
        });
        names.push((name, id));
        enforce_catalog_size(
            "cosmetic item count",
            catalog_items.len(),
            MAXIMUM_CATALOG_ITEMS,
        )?;
    }
    catalog_items.sort_by_key(|item| item.item_definition_index);
    names.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));

    let paint_nodes = root
        .child("paint_kits")
        .and_then(KvValue::object)
        .ok_or_else(|| catalog_error(0, "items_game.paint_kits is missing"))?;
    let default_wear = paint_kit_default_wear(paint_nodes);
    let mut paint_kits = BTreeMap::<u32, CosmeticPaintKit>::new();
    let mut paint_names = BTreeMap::<String, u32>::new();
    for (raw_id, paint) in paint_nodes {
        let Ok(id) = raw_id.parse::<u32>() else {
            continue;
        };
        let Some(internal_name) = paint.child("name").and_then(KvValue::text) else {
            continue;
        };
        let display_name = localize(
            paint.child("description_tag").and_then(KvValue::text),
            &localized_tokens,
        )
        .or_else(|| {
            localize(
                paint.child("description_string").and_then(KvValue::text),
                &localized_tokens,
            )
        })
        .unwrap_or_else(|| humanize(internal_name));
        let wear_min = parsed_float(paint, "wear_remap_min", default_wear.min);
        let wear_max = parsed_float(paint, "wear_remap_max", default_wear.max);
        paint_names.insert(internal_name.to_owned(), id);
        paint_kits.insert(
            id,
            CosmeticPaintKit {
                id,
                internal_name: internal_name.to_owned(),
                display_name,
                wear_min,
                wear_max,
                image_paths: BTreeMap::new(),
            },
        );
        enforce_catalog_size(
            "cosmetic paint count",
            paint_kits.len(),
            MAXIMUM_CATALOG_PAINTS,
        )?;
    }

    let prefix = "panorama/images/econ/default_generated/";
    let suffix = "_light_png.vtex_c";
    for entry in package.entries() {
        let path = entry.path();
        let Some(file) = path
            .strip_prefix(prefix)
            .and_then(|path| path.strip_suffix(suffix))
        else {
            continue;
        };
        let Some((item_name, item_id)) = names.iter().find(|(name, _)| {
            file.starts_with(name) && file.as_bytes().get(name.len()) == Some(&b'_')
        }) else {
            continue;
        };
        let paint_name = &file[item_name.len() + 1..];
        let Some(paint_id) = paint_names.get(paint_name).copied() else {
            continue;
        };
        if let Some(paint) = paint_kits.get_mut(&paint_id) {
            paint.image_paths.insert(*item_id, path.to_owned());
        }
    }

    let mut item_paints = BTreeMap::<u16, BTreeSet<u32>>::new();
    for paint in paint_kits.values() {
        for item_id in paint.image_paths.keys() {
            item_paints.entry(*item_id).or_default().insert(paint.id);
        }
    }
    for item in &mut catalog_items {
        item.paint_kit_ids = item_paints
            .remove(&item.item_definition_index)
            .unwrap_or_default()
            .into_iter()
            .collect();
    }
    Ok(CosmeticCatalog {
        items: catalog_items,
        paint_kits: paint_kits.into_values().collect(),
    })
}

pub(super) fn item_schema(schema: &KvValue) -> Result<ItemSchema> {
    let root = schema.child("items_game").unwrap_or(schema);
    let section = |name: &str| {
        root.child(name)
            .and_then(KvValue::object)
            .ok_or_else(|| catalog_error(0, format!("items_game.{name} is missing")))
    };
    let prefabs = section("prefabs")?;
    let mut items = BTreeMap::new();
    for (raw_id, item) in section("items")? {
        let (Ok(id), Some(_)) = (raw_id.parse::<u16>(), item.object()) else {
            continue;
        };
        let Some(name) = resolve_field(item, prefabs, "name", 0) else {
            continue;
        };
        items.insert(
            id,
            SchemaItem {
                name,
                model_player: resolve_field(item, prefabs, "model_player", 0),
                animation_extension: resolve_path(
                    item,
                    prefabs,
                    &["visuals", "player_animation_extension"],
                    0,
                ),
            },
        );
    }
    let kits = section("paint_kits")?;
    let default_wear = paint_kit_default_wear(kits);
    let mut paint_kits = BTreeMap::new();
    for (raw_id, kit) in kits {
        let (Ok(id), Some(name)) = (
            raw_id.parse::<u32>(),
            kit.child("name").and_then(KvValue::text),
        ) else {
            continue;
        };
        paint_kits.insert(
            id,
            SchemaPaintKit {
                name: name.to_owned(),
                use_legacy_model: kit.child("use_legacy_model").and_then(KvValue::text)
                    == Some("1"),
                composite_material_path: kit
                    .child("composite_material_path")
                    .and_then(KvValue::text)
                    .filter(|path| !path.is_empty())
                    .map(str::to_owned),
                wear_remap_min: parsed_float(kit, "wear_remap_min", default_wear.min),
                wear_remap_max: parsed_float(kit, "wear_remap_max", default_wear.max),
            },
        );
    }
    let names = |section_name, path_key| {
        root.child(section_name)
            .and_then(KvValue::object)
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| {
                Some((key.parse().ok()?, value.child(path_key)?.text()?.to_owned()))
            })
            .collect()
    };
    let stickers = names("sticker_kits", "sticker_material");
    let charms = names("keychain_definitions", "pedestal_display_model");
    Ok(ItemSchema {
        items,
        paint_kits,
        stickers,
        charms,
    })
}

fn localization_tokens(root: &KvValue) -> BTreeMap<String, String> {
    let tokens = root
        .child("lang")
        .and_then(|lang| lang.child("Tokens").or_else(|| lang.child("tokens")))
        .and_then(KvValue::object);
    tokens.map_or_else(BTreeMap::new, |tokens| {
        tokens
            .iter()
            .filter_map(|(key, value)| {
                value.text().map(|value| {
                    (
                        key.trim_start_matches('#').to_ascii_lowercase(),
                        value.to_owned(),
                    )
                })
            })
            .collect()
    })
}

fn localize(token: Option<&str>, localization: &BTreeMap<String, String>) -> Option<String> {
    let token = token?.trim_start_matches('#').to_ascii_lowercase();
    localization.get(&token).cloned()
}

/// A text nested under `path`, from the value itself or else its prefabs, the
/// first named first.
pub(super) fn resolve_path(
    value: &KvValue,
    prefabs: &BTreeMap<String, KvValue>,
    path: &[&str],
    depth: usize,
) -> Option<String> {
    if depth > 16 {
        return None;
    }
    let own = path
        .iter()
        .try_fold(value, |node, key| node.child(key))
        .and_then(KvValue::text);
    if let Some(own) = own {
        return Some(own.to_owned());
    }
    let prefab_names = value.child("prefab").and_then(KvValue::text)?;
    prefab_names.split_ascii_whitespace().find_map(|name| {
        prefabs
            .get(name)
            .and_then(|prefab| resolve_path(prefab, prefabs, path, depth + 1))
    })
}

fn category_for(
    name: &str,
    item: &KvValue,
    prefabs: &BTreeMap<String, KvValue>,
) -> CosmeticCatalogCategory {
    let class = resolve_field(item, prefabs, "item_class", 0).unwrap_or_default();
    let combined = format!("{name} {class}").to_ascii_lowercase();
    if combined.contains("customplayer") || combined.contains("agent") {
        CosmeticCatalogCategory::Agent
    } else if combined.contains("glove") || combined.contains("hands") {
        CosmeticCatalogCategory::Gloves
    } else if combined.contains("knife") || combined.contains("bayonet") {
        CosmeticCatalogCategory::Knife
    } else if combined.contains("weapon") {
        CosmeticCatalogCategory::Weapon
    } else {
        CosmeticCatalogCategory::Equipment
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PaintKitWear {
    pub(super) min: f32,
    pub(super) max: f32,
}

pub(super) fn paint_kit_default_wear(kits: &BTreeMap<String, KvValue>) -> PaintKitWear {
    let default = kits.get("0");
    let fallback =
        |key: &str, value: f32| default.map_or(value, |kit| parsed_float(kit, key, value));
    PaintKitWear {
        min: fallback("wear_remap_min", 0.0),
        max: fallback("wear_remap_max", 1.0),
    }
}

fn parsed_float(value: &KvValue, key: &str, fallback: f32) -> f32 {
    value
        .child(key)
        .and_then(KvValue::text)
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(fallback)
        .clamp(0.0, 1.0)
}

fn humanize(value: &str) -> String {
    value
        .trim_start_matches("weapon_")
        .replace('_', " ")
        .split_whitespace()
        .map(|part| {
            let mut characters = part.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}
