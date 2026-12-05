//! Blend batches built in code: no game bytes are involved.
use super::super::tests::{
    Assets, Block, IDENTITY, ModelFixture, binding, buffer, draw_call, input, layered_material,
    model, node, scene_object, surface, with_buffers,
};
use crate::{
    Kv3Value,
    test_support::kv3::{int, list, object, with},
    vector::{cross, dot, sub},
};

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

/// An extra stream of baked light, every element `(40, 80, 0, 170)`.
fn light_stream(count: u8) -> Kv3Value {
    object([
        ("m_nElementCount", int(i64::from(count))),
        ("m_nElementSizeInBytes", int(4)),
        ("m_inputLayoutFields", list([input("COLOR", 1, 28, 0)])),
        (
            "m_pData",
            list((0..count).flat_map(|_| [40, 80, 0, 170].map(|byte| int(i64::from(byte))))),
        ),
    ])
}

#[test]
fn lights_a_draw_from_the_stream_an_override_marks_as_its_light() {
    let node = node(
        vec![
            scene_object("painted.vmdl", IDENTITY),
            scene_object("painted.vmdl", IDENTITY),
            scene_object("painted.vmdl", IDENTITY),
        ],
        Vec::new(),
    );
    let node = with(node, "m_extraVertexStreams", list([light_stream(3)]));
    let flags = "MESH_DRAW_FLAGS_NONE | MESH_DRAW_FLAGS_USE_COMPRESSED_PER_VERTEX_LIGHTING";
    let node = with(
        node,
        "m_extraVertexStreamOverrides",
        list([
            with(
                stream_override(0, 0, 0),
                "m_nAdditionalMeshDrawPrimitiveFlags",
                int(0x10),
            ),
            with(
                stream_override(1, 0, 0),
                "m_nAdditionalMeshDrawPrimitiveFlags",
                Kv3Value::String(flags.to_owned()),
            ),
            // Unmarked, the stream is no light.
            stream_override(2, 0, 0),
        ]),
    );
    let mut assets = Assets::new(node);
    assets.models.insert(
        "painted.vmdl".to_owned(),
        painted_model(vec![draw_call("a.vmat")]),
    );
    let render = assets.assemble();
    let [probed, streamed] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    assert!(matches!(&probed.light, crate::BatchLight::Vertex(light) if light.len() == 3));
    // (40 / 255 * 6 * 170 / 255)^2 is (80 / 255)^2 * 4; without probes the
    // sun is whole.
    assert!(
        matches!(&streamed.light, crate::BatchLight::Stream(light) if *light == [[80, 160, 0, 255]; 6])
    );
    assert_eq!(render.report.lighting.vertex_lit_draws, 2);
}

/// [`model`] whose draw also binds a float normal stream: vertices 2, 3 and 4
/// face `normal`.
fn model_with_normals(normal: [f32; 3]) -> ModelFixture {
    let mut fixture = model(vec![draw_call("a.vmat")]);
    let records = vec![
        buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
        buffer(
            2,
            5,
            16,
            vec![input("TEXCOORD", 0, 37, 0), input("NORMAL", 0, 6, 4)],
        ),
    ];
    fixture = with_buffers(fixture, records);
    let element = [0_u8; 4]
        .into_iter()
        .chain(normal.into_iter().flat_map(f32::to_le_bytes))
        .collect::<Vec<_>>();
    fixture.blocks.0[2] = Block::Raw(element.repeat(5));
    fixture
}

#[test]
fn turns_stored_normals_with_the_placement_and_gives_the_others_their_faces() {
    // Mirrored, and stretched along x: a normal turns with the inverse
    // transpose, (-1/2, 1, 1) here, not with the placement itself.
    let stretched = [
        [-2.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let mut assets = Assets::new(node(
        vec![
            scene_object("smooth.vmdl", stretched),
            scene_object("faceted.vmdl", stretched),
        ],
        Vec::new(),
    ));
    assets.models.insert(
        "smooth.vmdl".to_owned(),
        model_with_normals([0.6, 0.0, 0.8]),
    );
    assets
        .models
        .insert("faceted.vmdl".to_owned(), model(vec![draw_call("a.vmat")]));
    let render = assets.assemble();
    let [batch] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    let length = 0.3_f32.hypot(0.8);
    let expected = [[-0.3 / length, 0.0, 0.8 / length], [0.0, 0.0, 1.0]];
    for (triangle, expected) in batch.triangles.iter().zip(expected) {
        // The winding is reversed with the mirror, so the face still looks up.
        let [a, b, c] = triangle.map(|vertex| batch.positions[vertex as usize]);
        let face = cross(sub(b, a), sub(c, a));
        for &vertex in triangle {
            let normal = batch.normals[vertex as usize];
            assert!(dot(normal, face) > 0.0, "{normal:?} {face:?}");
            for axis in 0..3 {
                assert!((normal[axis] - expected[axis]).abs() < 1e-5, "{normal:?}");
            }
        }
    }
}

#[test]
fn turns_stored_normals_with_the_inverse_transpose_of_a_sheared_placement() {
    // x' = x + y: not symmetric, so the inverse and its transpose differ.
    let sheared = [
        [1.0, 1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let mut assets = Assets::new(node(vec![scene_object("smooth.vmdl", sheared)], Vec::new()));
    assets.models.insert(
        "smooth.vmdl".to_owned(),
        model_with_normals([0.6, 0.0, 0.8]),
    );
    let render = assets.assemble();
    let [batch] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    // The inverse transpose [[1, 0, 0], [-1, 1, 0], [0, 0, 1]] of the shear.
    let length = (0.6_f32.powi(2) * 2.0 + 0.8_f32.powi(2)).sqrt();
    let expected = [0.6 / length, -0.6 / length, 0.8 / length];
    // Tangents of the stored normal's plane, sheared as the surface is.
    let tangents = [[0.8, 0.0, -0.6], [1.0, 1.0, 0.0]];
    assert_eq!(batch.normals.len(), batch.positions.len());
    for &normal in &batch.normals {
        for axis in 0..3 {
            assert!((normal[axis] - expected[axis]).abs() < 1e-5, "{normal:?}");
        }
        for tangent in tangents {
            assert!(dot(normal, tangent).abs() < 1e-5, "{normal:?} {tangent:?}");
        }
    }
}

/// A one triangle model of `material`.
fn sheet(assets: &mut Assets, name: &str, material: Kv3Value) {
    let path = format!("{name}.vmat");
    assets.data.insert(path.clone(), material);
    assets
        .models
        .insert(format!("{name}.vmdl"), model(vec![draw_call(&path)]));
}

#[test]
fn gives_translucent_surfaces_a_batch_for_each_place_they_lie_in() {
    let at = |x: f32| {
        let mut transform = IDENTITY;
        transform[0][3] = x;
        transform
    };
    let objects = ["glass", "glow", "a_wall"]
        .into_iter()
        .flat_map(|name| [0.0, 100.0, 1000.0].map(|x| scene_object(&format!("{name}.vmdl"), at(x))))
        .collect();
    let mut assets = Assets::new(node(objects, Vec::new()));
    let switched = |switch: &str| {
        layered_material(
            "csgo_simple.vfx",
            &[("g_tColor", "a.vtex")],
            &[(switch, 1)],
            &[],
        )
    };
    sheet(&mut assets, "glass", switched("F_TRANSLUCENT"));
    sheet(&mut assets, "glow", switched("F_ADDITIVE_BLEND"));
    sheet(&mut assets, "a_wall", surface());
    let render = assets.assemble();
    let triangles = |name: &str| {
        render
            .batches
            .iter()
            .filter(|batch| batch.material == format!("{name}.vmat"))
            .map(|batch| batch.triangles.len())
            .collect::<Vec<_>>()
    };
    // The two near panes share a cell; additive and opaque surfaces look the
    // same in any order.
    assert_eq!(triangles("glass"), [2, 1]);
    assert_eq!(triangles("glow"), [3]);
    assert_eq!(triangles("a_wall"), [3]);
    for batch in &render.batches {
        let lit = !batch.surface.unlit;
        assert_eq!(
            batch.normals.len(),
            usize::from(lit) * batch.positions.len()
        );
    }
}

#[test]
fn gives_each_vertex_the_area_weighted_normal_of_its_faces() {
    // A floor triangle and a wall a quarter of its size share an edge.
    let positions = [
        [0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [0.0, 4.0, 0.0],
        [0.0, 0.0, 1.0],
        [9.0, 9.0, 9.0],
    ];
    let found = super::face_normals(&positions, &[[0, 1, 2], [0, 2, 3]]);
    let length = (16.0_f32 * 16.0 + 4.0 * 4.0).sqrt();
    // No face says anything about the last vertex, which none uses.
    let expected = [
        [4.0 / length, 0.0, 16.0 / length],
        [0.0, 0.0, 1.0],
        [4.0 / length, 0.0, 16.0 / length],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
    ];
    assert_eq!(found.len(), expected.len());
    for (found, expected) in found.into_iter().zip(expected) {
        for axis in 0..3 {
            assert!((found[axis] - expected[axis]).abs() < 1e-5, "{found:?}");
        }
    }
}

#[test]
fn saturates_the_baked_light_past_the_light_stream_range() {
    use super::super::streams::baked_light;
    // The vertex stream reaches three times the light stream's bytes.
    assert_eq!(baked_light([255, 85, 0, 255]), [255, 255, 0, 255]);
    assert_eq!(baked_light([255, 255, 255, 0]), [0, 0, 0, 255]);
}
