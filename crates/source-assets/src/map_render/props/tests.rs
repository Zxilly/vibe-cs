//! Entity placement fixtures and opt-in checks against shipped CS2 maps.
use std::collections::{BTreeMap, HashMap};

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

mod brushes;
mod installed;
mod placement;
mod fade;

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
