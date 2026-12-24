//! Lightmap coordinates, blend vertex streams, and world-node stream override tests.
use crate::{Kv3Value, test_support::light_texture};

use super::*;

/// Lightmapped, probe lit and unlit draws of one material path each.
fn lit_scene(with_lightmap: bool) -> MapRender {
    let flagged = |material: &str| {
        with(
            draw_call(material),
            "m_bHasBakedLightingFromLightMap",
            Kv3Value::Bool(true),
        )
    };
    let calls = vec![flagged("a.vmat"), draw_call("a.vmat"), flagged("glow.vmat")];
    let mut assets = Assets::new(node(vec![scene_object("m.vmdl", IDENTITY)], Vec::new()));
    assets.models.insert("m.vmdl".to_owned(), model(calls));
    assets.data.insert(
        "glow.vmat".to_owned(),
        with(surface(), "m_shaderName", string("csgo_unlitgeneric.vfx")),
    );
    if with_lightmap {
        let names = ["maps/x/irradiance.vtex", "maps/x/direct_light_shadows.vtex"];
        let world = assets.data["maps/de_test/world.vwrld"].clone();
        let info = object([
            ("m_nLightmapVersionNumber", int(8)),
            ("m_nLightmapGameVersionNumber", int(2)),
            ("m_vLightmapUvScale", floats([1.0, 1.0])),
            ("m_lightMaps", list(names.map(string))),
        ]);
        assets.data.insert(
            "maps/de_test/world.vwrld".to_owned(),
            with(world, "m_worldLightingInfo", info),
        );
        for (name, format, length) in [(names[0], 19, 16), (names[1], 27, 8)] {
            let texture = light_texture(format, [4, 4, 1], 0, &vec![0; length]);
            assets.files.insert(name.to_owned(), texture);
        }
    }
    assets.assemble()
}

#[test]
fn keeps_lightmap_coordinates_and_lights_every_lit_vertex_from_the_probes() {
    let render = lit_scene(true);
    assert!(render.lighting.lightmap.is_some());
    let [probed, lightmapped, unlit] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    // One material, two kinds of light, two batches.
    assert_eq!(probed.material, lightmapped.material);
    // The third coordinate set of vertices 2, 3 and 4, as stored. Without
    // probe volumes no probe light stands in where the lightmap is unlit.
    assert!(
        matches!(&lightmapped.light, BatchLight::Lightmap { coordinates, light }
            if *coordinates == [[2, 32_769], [3, 32_769], [4, 32_769]]
                && *light == [[0; 4]; 3]),
        "{:?}",
        lightmapped.light
    );
    // Without probe volumes: irradiance one half, the sun unshadowed.
    assert!(
        matches!(&probed.light, BatchLight::Vertex(light) if *light == [[36, 36, 36, 255]; 3]),
        "{:?}",
        probed.light
    );
    assert!(matches!(unlit.light, BatchLight::None));
    let counts = &render.report.lighting;
    assert_eq!(
        (
            counts.lightmapped_vertices,
            counts.probe_lit_vertices,
            counts.unlit_vertices,
            counts.draws_without_lightmap_uv,
            counts.outside_probe_vertices,
        ),
        (3, 3, 3, 0, 0)
    );

    // Without a lightmap the coordinates are of no use: one probe lit batch.
    let render = lit_scene(false);
    assert!(render.lighting.lightmap.is_none());
    let [probed, _] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    assert!(matches!(&probed.light, BatchLight::Vertex(light) if light.len() == 6));
    assert!(
        render
            .report
            .lighting
            .fallbacks
            .contains_key(&LightingFallback::Lightmap)
    );
}

#[test]
fn lights_a_draw_from_the_probes_when_its_lightmap_coordinates_cannot_be_read() {
    let call = with(
        draw_call("a.vmat"),
        "m_bHasBakedLightingFromLightMap",
        Kv3Value::Bool(true),
    );
    let read = model(vec![call.clone()]).read().unwrap();
    let draw = &read.meshes[0].draws[0];
    assert_eq!(draw.lightmap_uvs.len(), draw.positions.len());
    assert!(!draw.unread_lightmap_uvs);
    // The stream alone does not make a draw lightmapped.
    let plain = model(vec![draw_call("a.vmat")]).read().unwrap();
    assert_eq!(plain.meshes[0].draws[0].lightmap_uvs, [] as [[u16; 2]; 0]);

    // Another format, and no stream at all.
    for inputs in [
        vec![input("texcoord", 3, 16, 0), input("TEXCOORD", 0, 37, 0)],
        vec![input("TEXCOORD", 0, 37, 0)],
    ] {
        let fixture = with_buffers(
            model(vec![call.clone()]),
            vec![
                buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
                buffer(2, 5, 4, inputs),
            ],
        );
        let mut assets = Assets::new(node(vec![scene_object("m.vmdl", IDENTITY)], Vec::new()));
        assets.models.insert("m.vmdl".to_owned(), fixture);
        let render = assets.assemble();
        assert!(matches!(render.batches[0].light, BatchLight::Vertex(_)));
        assert_eq!(render.report.lighting.draws_without_lightmap_uv, 1);
    }
}

fn environment_blend() -> Kv3Value {
    layered_material(
        "csgo_environment_blend.vfx",
        &[
            ("g_tColor1", "c1.vtex"),
            ("g_tColor2", "c2.vtex"),
            ("g_tHeight1", "h1.vtex"),
            ("g_tHeight2", "h2.vtex"),
        ],
        &[("g_nUVSet2", 2)],
        &[],
    )
}

/// [`model`] with a third stream of paint and colour: vertex `v` holds paint
/// `(v, 0, 0, 255)` and colour `(0, v, 0, 255)`.
fn painted_model(calls: Vec<Kv3Value>) -> ModelFixture {
    let calls = calls
        .into_iter()
        .map(|call| {
            with(
                call,
                "m_vertexBuffers",
                list([binding(0), binding(1), binding(2)]),
            )
        })
        .collect();
    let mut fixture = model(calls);
    let records = vec![
        buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
        buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
        buffer(
            4,
            5,
            8,
            vec![input("TEXCOORD", 4, 28, 0), input("COLOR", 0, 28, 4)],
        ),
    ];
    fixture = with_buffers(fixture, records);
    let stream = (0_u8..5)
        .flat_map(|v| [v, 0, 0, 255, 0, v, 0, 255])
        .collect();
    fixture.blocks.0.push(Block::Raw(stream));
    fixture
}

#[test]
fn keeps_effect_vertex_colors_and_defaults_unpainted_draws_to_white() {
    let mut assets = Assets::new(node(
        vec![
            scene_object("painted.vmdl", IDENTITY),
            scene_object("plain.vmdl", IDENTITY),
        ],
        Vec::new(),
    ));
    assets.data.insert(
        "fx.vmat".to_owned(),
        with(surface(), "m_shaderName", string("csgo_effects.vfx")),
    );
    assets.models.insert(
        "painted.vmdl".to_owned(),
        painted_model(vec![draw_call("fx.vmat")]),
    );
    assets
        .models
        .insert("plain.vmdl".to_owned(), model(vec![draw_call("fx.vmat")]));
    let render = assets.assemble();
    let batch = &render.batches[0];
    assert_eq!(
        batch.colors[..3],
        [[0, 2, 0, 255], [0, 3, 0, 255], [0, 4, 0, 255]]
    );
    assert_eq!(batch.colors[3..], [[255; 4]; 3]);
    assert_eq!(batch.paint, [] as [[u8; 4]; 0]);
}

#[test]
fn gives_blend_batches_the_streams_their_shader_samples() {
    let mut assets = Assets::new(node(
        vec![
            scene_object("painted.vmdl", IDENTITY),
            scene_object("plain.vmdl", IDENTITY),
        ],
        Vec::new(),
    ));
    assets
        .data
        .insert("env.vmat".to_owned(), environment_blend());
    assets.models.insert(
        "painted.vmdl".to_owned(),
        painted_model(vec![draw_call("env.vmat"), draw_call("a.vmat")]),
    );
    assets
        .models
        .insert("plain.vmdl".to_owned(), model(vec![draw_call("env.vmat")]));
    let render = assets.assemble();
    let [plain, blended] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    // An ordinary material carries none of them, whatever the model binds.
    assert!(plain.paint.is_empty() && plain.colors.is_empty() && plain.uvs2.is_empty());
    // The base vertex is two; the draw without streams reads as unpainted.
    assert_eq!(
        blended.paint,
        [
            [2, 0, 0, 255],
            [3, 0, 0, 255],
            [4, 0, 0, 255],
            [0, 0, 0, 255],
            [0, 0, 0, 255],
            [0, 0, 0, 255]
        ]
    );
    assert_eq!(blended.colors[..2], [[0, 2, 0, 255], [0, 3, 0, 255]]);
    assert_eq!(blended.colors[3], [255; 4]);
    // Neither model binds a second set, which the second layer samples.
    assert_eq!(blended.uvs2, [[0.0; 2]; 6]);
    assert_eq!(render.report.draws_without_uv, 2);
    assert_eq!(render.report.unpainted_blend_triangles, 1);
}

/// An extra stream of `count` elements, element `i` painting `(100 + i, ..)`.
fn extra_stream(count: u8) -> Kv3Value {
    object([
        ("m_nElementCount", int(i64::from(count))),
        ("m_nElementSizeInBytes", int(4)),
        ("m_inputLayoutFields", list([input("TEXCOORD", 4, 28, 0)])),
        (
            "m_pData",
            list((0..count).flat_map(|i| [100 + i, 0, 0, 255].map(|byte| int(i64::from(byte))))),
        ),
    ])
}

fn stream_override(object_: i64, draw: i64, stream: i64) -> Kv3Value {
    object([
        ("m_nSceneObjectIndex", int(object_)),
        ("m_nSubSceneObject", int(0)),
        ("m_nDrawCallIndex", int(draw)),
        (
            "m_extraBufferBinding",
            object([("m_hBuffer", int(stream)), ("m_nBindOffsetBytes", int(0))]),
        ),
    ])
}

#[test]
fn a_node_stream_replaces_the_model_stream_when_the_vertex_count_matches() {
    let node = node(
        vec![
            scene_object("painted.vmdl", IDENTITY),
            scene_object("painted.vmdl", IDENTITY),
        ],
        Vec::new(),
    );
    let node = with(
        node,
        "m_extraVertexStreams",
        list([extra_stream(3), extra_stream(4)]),
    );
    let node = with(
        node,
        "m_extraVertexStreamOverrides",
        list([
            stream_override(0, 0, 0),
            stream_override(1, 0, 1),
            stream_override(1, 5, 0),
        ]),
    );
    let mut assets = Assets::new(node);
    assets
        .data
        .insert("env.vmat".to_owned(), environment_blend());
    assets.models.insert(
        "painted.vmdl".to_owned(),
        painted_model(vec![draw_call("env.vmat")]),
    );
    let render = assets.assemble();
    let [batch] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    let paint = batch.paint.iter().map(|p| p[0]).collect::<Vec<_>>();
    // Element i belongs to index value i; the second object keeps the model's.
    assert_eq!(paint, [100, 101, 102, 2, 3, 4]);
    // Only the semantic the node binds is replaced.
    assert_eq!(batch.colors[0], [0, 2, 0, 255]);
    let report = &render.report;
    assert_eq!(
        (
            report.applied_vertex_streams,
            report.mismatched_vertex_streams,
            report.unmatched_vertex_streams
        ),
        (1, 1, 1)
    );
}
