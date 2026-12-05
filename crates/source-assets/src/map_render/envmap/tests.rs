//! Environment map entities built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{
    super::lighting::tests::{Source, entity, number},
    *,
};
use crate::{
    BatchLight, Kv3Value, MapRenderBatch, SurfaceMaterial,
    material::{ResolvedMaterial, resolve},
    test_support::{
        environment_maps as texture_array,
        kv3::{floats, int, list, object, string},
    },
};

fn sphere(index: i64, origin: [f32; 3], radius: f64) -> Entity {
    entity(
        "env_cubemap",
        &[
            (
                "cubemaptexture",
                string("maps/m/cubemaps/env_cubemap_array.vtex"),
            ),
            ("array_index", int(index)),
            ("origin", floats(origin)),
            ("influenceradius", number(radius)),
        ],
    )
}

fn volume(class: &str, index: i64, level: f64, extra: &[(&str, Kv3Value)]) -> Entity {
    let mut values = vec![
        (
            "cubemaptexture",
            string("maps/m/cubemaps/env_cubemap_array.vtex"),
        ),
        ("array_index", int(index)),
        ("origin", floats([0.0, 0.0, 0.0])),
        ("angles", floats([0.0, 90.0, 0.0])),
        ("box_mins", floats([-100.0, -100.0, -100.0])),
        ("box_maxs", floats([100.0, 100.0, 100.0])),
        ("indoor_outdoor_level", number(level)),
    ];
    values.extend_from_slice(extra);
    entity(class, &values)
}

#[test]
fn ranks_inner_volumes_then_small_ones_then_by_index() {
    let maps = environment_maps(&[
        sphere(4, [0.0; 3], 50.0),
        volume("env_cubemap_box", 3, 0.0, &[]),
        volume("env_combined_light_probe_volume", 2, 1.0, &[]),
        sphere(1, [0.0; 3], 100.0),
        // Not in the array, or in no usable box.
        volume(
            "env_combined_light_probe_volume",
            0,
            9.0,
            &[("customcubemaptexture", string("custom.vtex"))],
        ),
        volume(
            "env_cubemap_box",
            5,
            9.0,
            &[("box_maxs", floats([-100.0, 0.0, 0.0]))],
        ),
        entity("env_cubemap", &[("array_index", int(6))]),
    ]);
    assert_eq!(
        maps.iter().map(|map| map.layer).collect::<Vec<_>>(),
        [2, 4, 1, 3]
    );
    // A box turned a quarter about Z holds what lies along its own axes.
    let turned = &maps[0];
    assert!(turned.contains([0.0, 99.0, 0.0]) && !turned.contains([0.0, 101.0, 0.0]));
    assert_eq!(turned.rows[0].map(f32::round), [0.0, 1.0, 0.0]);
}

fn water_material(reflection: i64) -> SurfaceMaterial {
    let named = |name: &str, key: &str, value: Kv3Value| {
        list([object([("m_name", string(name)), (key, value)])])
    };
    let material = object([
        ("m_shaderName", string("csgo_water_fancy.vfx")),
        (
            "m_textureParams",
            named("g_tWavesNormalHeight", "m_pValue", string("waves.vtex")),
        ),
        (
            "m_intParams",
            named("F_REFLECTION_TYPE", "m_nValue", int(reflection)),
        ),
    ]);
    match resolve("water.vmat", Some(&material)).expect("water") {
        ResolvedMaterial::Surface(surface) => surface,
        ResolvedMaterial::Skip(reason) => panic!("skipped: {reason:?}"),
    }
}

fn water(reflection: i64, positions: Vec<[f32; 3]>) -> MapRenderBatch {
    MapRenderBatch {
        material: "water.vmat".to_owned(),
        surface: water_material(reflection),
        overlay: false,
        overlay_order: 0,
        normals: Vec::new(),
        positions,
        uvs: Vec::new(),
        tints: Vec::new(),
        uvs2: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        light: BatchLight::Vertex(Vec::new()),
        shadows: Vec::new(),
        back_light: Vec::new(),
        triangles: Vec::new(),
    }
}

fn source(texture: Vec<u8>) -> Source {
    let mut source = Source {
        data: HashMap::new(),
        files: HashMap::new(),
        offline: None,
    };
    source
        .files
        .insert("maps/m/cubemaps/env_cubemap_array.vtex".to_owned(), texture);
    source
}

fn capture(batch: &MapRenderBatch) -> Option<Capture> {
    batch.surface.water.as_ref().expect("water").capture
}

#[test]
fn gives_water_the_environment_map_that_holds_most_of_it() {
    // Uniform light of luminance one in every channel's constant band.
    let mut radiance = vec![0.0; 27 * 3];
    for channel in 0..3 {
        radiance[27 + 9 * channel] = 1.0;
    }
    let mut render = MapRender {
        batches: vec![
            // Two vertices in the far sphere, three in the near one.
            water(
                1,
                vec![
                    [1000.0, 0.0, 0.0],
                    [1001.0, 0.0, 0.0],
                    [0.0; 3],
                    [1.0, 0.0, 0.0],
                    [2.0, 0.0, 0.0],
                ],
            ),
            water(2, vec![[3.0, 0.0, 0.0]]),
            // Reflects its flat colour.
            water(0, vec![[0.0; 3]]),
            // Covered by none.
            water(1, vec![[-5000.0, 0.0, 0.0]]),
        ],
        ..MapRender::default()
    };
    let entities = [
        sphere(1, [0.0; 3], 10.0),
        sphere(2, [1000.0, 0.0, 0.0], 10.0),
    ];
    add_captures(
        &mut render,
        &mut source(texture_array(3, &radiance)),
        &entities,
    )
    .expect("captures");
    assert_eq!(render.report.capture_fallback, None);
    // One cube, which both reflective surfaces in it share.
    assert_eq!(render.captures.len(), 1);
    let cube = &render.captures[0];
    assert_eq!(cube.name, "maps/m/cubemaps/env_cubemap_array.vtex#1");
    assert_eq!((cube.size, cube.levels.clone()), (4, vec![vec![1; 96]]));
    let first = capture(&render.batches[0]).expect("a capture");
    assert_eq!(Some(first), capture(&render.batches[1]));
    assert_eq!(
        (first.cube, first.mins, first.maxs),
        (0, [-10.0; 3], [10.0; 3])
    );
    // Luminance one, which only the constant band carries.
    assert!((first.normalization[3] - 0.282_095).abs() < 1e-6);
    assert_eq!(first.normalization[..3], [0.0; 3]);
    assert_eq!(capture(&render.batches[2]), None);
    assert_eq!(capture(&render.batches[3]), None);
}

#[test]
fn reports_an_environment_map_that_cannot_be_read() {
    let mut render = MapRender {
        batches: vec![water(1, vec![[0.0; 3]])],
        ..MapRender::default()
    };
    // The array holds one cube; the map asks for the second.
    add_captures(
        &mut render,
        &mut source(texture_array(1, &[])),
        &[sphere(1, [0.0; 3], 10.0)],
    )
    .expect("captures");
    assert_eq!(render.captures, Vec::new());
    assert_eq!(capture(&render.batches[0]), None);
    assert!(
        render
            .report
            .capture_fallback
            .expect("reported")
            .contains("cube 1")
    );
}

#[test]
fn normalizes_by_the_captures_luminance_in_world_space() {
    // Green light along the volume's +X: stored in the fourth coefficient,
    // of opposite sign.
    let mut radiance = [0.0; 27];
    radiance[9] = 2.0;
    radiance[9 + 3] = -1.0;
    let rows = basis([0.0, 90.0, 0.0]);
    let [x, y, z, constant] = normalization(Some(radiance), rows);
    let luma = 0.7152_f32;
    assert!((constant - 2.0 * luma * 0.282_095).abs() < 1e-6);
    // The volume's +X is the world's +Y; the linear term is scaled so that
    // the luminance stays positive along every direction.
    let linear = luma * 0.325_735;
    let scale = constant * 0.99 / linear.hypot(constant);
    assert!(x.abs() < 1e-6 && z.abs() < 1e-6);
    assert!((y - linear * scale).abs() < 1e-6 && y < constant);
    // Dark or absent.
    assert_eq!(normalization(Some([0.0; 27]), rows), [0.0, 0.0, 0.0, 0.01]);
    assert_eq!(normalization(None, rows), [0.0; 4]);
}
