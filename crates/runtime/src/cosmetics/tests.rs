use std::collections::BTreeMap;

use chrono::Utc;

use super::*;

fn source_record(file_name: &str) -> DemoRecord {
    let now = Utc::now();
    DemoRecord {
        id: Uuid::new_v4(),
        path: format!("C:/matches/{file_name}"),
        file_name: file_name.to_owned(),
        display_name: "决赛".to_owned(),
        source: "local".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some("de_mirage".to_owned()),
        match_date: None,
        duration_seconds: Some(1200.0),
        total_rounds: Some(24),
        team_a_name: None,
        team_b_name: None,
        team_a_score: Some(13),
        team_b_score: Some(11),
        player_names: Vec::new(),
        remark: String::new(),
        content_sha256: None,
        file_size: 100,
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn managed_output_is_new_and_stays_in_the_cosmetics_directory() {
    let directory = PathBuf::from("C:/vibe-cs-data/cosmetics");
    let path = managed_output_path(&directory, &source_record("../../bad name.dem"));
    assert_eq!(path.parent(), Some(directory.as_path()));
    assert_eq!(
        path.extension().and_then(|value| value.to_str()),
        Some("dem")
    );
    assert!(
        path.file_name()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.contains("cosmetics"))
    );
}

#[test]
fn rewritten_record_keeps_match_metadata_but_gets_a_new_identity() {
    let source = source_record("match.dem");
    let output = PathBuf::from("C:/vibe-cs-data/cosmetics/match-new.dem");
    let rewritten =
        record_from_rewrite(&source, &output, 120, "a".repeat(64)).expect("rewritten record");
    assert_ne!(rewritten.id, source.id);
    assert_eq!(rewritten.map_name, source.map_name);
    assert_eq!(rewritten.source, "cosmetics");
    assert_eq!(rewritten.status, DemoStatus::Discovered);
    assert_eq!(rewritten.path, output.to_string_lossy());
}

#[test]
fn rewrite_limits_keep_files_within_validation_budget() {
    let limits = RewriteLimits {
        max_input_bytes: MAXIMUM_COSMETIC_DEMO_BYTES,
        max_output_bytes: MAXIMUM_COSMETIC_DEMO_BYTES,
        ..RewriteLimits::default()
    };
    assert_eq!(limits.max_input_bytes, MAXIMUM_COSMETIC_DEMO_BYTES);
    limits.validate().expect("limits");
}

#[test]
fn catalog_transport_keeps_local_names_compatibility_and_ranges() {
    let catalog = CosmeticCatalog {
        items: vec![vibe_cs_source_assets::CosmeticCatalogItem {
            item_definition_index: 7,
            internal_name: "weapon_ak47".to_owned(),
            display_name: "AK-47".to_owned(),
            category: CosmeticCatalogCategory::Weapon,
            base_image_path: None,
            paint_kit_ids: vec![600],
        }],
        paint_kits: vec![vibe_cs_source_assets::CosmeticPaintKit {
            id: 600,
            internal_name: "test_finish".to_owned(),
            display_name: "Test Finish".to_owned(),
            wear_min: 0.06,
            wear_max: 0.8,
            image_paths: BTreeMap::from([(7, "safe".to_owned())]),
        }],
    };
    let dto = catalog_dto(&catalog);
    assert_eq!(dto.items[0].category, "weapon");
    assert_eq!(dto.items[0].paint_kit_ids, vec![600]);
    assert_eq!(
        dto.paint_kits[0].compatible_item_definition_indices,
        vec![7]
    );
    assert!((dto.paint_kits[0].wear_min - 0.06).abs() < f32::EPSILON);
}
