//! Entity placement fixtures and opt-in checks against shipped CS2 maps.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    super::{
        MapRender, SkippedModel,
        pose::tests::{QUARTER_TURN, skeleton},
        tests::{
            Assets, CORNERS, draw_call, floats, int, list, model, near, node, object, string, with,
        },
    },
    *,
};
use crate::{
    Kv3Value,
    test_support::{TestEntry, TestLocation, write_vpk},
};

struct BrushFixture {
    map: &'static str,
    class: &'static str,
    target: &'static str,
    hammer_id: &'static str,
    model: &'static str,
}

const W06_BRUSHES: [BrushFixture; 2] = [
    BrushFixture {
        map: "de_nuke",
        class: "func_button",
        target: "[PR#]button_1",
        hammer_id: "2:61814:42347",
        model: "maps/de_nuke/entities/button_1_2_61814_42347.vmdl",
    },
    BrushFixture {
        map: "de_overpass",
        class: "func_tracktrain",
        target: "[PR#]subway.mover01",
        hammer_id: "2:62088:31180",
        model: "maps/de_overpass/entities/subway_mover01_2_62088_31180.vmdl",
    },
];

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn audits_active_duty_entity_meshes_and_v13_scenes() {
    use crate::{Cs2AssetStore, MAP_SCENE_MAX_BYTES, build_map_scene, validate_map_scene};

    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    for map in [
        "de_mirage",
        "de_nuke",
        "de_inferno",
        "de_anubis",
        "de_ancient",
        "de_dust2",
        "de_overpass",
        "de_train",
    ] {
        let sources = store.map_scene_sources(map).unwrap();
        let packages = sources
            .packages
            .iter()
            .map(|path| VpkArchive::open(path).unwrap())
            .collect::<Vec<_>>();
        let search = packages.iter().collect::<Vec<_>>();
        let mut source = Packages(&search);
        for package in &packages {
            assert!(
                !package
                    .entries()
                    .any(|entry| entry.path().ends_with(".vmesh_c")),
                "{} contains standalone meshes",
                package.directory_path().display()
            );
        }
        let models = audit_entity_mesh_references(&mut source, &packages[0]);
        let scene = build_map_scene(&sources).unwrap_or_else(|error| panic!("{map}: {error}"));
        if let Some(brush) = W06_BRUSHES.iter().find(|brush| brush.map == map) {
            check_installed_brush(&mut source, brush);
            assert_eq!(
                scene.report.world.undrawn_entity_classes.get(brush.class),
                Some(&1),
                "{}",
                brush.model
            );
        }
        for report in [&scene.report.world, &scene.report.dynamic_prop_models]
            .into_iter()
            .chain(scene.report.sky.as_ref())
        {
            assert!(
                report.skipped_models.is_empty(),
                "{map}: {:?}",
                report.skipped_models
            );
            for (material, skip) in &report.skipped_materials {
                assert!(!skip.reason.is_missing(), "{map}: {material} {skip:?}");
            }
        }
        assert!(
            scene.report.unread_layer_textures.is_empty(),
            "{map}: {:?}",
            scene.report.unread_layer_textures
        );
        assert!(
            scene.report.unread_tint_masks.is_empty(),
            "{map}: {:?}",
            scene.report.unread_tint_masks
        );
        assert!(scene.bytes.len() < MAP_SCENE_MAX_BYTES, "{map}");
        assert_eq!(&scene.bytes[..8], b"VMSC\r\0\0\0", "{map}");
        validate_map_scene(&scene.bytes).unwrap_or_else(|error| panic!("{map}: {error}"));
        let crc = u32::from_le_bytes(scene.bytes[12..16].try_into().unwrap());
        println!(
            "{map}: {models} entity models inspected, {} triangles, {} bytes, VMSC v13 CRC {crc:08x}",
            scene.report.triangles,
            scene.bytes.len()
        );
    }
}

fn audit_entity_mesh_references(source: &mut Packages<'_>, map: &VpkArchive) -> usize {
    let mut names = BTreeSet::new();
    for entry in map
        .entries()
        .filter(|entry| entry.path().ends_with(".vents_c"))
    {
        let lump = source
            .data(entry.path().strip_suffix("_c").unwrap())
            .unwrap()
            .unwrap();
        for item in items(&lump, "m_entityKeyValues").unwrap() {
            let values = item
                .field("keyValues3Data")
                .unwrap()
                .field("values")
                .unwrap();
            let name = Entity::new(values.object().unwrap()).path("model");
            if std::path::Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("vmdl"))
            {
                names.insert(name);
            }
        }
    }
    assert!(!names.is_empty(), "{}", map.directory_path().display());
    for name in &names {
        let bytes = source
            .compiled(name)
            .unwrap()
            .unwrap_or_else(|| panic!("missing entity model {name}"));
        let resource = Resource::parse(&bytes).unwrap();
        let data = decode_kv3(resource.required(*b"DATA").unwrap().data).unwrap();
        assert!(
            items(&data, "m_refMeshes")
                .unwrap()
                .iter()
                .all(|reference| reference
                    .string()
                    .map_or(matches!(reference, Kv3Value::Null), str::is_empty)),
            "{name}: m_refMeshes {:?}",
            data.get("m_refMeshes")
        );
        for kind in [*b"RERL", *b"REDI", *b"EXTL"] {
            assert!(
                !resource
                    .matching(kind)
                    .any(|block| block.data.windows(6).any(|window| window == b".vmesh")),
                "{name}: external mesh in {kind:?}"
            );
        }
        if let Some(block) = resource.unique(*b"RED2").unwrap() {
            let edit_info =
                decode_kv3(block.data).unwrap_or_else(|error| panic!("{name} RED2: {error}"));
            assert!(!has_mesh_path(&edit_info), "{name}: external mesh in RED2");
        }
    }
    names.len()
}

fn has_mesh_path(value: &Kv3Value) -> bool {
    match value {
        Kv3Value::String(path) => std::path::Path::new(path)
            .extension()
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("vmesh") || extension.eq_ignore_ascii_case("vmesh_c")
            }),
        Kv3Value::Object(fields) => fields.values().any(has_mesh_path),
        Kv3Value::Array(values) => values.iter().any(has_mesh_path),
        _ => false,
    }
}

fn check_installed_brush(source: &mut Packages<'_>, brush: &BrushFixture) {
    let world = source
        .data(&format!("maps/{}/world.vwrld", brush.map))
        .unwrap()
        .unwrap();
    let entities = entities::read(source, &world, &mut MapRenderReport::default()).unwrap();
    let matches = entities
        .iter()
        .filter(|entity| entity.path("model") == brush.model)
        .collect::<Vec<_>>();
    let [entity] = matches.as_slice() else {
        panic!("{}: expected one world entity", brush.model)
    };
    assert_eq!(entity.class(), brush.class);
    assert_eq!(entity.text("targetname"), brush.target);
    assert_eq!(entity.text("hammeruniqueid"), brush.hammer_id);
    assert!(!hidden(entity));

    let bytes = source.compiled(brush.model).unwrap().unwrap();
    let resource = Resource::parse(&bytes).unwrap();
    let physics = decode_kv3(resource.required(*b"PHYS").unwrap().data).unwrap();
    let parts = items(&physics, "m_parts").unwrap();
    assert_eq!(parts.len(), 1);
    let hulls = items(parts[0].field("m_rnShape").unwrap(), "m_hulls").unwrap();
    assert_eq!(hulls.len(), 1);
    let edit_info = decode_kv3(resource.required(*b"RED2").unwrap().data).unwrap();
    let counts = edit_info.field("m_SearchableUserData").unwrap();
    assert_eq!(
        counts
            .field("model_total_triangle_count")
            .unwrap()
            .unsigned()
            .unwrap(),
        0
    );
    assert_eq!(
        counts
            .field("model_total_vertex_count")
            .unwrap()
            .unsigned()
            .unwrap(),
        0
    );
    assert!(collision_only_brush(source, brush.model).unwrap());
    println!(
        "{} {} (Hammer {}) {}: one collision hull, zero render triangles",
        brush.class, brush.target, brush.hammer_id, brush.model
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and VIBE_SCENE_OUT"]
fn inventories_installed_dynamic_entities() {
    use crate::{Cs2AssetStore, VpkArchive};
    use serde_json::json;
    use std::{fs, path::PathBuf};

    let root = PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").unwrap());
    let out = PathBuf::from(std::env::var_os("VIBE_SCENE_OUT").unwrap());
    let store = Cs2AssetStore::open(root).unwrap();
    fs::create_dir_all(&out).unwrap();
    for map in std::env::var("VIBE_CS2_MAPS").unwrap().split(',') {
        let paths = store.map_scene_sources(map).unwrap().packages;
        let opened = paths
            .iter()
            .map(|path| VpkArchive::open(path).unwrap())
            .collect::<Vec<_>>();
        let packages = opened.iter().collect::<Vec<_>>();
        let vpk = packages[0];
        let mut source = Packages(&packages);
        let mut records = Vec::new();
        let mut lumps = BTreeMap::new();
        for entry in vpk
            .entries()
            .filter(|entry| entry.path().ends_with(".vents_c"))
        {
            let name = entry.path().strip_suffix("_c").unwrap();
            let lump = source.data(name).unwrap().unwrap();
            let items = super::super::items(&lump, "m_entityKeyValues").unwrap();
            let entities = items
                .iter()
                .map(|item| {
                    let values = item
                        .field("keyValues3Data")
                        .unwrap()
                        .field("values")
                        .unwrap();
                    Entity::new(values.object().unwrap())
                })
                .collect::<Vec<_>>();
            lumps.insert(name, entities.len());
            let kinds = prop_kinds(&mut source, &entities).unwrap();
            for (index, (entity, kind)) in entities.iter().zip(kinds).enumerate() {
                let Some(kind) = kind else { continue };
                let connections = super::super::items(&items[index], "m_connections").unwrap();
                records.push(json!({
                    "lump": name,
                    "index": index,
                    "kind": kind,
                    "classname": entity.class(),
                    "targetname": entity.has("targetname").then(|| entity.text("targetname")),
                    "origin": entity.vector::<3>("origin"),
                    "angles": entity.vector::<3>("angles"),
                    "model": entity.has("model").then(|| entity.text("model")),
                    "health": entity.number("health"),
                    "spawnflags": entity.number("spawnflags"),
                    "distance": entity.number("distance"),
                    "hammerUniqueId": entity_name(entity, "hammeruniqueid"),
                    "connections": connections.iter().map(|output| json!({
                        "output": super::super::text(output, "m_outputName").unwrap(),
                        "input": super::super::text(output, "m_inputName").unwrap(),
                        "targetname": super::super::text(output, "m_targetName").unwrap(),
                    })).collect::<Vec<_>>(),
                }));
            }
        }
        assert!(!lumps.is_empty(), "{map}: no entities");
        let inventory =
            json!({ "package": vpk.directory_path(), "lumps": lumps, "props": records });
        fs::write(
            out.join(format!("{map}.entities.json")),
            serde_json::to_vec_pretty(&inventory).unwrap(),
        )
        .unwrap();
        println!("{map}: {} addressable props", records.len());
    }
}

/// Key values of an entity that shows `m.vmdl` at the origin.
fn prop(class: &str, extra: &[(&str, Kv3Value)]) -> Kv3Value {
    let mut values = BTreeMap::from([
        ("classname".to_owned(), string(class)),
        ("model".to_owned(), string("m.vmdl")),
    ]);
    for (key, value) in extra {
        values.insert((*key).to_owned(), value.clone());
    }
    Kv3Value::Object(values)
}

/// A world of nothing but these entities, with a one triangle `m.vmdl`.
fn assets(entities: Vec<Kv3Value>) -> Assets {
    let mut assets = Assets::new(node(Vec::new(), Vec::new()));
    assets
        .models
        .insert("m.vmdl".to_owned(), model(vec![draw_call("a.vmat")]));
    assets.place_entities("de_test", entities);
    assets
}

fn assemble(entities: Vec<Kv3Value>) -> MapRender {
    assets(entities).assemble()
}

fn extract_props(
    assets: &mut Assets,
    values: &[Kv3Value],
) -> (Vec<DynamicProp<Vec<MapRenderBatch>>>, MapRenderReport) {
    let entities = values
        .iter()
        .map(|value| Entity::new(value.object().unwrap()))
        .collect::<Vec<_>>();
    let kinds = prop_kinds(assets, &entities).unwrap();
    let mut report = MapRenderReport::default();
    let probes = Probes::load(assets, &entities, None, &mut report.lighting).unwrap();
    let mut assembler = Assembler {
        source: assets,
        models: HashMap::default(),
        materials: HashMap::default(),
        batches: BTreeMap::default(),
        triangles: 0,
        lightmapped: false,
        sky: false,
        report,
    };
    let props = assembler.dynamic_props(&entities, kinds, &probes).unwrap();
    (props, assembler.report)
}

#[test]
fn separates_entities_with_a_shared_material_and_keeps_their_spawn_pose() {
    let values = vec![
        prop("prop_static", &[]),
        prop("func_breakable_surf", &[("origin", string("60 40 20"))]),
        prop(
            "prop_door_rotating",
            &[
                ("origin", string("10 20 30")),
                ("angles", floats([0.0, 90.0, 0.0])),
                ("scales", string("2 3 1")),
                ("targetname", string("test_door")),
                ("health", int(50)),
                ("spawnflags", int(8192)),
                ("distance", int(89)),
            ],
        ),
        prop("prop_dynamic", &[("startdisabled", int(1))]),
    ];
    let mut assets = assets(values.clone());
    assets.data.insert(
        "m.vmdl".to_owned(),
        object([(
            "m_modelInfo",
            object([(
                "m_keyValueText",
                string("{\n\tprop_data = {}\n\tbreak_list = [ {} ]\n}"),
            )]),
        )]),
    );
    let render = assets.assemble();
    near(&render.batches[0].positions, CORNERS);
    assert_eq!(render.batches.len(), 1);

    let (props, _) = extract_props(&mut assets, &values);
    let [glass, door, hidden] = props.as_slice() else {
        panic!("expected one record for each dynamic entity");
    };
    assert_eq!(glass.identity.kind, DynamicPropKind::Breakable);
    assert_eq!(door.identity.entity_index, 2);
    assert_eq!(door.identity.kind, DynamicPropKind::RotatingDoor);
    assert_eq!(door.identity.name.as_deref(), Some("test_door"));
    assert_eq!(door.identity.health, Some(50.0));
    assert_eq!(door.identity.spawnflags, Some(8192));
    assert_eq!(door.identity.distance, Some(89.0));
    assert_eq!(door.geometry[0].material, glass.geometry[0].material);
    near(
        &door.geometry[0].positions,
        [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, 0.0]],
    );
    let spawn = Transform([
        [0.0, -1.0, 0.0, 10.0],
        [1.0, 0.0, 0.0, 20.0],
        [0.0, 0.0, 1.0, 30.0],
    ]);
    let world = door.geometry[0]
        .positions
        .iter()
        .map(|&p| spawn.apply(p))
        .collect::<Vec<_>>();
    near(
        &world,
        [[10.0, 20.0, 30.0], [10.0, 22.0, 30.0], [7.0, 20.0, 30.0]],
    );
    assert!(matches!(&door.geometry[0].light, BatchLight::Vertex(light) if light.len() == 3));
    assert!(!hidden.identity.initially_visible);
    assert_eq!(hidden.geometry.len(), 1);
}

/// The packed rotation is only as exact as its fourteen bits.
fn posed_near(actual: &[[f32; 3]], expected: [[f32; 3]; 3]) {
    for (actual, expected) in actual.iter().zip(expected) {
        for axis in 0..3 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 1e-2,
                "{actual:?} {expected:?}"
            );
        }
    }
}

#[test]
fn places_props_by_scale_rotation_and_origin_with_their_tint() {
    let render = assemble(vec![prop(
        "prop_dynamic",
        &[
            // As text, as some lumps hold every value.
            ("origin", string("10 20 30")),
            ("angles", floats([0.0, 90.0, 0.0])),
            ("scales", string("2 3 1")),
            ("rendercolor", list([255, 128, 0].map(int))),
            ("renderamt", int(51)),
        ],
    )]);
    let [batch] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    // A quarter turn to the left after scaling: +X goes to +Y.
    near(
        &batch.positions,
        [[10.0, 20.0, 30.0], [10.0, 22.0, 30.0], [7.0, 20.0, 30.0]],
    );
    assert_eq!(batch.tints, [[255, 128, 0, 51]; 3]);
    assert!(!batch.overlay);
    // Lit like any other geometry without a lightmap.
    assert!(matches!(&batch.light, crate::BatchLight::Vertex(light) if light.len() == 3));
    assert_eq!(render.report.entity_models, 1);
}

#[test]
fn turns_pitch_down_roll_left_and_yaw_left_in_that_order_of_rows() {
    let axis = |angles: [f32; 3], point: [f32; 3]| {
        let mut values = BTreeMap::new();
        values.insert("angles".to_owned(), floats(angles));
        placed(&Entity::new(&values)).unwrap().apply(point)
    };
    let close = |actual: [f32; 3], expected: [f32; 3]| {
        for (a, b) in actual.iter().zip(expected) {
            assert!((a - b).abs() < 1e-5, "{actual:?} {expected:?}");
        }
    };
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    // Positive pitch looks down, yaw turns about Z, roll about X.
    close(axis([90.0, 0.0, 0.0], x), [0.0, 0.0, -1.0]);
    close(axis([90.0, 0.0, 0.0], z), x);
    close(axis([0.0, 90.0, 0.0], x), y);
    close(axis([0.0, 90.0, 0.0], y), [-1.0, 0.0, 0.0]);
    close(axis([0.0, 0.0, 90.0], y), z);
    close(axis([0.0, 0.0, 90.0], z), [0.0, -1.0, 0.0]);
    // Roll first, then pitch, then yaw.
    close(axis([90.0, 90.0, 90.0], y), [0.0, 1.0, 0.0]);
    close(axis([90.0, 90.0, 0.0], x), [0.0, 0.0, -1.0]);
}

#[test]
fn draws_only_what_shows_at_the_start_of_a_round() {
    let render = assemble(vec![
        prop("prop_physics_multiplayer", &[]),
        prop("func_brush", &[("rendermode", string("kRenderNormal"))]),
        prop("func_brush", &[("startdisabled", Kv3Value::Bool(true))]),
        prop("prop_dynamic", &[("StartDisabled", string("1"))]),
        prop("func_physbox", &[("rendermode", string("kRenderNone"))]),
        prop("func_physbox", &[("rendermode", int(10))]),
        prop("func_brush", &[("renderamt", string("0"))]),
        prop("trigger_multiple", &[]),
        prop("trigger_multiple", &[]),
        prop("weapon_thing", &[]),
        prop("prop_static", &[("model", string("gone.vmdl"))]),
        prop("prop_static", &[("model", string(""))]),
        prop("prop_static", &[("scales", floats([1.0, 0.0, 1.0]))]),
    ]);
    let report = &render.report;
    assert_eq!(report.entity_models, 2);
    assert_eq!(report.hidden_entities, 5);
    assert_eq!(report.degenerate_placements, 1);
    assert_eq!(
        report.undrawn_entity_classes,
        BTreeMap::from([
            ("trigger_multiple".to_owned(), 2),
            ("weapon_thing".to_owned(), 1),
        ])
    );
    assert_eq!(
        report.skipped_models,
        BTreeMap::from([(
            "gone.vmdl".to_owned(),
            SkippedModel {
                reason: ModelSkip::NotInstalled,
                placements: 1,
            }
        )])
    );
}

#[test]
fn counts_an_unreadable_model_instead_of_losing_the_map() {
    let mut assets = assets(vec![prop("prop_static", &[]), prop("prop_static", &[])]);
    // A draw call that reaches outside its buffers.
    let call = with(draw_call("a.vmat"), "m_nBaseVertex", int(9));
    assets.models.insert("m.vmdl".to_owned(), model(vec![call]));
    let render = assets.assemble();
    assert!(render.batches.is_empty());
    assert_eq!(
        render.report.skipped_models["m.vmdl"],
        SkippedModel {
            reason: ModelSkip::Unreadable,
            placements: 2,
        }
    );
}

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

#[test]
fn counts_an_entity_that_cannot_be_placed_instead_of_losing_the_map() {
    let render = assemble(vec![
        prop("prop_static", &[("origin", string("1e39 0 0"))]),
        prop("prop_static", &[("scales", string("1 x 1"))]),
        prop(
            "prop_static",
            &[("angles", floats([0.0, f32::INFINITY, 0.0]))],
        ),
        prop("prop_static", &[]),
    ]);
    assert_eq!(
        (
            render.report.entity_models,
            render.report.unreadable_entities
        ),
        (1, 3)
    );
    let [batch] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    assert_eq!(batch.positions.len(), 3);
}

#[test]
fn picks_materials_by_skin_and_leaves_out_mesh_groups_hidden_by_default() {
    let mut assets = assets(vec![
        prop("prop_static", &[("skin", string("red"))]),
        prop("prop_static", &[("skin", int(1))]),
    ]);
    let mut skinned = model(vec![draw_call("a.vmat")]);
    let group = |name: &str, material: &str| {
        object([
            ("m_name", string(name)),
            ("m_materials", list([string(material)])),
        ])
    };
    skinned.data = with(
        skinned.data.clone(),
        "m_materialGroups",
        list([
            group("default", "a.vmat"),
            group("red", "b.vmat"),
            group("1", "c.vmat"),
        ]),
    );
    assets.models.insert("m.vmdl".to_owned(), skinned.clone());
    let render = assets.assemble();
    let materials = render
        .batches
        .iter()
        .map(|batch| batch.material.as_str())
        .collect::<Vec<_>>();
    assert_eq!(materials, ["b.vmat", "c.vmat"]);

    for (mask, shown) in [(2, 0), (5, 2)] {
        let data = with(
            skinned.data.clone(),
            "m_refMeshGroupMasks",
            list([int(mask)]),
        );
        skinned.data = with(data, "m_nDefaultMeshGroupMask", int(1));
        assets.models.insert("m.vmdl".to_owned(), skinned.clone());
        assert_eq!(assets.assemble().batches.len(), shown, "{mask}");
    }
}

#[test]
fn poses_skinned_meshes_by_the_spawn_animation() {
    // One bone at the origin that the animation turns a quarter to the left.
    let animation = |name: &'static str| {
        (
            skeleton(&[(-1, [0.0; 3])]),
            name,
            vec![(
                "CCompressedStaticQuaternion",
                "Angle",
                vec![0],
                QUARTER_TURN.to_vec(),
            )],
        )
    };
    let turned = [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
    for (animated, keys, expected, posed) in [
        // Without a named animation the reference pose applies.
        ("ref", Vec::new(), turned, 1),
        ("open", vec![("defaultanim", string("open"))], turned, 1),
        // A name the model lacks falls back to the reference pose.
        ("ref", vec![("startinganim", string("gone"))], turned, 1),
        // Neither exists: the mesh keeps its stored shape.
        ("idle", Vec::new(), CORNERS, 0),
    ] {
        let values = vec![prop("prop_door_rotating", &keys)];
        let mut assets = assets(values.clone());
        assets.rigs.insert("m.vmdl".to_owned(), animation(animated));
        let (props, report) = extract_props(&mut assets, &values);
        posed_near(&props[0].geometry[0].positions, expected);
        assert_eq!(report.posed_entities, posed, "{animated}");
        assert_eq!(report.unposed_entities, 0);
    }

    // The pose comes before the entity's own placement.
    let mut placed_and_posed = assets(vec![prop(
        "prop_dynamic",
        &[
            ("origin", floats([5.0, 0.0, 0.0])),
            ("angles", floats([0.0, 90.0, 0.0])),
        ],
    )]);
    placed_and_posed
        .rigs
        .insert("m.vmdl".to_owned(), animation("ref"));
    posed_near(
        &placed_and_posed.assemble().batches[0].positions,
        [[5.0, 0.0, 0.0], [4.0, 0.0, 0.0], [5.0, -1.0, 0.0]],
    );

    let mut unreadable = assets(vec![prop("prop_dynamic", &[])]);
    let mut broken = animation("ref");
    broken.2[0].3.truncate(2);
    unreadable.rigs.insert("m.vmdl".to_owned(), broken);
    let render = unreadable.assemble();
    near(&render.batches[0].positions, CORNERS);
    assert_eq!(render.report.unposed_entities, 1);
}
