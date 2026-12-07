//! Synthetic brush model tests for collision-only entity classes.
use std::collections::{BTreeMap, HashMap};

use super::*;
use crate::test_support::{TestEntry, TestLocation, write_vpk};

// A small uncompressed KV3 block. The values here fit in the four-byte lane.
fn brush_metadata(words: &[u32], strings: &[u8], types: &[u8]) -> Vec<u8> {
    let word_count = u32::try_from(words.len()).unwrap();
    let table_len = u32::try_from(strings.len() + types.len()).unwrap();
    let buffer_len = word_count.next_multiple_of(2) * 4 + table_len + 4;
    let header = [
        0x4b56_3303,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        word_count,
        0,
        table_len,
        0,
        buffer_len,
        0,
        0,
        0,
    ];
    let mut bytes = header
        .into_iter()
        .chain(words.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    bytes.extend(strings);
    bytes.extend(types);
    bytes.extend(0xffee_dd00_u32.to_le_bytes());
    bytes
}

fn brush_model(blocks: &[([u8; 4], &[u8])]) -> Vec<u8> {
    let header_len = 16 + 12 * blocks.len();
    let len = header_len + blocks.iter().map(|(_, data)| data.len()).sum::<usize>();
    let word = |value| u32::try_from(value).unwrap().to_le_bytes();
    let mut bytes = word(len).to_vec();
    bytes.extend([12, 0, 1, 0]);
    bytes.extend(word(8));
    bytes.extend(word(blocks.len()));
    let mut offset = header_len;
    for (kind, data) in blocks {
        bytes.extend(kind);
        bytes.extend(word(offset - bytes.len()));
        bytes.extend(word(data.len()));
        offset += data.len();
    }
    for (_, data) in blocks {
        bytes.extend(*data);
    }
    bytes
}

#[test]
fn physics_only_button_and_train_are_undrawn_entities() {
    // Both shipped brushes have normal render settings, DATA with an empty
    // m_refMeshes, and CTRL pointing to PHYS at index zero. Each PHYS has one
    // hull and RED2 records zero render triangles. Reproduce their render-facing
    // model layout here; the installed-map test checks the native hulls.
    let data = brush_metadata(&[1, 1, 0, 0], b"m_refMeshes\0", &[9, 8]);
    let control = brush_metadata(
        &[2, 1, 0, 1, 1],
        b"embedded_physics\0phys_data_block\0",
        &[9, 9, 15],
    );
    let compiled = brush_model(&[(*b"PHYS", &[1]), (*b"CTRL", &control), (*b"DATA", &data)]);
    // The same physics declaration can coexist with an external render mesh.
    let external_mesh = brush_metadata(
        &[2, 1, 0, 1, 1],
        b"m_refMeshes\0models/train.vmesh\0",
        &[9, 8, 6],
    );
    let external_model = brush_model(&[
        (*b"PHYS", &[1]),
        (*b"CTRL", &control),
        (*b"DATA", &external_mesh),
    ]);
    let paths = W06_BRUSHES.map(|brush| format!("{}_c", brush.model));
    let mut entries = paths
        .iter()
        .map(|path| TestEntry::new(path, &[], &compiled, TestLocation::Inline))
        .collect::<Vec<_>>();
    entries.push(TestEntry::new(
        "external.vmdl_c",
        &[],
        &external_model,
        TestLocation::Inline,
    ));
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("brushes_dir.vpk");
    write_vpk(&path, &entries);
    let package = VpkArchive::open(path).unwrap();
    let mut values = W06_BRUSHES
        .map(|brush| {
            prop(
                brush.class,
                &[
                    ("model", string(brush.model)),
                    ("targetname", string(brush.target)),
                    ("hammeruniqueid", string(brush.hammer_id)),
                    ("rendermode", string("kRenderNormal")),
                    ("renderamt", int(255)),
                ],
            )
        })
        .to_vec();
    values.push(prop(
        "func_tracktrain",
        &[("model", string("external.vmdl"))],
    ));
    let entities = values
        .iter()
        .map(|value| Entity::new(value.object().unwrap()))
        .collect::<Vec<_>>();
    let mut assembler = Assembler {
        source: &mut Packages(&[&package]),
        models: HashMap::default(),
        materials: HashMap::default(),
        batches: BTreeMap::default(),
        triangles: 0,
        lightmapped: false,
        sky: false,
        report: MapRenderReport::default(),
    };
    assembler.entities(&entities).unwrap();
    assert!(assembler.batches.is_empty());
    let report = assembler.report;
    assert_eq!(
        report.skipped_models,
        BTreeMap::from([(
            "external.vmdl".to_owned(),
            SkippedModel {
                reason: ModelSkip::NoEmbeddedMeshes,
                placements: 1
            }
        )])
    );
    assert_eq!(
        report.undrawn_entity_classes,
        BTreeMap::from([
            ("func_button".to_owned(), 1),
            ("func_tracktrain".to_owned(), 1)
        ])
    );
    assert_eq!(report.hidden_entities, 0);
}
