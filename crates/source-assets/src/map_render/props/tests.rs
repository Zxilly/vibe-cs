//! Entities built in code: no game bytes are involved.
use std::collections::BTreeMap;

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
use crate::Kv3Value;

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
        models: Default::default(),
        materials: Default::default(),
        batches: Default::default(),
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
