//! Water depth measurement and projected local overlay volume tests.
use crate::Kv3Value;

use super::*;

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

#[test]
fn projects_local_overlay_volumes_onto_the_clipped_receivers() {
    let projector = object([
        ("m_pMaterial", string("dirt.vmat")),
        ("m_nRenderOrder", int(4)),
        ("m_flWidth", Kv3Value::Float(0.5)),
        ("m_flHeight", Kv3Value::Float(0.5)),
        ("m_flDepth", Kv3Value::Float(0.2)),
        ("m_vUVStart", floats([0.25, 0.125])),
        ("m_vUVEnd", floats([0.75, 0.625])),
        ("m_vTintColor", floats([1.0, 0.8, 0.6, 0.5])),
        (
            "m_transform",
            floats([1.0, 0.0, 0.0, 0.25, 0.0, 1.0, 0.0, 0.25, 0.0, 0.0, 1.0, 0.0]),
        ),
    ]);
    let mut assets = Assets::new(with(
        node(vec![scene_object("floor.vmdl", IDENTITY)], Vec::new()),
        "m_infoOverlays",
        list([projector]),
    ));
    assets
        .models
        .insert("floor.vmdl".to_owned(), model(vec![draw_call("a.vmat")]));
    assets.data.insert(
        "dirt.vmat".to_owned(),
        layered_material(
            "csgo_projected_decals.vfx",
            &[("g_tColor", "dirt.vtex")],
            &[("F_BLEND_MODE", 1)],
            &[],
        ),
    );
    let render = assets.assemble();
    let decal = render
        .batches
        .iter()
        .find(|batch| batch.overlay)
        .expect("projected polygon");
    assert_eq!(
        (decal.overlay_order, decal.surface.alpha),
        (4, crate::AlphaMode::Mod2x)
    );
    assert_eq!(render.report.projected_overlay_triangles, 2);
    assert_eq!(render.report.skipped_projected_overlays, 0);
    assert!(
        decal
            .positions
            .iter()
            .all(|p| (0.0..=0.5).contains(&p[0]) && (0.0..=0.5).contains(&p[1]))
    );
    assert!(
        decal
            .uvs
            .iter()
            .all(|uv| (0.25..=0.75).contains(&uv[0]) && (0.125..=0.625).contains(&uv[1]))
    );
    assert_eq!(decal.tints, [[255, 204, 153, 128]; 4]);
}
