//! Water over synthetic floors: no game bytes are involved.
use super::super::tests::{
    Assets, draw_call, layered_material, model, node, scene_object, surface,
};

#[test]
fn measures_waters_far_apart_over_a_floor_that_spans_them_all() {
    // Walking every cell between them would not end.
    let far = 1.0e9;
    let placed = |scale: f32, x: f32, z: f32| {
        [
            [scale, 0.0, 0.0, x],
            [0.0, scale, 0.0, x],
            [0.0, 0.0, 1.0, z],
        ]
    };
    let mut assets = Assets::new(node(
        vec![
            scene_object("water.vmdl", placed(100.0, 0.0, 10.0)),
            scene_object("water.vmdl", placed(1000.0, far, 10.0)),
            scene_object("floor.vmdl", placed(3.0 * far, -1.0, 0.0)),
        ],
        Vec::new(),
    ));
    assets.data.insert(
        "water.vmat".to_owned(),
        layered_material(
            "csgo_water_fancy.vfx",
            &[("g_tWavesNormalHeight", "waves.vtex")],
            &[],
            &[],
        ),
    );
    assets.data.insert("a.vmat".to_owned(), surface());
    for (name, material) in [("water.vmdl", "water.vmat"), ("floor.vmdl", "a.vmat")] {
        assets
            .models
            .insert(name.to_owned(), model(vec![draw_call(material)]));
    }
    let render = assets.assemble();
    let water = render
        .batches
        .iter()
        .find_map(|batch| batch.surface.water.as_ref())
        .expect("water batch");
    assert!(
        (water.params.depth - 10.0).abs() < 1e-3,
        "{}",
        water.params.depth
    );
}

#[test]
fn raises_water_and_measures_its_depth_over_the_solid_floor() {
    // The fixture triangle, a hundred times as large, at height `z`.
    let at = |z: f32| {
        [
            [100.0, 0.0, 0.0, 0.0],
            [0.0, 100.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, z],
        ]
    };
    let mut assets = Assets::new(node(
        vec![
            scene_object("water.vmdl", at(10.0)),
            scene_object("floor.vmdl", at(-30.0)),
            scene_object("floor.vmdl", at(0.0)),
            // A solid sheet level with the water mesh, below the raised water.
            scene_object("floor.vmdl", at(10.0)),
            scene_object("decal.vmdl", at(5.0)),
        ],
        Vec::new(),
    ));
    assets.data.insert(
        "water.vmat".to_owned(),
        layered_material(
            "csgo_water_fancy.vfx",
            &[("g_tWavesNormalHeight", "waves.vtex")],
            &[],
            &[("g_flWaterPlaneOffset", 2.0)],
        ),
    );
    // Something lying in the water is not its bed.
    assets.data.insert(
        "decal.vmat".to_owned(),
        layered_material(
            "csgo_complex.vfx",
            &[("g_tColor", "a.vtex")],
            &[("F_TRANSLUCENT", 1)],
            &[],
        ),
    );
    for (name, material) in [
        ("water.vmdl", "water.vmat"),
        ("floor.vmdl", "a.vmat"),
        ("decal.vmdl", "decal.vmat"),
    ] {
        assets
            .models
            .insert(name.to_owned(), model(vec![draw_call(material)]));
    }
    let render = assets.assemble();
    let water = render
        .batches
        .iter()
        .find(|batch| batch.material == "water.vmat")
        .expect("water batch");
    assert!(water.positions.iter().all(|p| (p[2] - 12.0).abs() < 1e-4));
    // From the mesh at 10 to the floor at 0, not to the one at -30.
    let depth = water.surface.water.as_ref().expect("water").params.depth;
    assert!((depth - 10.0).abs() < 1e-3, "{depth}");
    // Water is unpainted unless its mesh says otherwise.
    assert_eq!(water.paint, [[0, 0, 0, 255]; 3]);

    // With nothing below, a stated depth stands in.
    assets.data.insert(
        "a.vmat".to_owned(),
        layered_material("sky.vfx", &[], &[], &[]),
    );
    let render = assets.assemble();
    let water = render
        .batches
        .iter()
        .find_map(|batch| batch.surface.water.as_ref())
        .expect("water batch");
    assert!((water.params.depth - 200.0).abs() < f32::EPSILON);
}
