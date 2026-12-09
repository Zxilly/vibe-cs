use std::fmt::Write as _;

use super::*;

#[test]
fn parser_handles_comments_escapes_and_utf16() {
    let parsed = parse_key_values("// comment\n\"root\" { \"name\" \"A\\\"B\" }").expect("parse");
    assert_eq!(
        parsed
            .child("root")
            .and_then(|root| root.child("name"))
            .and_then(KvValue::text),
        Some("A\"B")
    );
    let utf16 = "\u{feff}\"lang\" { \"Tokens\" { \"A\" \"B\" } }"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let decoded = decode_catalog_text(&utf16).expect("decode UTF-16");
    assert!(decoded.contains("Tokens"));
}

#[test]
fn cosmetic_paths_are_strictly_namespaced() {
    assert!(
        validate_cosmetic_image_path(
            "panorama/images/econ/default_generated/weapon_ak47_test_light_png.vtex_c"
        )
        .is_ok()
    );
    assert!(validate_cosmetic_image_path("../secret.vtex_c").is_err());
    assert!(
        validate_cosmetic_image_path("panorama/images/econ/../../secret_png.vtex_c").is_err()
    );
}

#[test]
fn parser_merges_repeated_object_sections() {
    let parsed = parse_key_values(
        "\"root\" { \"items\" { \"1\" \"first\" } \"items\" { \"2\" \"second\" } }",
    )
    .expect("parse repeated sections");
    let items = parsed
        .child("root")
        .and_then(|root| root.child("items"))
        .and_then(KvValue::object)
        .expect("merged items");
    assert_eq!(items.len(), 2);
    assert_eq!(items.get("1").and_then(KvValue::text), Some("first"));
    assert_eq!(items.get("2").and_then(KvValue::text), Some("second"));
}

#[test]
fn reads_the_item_schema_through_prefabs() {
    let parsed = parse_key_values(
        r#""items_game" {
            "prefabs" {
                "rifle" { "visuals" { "weapon_type" "Rifle" } }
                "weapon_ak47_prefab" {
                    "prefab" "rifle"
                    "model_player" "weapons/models/ak47/weapon_rif_ak47.vmdl"
                    "visuals" { "player_animation_extension" "ak" }
                }
            }
            "items" {
                "7" { "name" "weapon_ak47" "prefab" "weapon_ak47_prefab" }
                "default" { "name" "ignored" }
            }
            "paint_kits" {
                "0" { "name" "default" "wear_remap_min" "0.06" "wear_remap_max" "0.8" }
                "180" { "name" "cu_fireserpent" "use_legacy_model" "1" "wear_remap_max" "0.76" }
            }
            "paint_kits" {
                "1171" { "name" "cu_inheritance" "composite_material_path" "a/b.vcompmat" }
            }
        }"#,
    )
    .expect("parse");
    let schema = item_schema(&parsed).expect("schema");
    assert_eq!(
        schema.items.get(&7),
        Some(&SchemaItem {
            name: "weapon_ak47".to_owned(),
            model_player: Some("weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned()),
            animation_extension: Some("ak".to_owned()),
        })
    );
    assert_eq!(schema.items.len(), 1);
    let serpent = &schema.paint_kits[&180];
    assert!(serpent.use_legacy_model);
    assert_eq!(
        (serpent.wear_remap_min, serpent.wear_remap_max),
        (0.06, 0.76)
    );
    let inheritance = &schema.paint_kits[&1171];
    assert!(!inheritance.use_legacy_model);
    assert_eq!(
        inheritance.composite_material_path.as_deref(),
        Some("a/b.vcompmat")
    );
    assert_eq!(inheritance.wear_remap_max, 0.8);
}

#[test]
fn parser_rejects_maliciously_deep_objects() {
    let mut input = String::new();
    for index in 0..=MAXIMUM_CATALOG_DEPTH {
        write!(input, "\"level-{index}\" {{ ").expect("write fixture");
    }
    input.push_str("\"value\" \"leaf\" ");
    for _ in 0..=MAXIMUM_CATALOG_DEPTH {
        input.push_str("} ");
    }

    let error = parse_key_values(&input).expect_err("deep nesting must be rejected");
    assert!(error.to_string().contains("nesting limit"));
}

#[test]
fn cosmetic_catalog_inherits_paint_kit_zero_wear_bounds_like_item_schema() {
    let parsed = parse_key_values(
        r#""items_game" {
            "prefabs" {}
            "items" {
                "7" {
                    "name" "weapon_ak47"
                    "model_player" "weapons/models/ak47/weapon_rif_ak47.vmdl"
                }
            }
            "paint_kits" {
                "0" {
                    "name" "default"
                    "wear_remap_min" "0.06"
                    "wear_remap_max" "0.8"
                }
                "180" {
                    "name" "cu_fireserpent_ak47_bravo"
                    "wear_remap_max" "0.76"
                }
            }
        }"#,
    )
    .expect("parse");
    let schema = item_schema(&parsed).expect("schema");
    let kits = parsed
        .child("items_game")
        .and_then(|root| root.child("paint_kits"))
        .and_then(KvValue::object)
        .expect("paint_kits");
    let default_wear = catalog::paint_kit_default_wear(kits);
    assert_eq!(default_wear.min, 0.06);
    assert_eq!(default_wear.max, 0.8);
    assert_eq!(schema.paint_kits[&180].wear_remap_min, default_wear.min);
}
