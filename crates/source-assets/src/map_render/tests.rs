//! Synthetic worlds built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{model::ModelBlocks, *};

fn object<const N: usize>(fields: [(&str, Kv3Value); N]) -> Kv3Value {
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn list(values: impl IntoIterator<Item = Kv3Value>) -> Kv3Value {
    Kv3Value::Array(values.into_iter().collect())
}

fn int(value: i64) -> Kv3Value {
    Kv3Value::Integer(value)
}

fn string(value: &str) -> Kv3Value {
    Kv3Value::String(value.to_owned())
}

fn floats<const N: usize>(values: [f32; N]) -> Kv3Value {
    list(
        values
            .into_iter()
            .map(|value| Kv3Value::Float(value.into())),
    )
}

/// Replace one member of an object fixture.
fn with(mut value: Kv3Value, name: &str, member: Kv3Value) -> Kv3Value {
    let Kv3Value::Object(fields) = &mut value else {
        panic!("object fixture");
    };
    fields.insert(name.to_owned(), member);
    value
}

#[derive(Clone)]
struct Blocks(Vec<Block>);

#[derive(Clone)]
enum Block {
    Raw(Vec<u8>),
    Tree(Kv3Value),
}

impl ModelBlocks for Blocks {
    fn bytes(&self, index: usize) -> Result<&[u8]> {
        match &self.0[index] {
            Block::Raw(bytes) => Ok(bytes),
            Block::Tree(_) => Err(invalid("not a raw block")),
        }
    }

    fn kv3(&self, index: usize) -> Result<Kv3Value> {
        match &self.0[index] {
            Block::Tree(value) => Ok(value.clone()),
            Block::Raw(_) => Err(invalid("not a KV3 block")),
        }
    }
}

#[derive(Clone)]
struct ModelFixture {
    data: Kv3Value,
    control: Kv3Value,
    blocks: Blocks,
}

impl ModelFixture {
    fn read(&self) -> Result<Model> {
        Model::read(&self.data, Some(&self.control), &self.blocks)
    }
}

fn input(semantic: &str, index: i64, format: i64, offset: i64) -> Kv3Value {
    object([
        ("m_pSemanticName", string(semantic)),
        ("m_nSemanticIndex", int(index)),
        ("m_Format", int(format)),
        ("m_nOffset", int(offset)),
    ])
}

fn buffer(block: i64, count: i64, stride: i64, inputs: Vec<Kv3Value>) -> Kv3Value {
    object([
        ("m_nBlockIndex", int(block)),
        ("m_nElementCount", int(count)),
        ("m_nElementSizeInBytes", int(stride)),
        ("m_bMeshoptCompressed", Kv3Value::Bool(false)),
        ("m_bCompressedZSTD", Kv3Value::Bool(false)),
        ("m_inputLayoutFields", list(inputs)),
    ])
}

fn binding(handle: i64) -> Kv3Value {
    object([("m_hBuffer", int(handle)), ("m_nBindOffsetBytes", int(0))])
}

fn draw_call(material: &str) -> Kv3Value {
    object([
        ("m_nPrimitiveType", string("RENDER_PRIM_TRIANGLES")),
        ("m_material", string(material)),
        ("m_nBaseVertex", int(2)),
        ("m_nVertexCount", int(3)),
        ("m_nStartIndex", int(3)),
        ("m_nIndexCount", int(3)),
        ("m_vertexBuffers", list([binding(0), binding(1)])),
        ("m_indexBuffer", binding(0)),
    ])
}

const CORNERS: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

/// One mesh of one right triangle facing +Z per draw call. The vertices start
/// at base vertex 2, the indices at element 3, and the coordinates live in their
/// own stream.
fn model(calls: Vec<Kv3Value>) -> ModelFixture {
    let positions = [[9.0; 3], [9.0; 3]]
        .into_iter()
        .chain(CORNERS)
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    // R16G16_SNORM: each vertex v holds (v/32767, -1).
    let uvs = (0_i16..5)
        .flat_map(|vertex| [vertex, -32767])
        .flat_map(i16::to_le_bytes)
        .collect();
    let indices = [7_u16, 7, 7, 0, 1, 2]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mesh = object([(
        "m_sceneObjects",
        list([object([("m_drawCalls", list(calls))])]),
    )]);
    ModelFixture {
        data: object([("m_refLODGroupMasks", list([int(1)]))]),
        control: object([(
            "embedded_meshes",
            list([object([
                ("m_nMeshIndex", int(0)),
                ("m_nDataBlock", int(0)),
                (
                    "m_vertexBuffers",
                    list([
                        buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
                        buffer(
                            2,
                            5,
                            4,
                            vec![input("texcoord", 3, 35, 0), input("TEXCOORD", 0, 37, 0)],
                        ),
                    ]),
                ),
                ("m_indexBuffers", list([buffer(3, 6, 2, Vec::new())])),
            ])]),
        )]),
        blocks: Blocks(vec![
            Block::Tree(mesh),
            Block::Raw(positions),
            Block::Raw(uvs),
            Block::Raw(indices),
        ]),
    }
}

/// The smallest material that is drawn.
fn surface() -> Kv3Value {
    object([
        ("m_shaderName", string("csgo_simple.vfx")),
        (
            "m_textureParams",
            list([object([
                ("m_name", string("g_tColor")),
                ("m_pValue", string("a.vtex")),
            ])]),
        ),
    ])
}

/// A drawn material with one integer switch set in `list_name`.
fn switched(shader: &str, list_name: &str, name: &str, value: i64) -> Kv3Value {
    let entry = object([("m_name", string(name)), ("m_nValue", int(value))]);
    let material = with(surface(), "m_shaderName", string(shader));
    with(material, list_name, list([entry]))
}

/// Replace the vertex buffer records of the fixture's one mesh.
fn with_buffers(mut fixture: ModelFixture, records: Vec<Kv3Value>) -> ModelFixture {
    let meshes = fixture.control.field("embedded_meshes").unwrap();
    let mesh = meshes.array().unwrap()[0].clone();
    let mesh = with(mesh, "m_vertexBuffers", list(records));
    fixture.control = object([("embedded_meshes", list([mesh]))]);
    fixture
}

#[derive(Default)]
struct Assets {
    data: HashMap<String, Kv3Value>,
    models: HashMap<String, ModelFixture>,
}

impl AssetSource for Assets {
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        match name {
            "corrupt.vmat" => Err(SourceAssetError::InvalidKv3("corrupt".to_owned())),
            "offline.vmat" => Err(SourceAssetError::io(
                name,
                std::io::ErrorKind::TimedOut.into(),
            )),
            "truncated.vmat" => Err(SourceAssetError::EntryOutOfBounds {
                path: name.to_owned(),
            }),
            "altered.vmat" => Err(SourceAssetError::CrcMismatch {
                path: name.to_owned(),
                expected: 1,
                actual: 2,
            }),
            _ => Ok(self.data.get(name).cloned()),
        }
    }

    fn model(&mut self, name: &str) -> Result<Option<Model>> {
        self.models.get(name).map(ModelFixture::read).transpose()
    }
}

impl Assets {
    fn new(node: Kv3Value) -> Self {
        let mut assets = Self::default();
        assets.data.insert(
            "maps/de_test/world.vwrld".to_owned(),
            object([(
                "m_worldNodes",
                list([object([(
                    "m_worldNodePrefix",
                    string("maps\\de_test\\worldnodes\\n7"),
                )])]),
            )]),
        );
        assets.data.insert(
            "maps/de_test/worldnodes/n7.vwnod".to_owned(),
            with(
                node,
                "m_layerNames",
                list([string("world_layer_base"), string("night")]),
            ),
        );
        for material in ["a.vmat", "b.vmat", "c.vmat"] {
            assets.data.insert(material.to_owned(), surface());
        }
        assets
    }

    fn assemble(&mut self) -> MapRender {
        assemble(self, "de_test").unwrap()
    }
}

const IDENTITY: [[f32; 4]; 3] = Transform::IDENTITY.0;

fn scene_object(model: &str, transform: [[f32; 4]; 3]) -> Kv3Value {
    object([
        ("m_renderableModel", string(model)),
        ("m_vTransform", list(transform.map(floats))),
        ("m_vTintColor", floats([1.0; 4])),
        ("m_skin", string("")),
        ("m_nObjectTypeFlags", int(0x408)),
    ])
}

fn node(scene_objects: Vec<Kv3Value>, aggregates: Vec<Kv3Value>) -> Kv3Value {
    object([
        ("m_sceneObjects", list(scene_objects)),
        ("m_aggregateSceneObjects", list(aggregates)),
    ])
}

/// Z of the cross product of a placed triangle's edges.
fn facing(batch: &MapRenderBatch, triangle: usize) -> f32 {
    let [a, b, c] = batch.triangles[triangle].map(|index| batch.positions[index as usize]);
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn near(actual: &[[f32; 3]], expected: [[f32; 3]; 3]) {
    assert_eq!(actual.len(), 3);
    for (actual, expected) in actual.iter().zip(expected) {
        for axis in 0..3 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 1e-4,
                "{actual:?} {expected:?}"
            );
        }
    }
}

#[test]
fn reads_only_referenced_vertices_through_offsets_and_split_streams() {
    let call = with(draw_call("a.vmat"), "m_vTintColor", floats([0.0, 1.0, 0.5]));
    let call = with(call, "m_flAlpha", Kv3Value::Float(0.25));
    let read = model(vec![call]).read().unwrap();
    let draw = &read.meshes[0].draws[0];
    assert_eq!(draw.positions, CORNERS);
    assert_eq!(draw.triangles, [[0, 1, 2]]);
    let uvs = [2.0, 3.0, 4.0].map(|vertex| [vertex / 32767.0, -1.0]);
    assert_eq!(draw.uvs, uvs);
    assert!(draw.has_uv);
    // The draw call colour is linear; 0.5 is about 0.735 in sRGB.
    assert!((draw.tint[2] - 0.735).abs() < 1e-3, "{:?}", draw.tint);
    assert_eq!([draw.tint[0], draw.tint[3]], [0.0, 0.25]);
}

#[test]
fn reads_float_and_half_coordinates() {
    for (format, stride, bytes) in [
        (
            16,
            8,
            [0.25_f32, 2.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        ),
        (
            34,
            4,
            [0x3400_u16, 0x4000]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        ),
    ] {
        let mut fixture = model(vec![draw_call("a.vmat")]);
        fixture.blocks.0[2] = Block::Raw(bytes.repeat(5));
        let records = vec![
            buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
            buffer(2, 5, stride, vec![input("TEXCOORD", 0, format, 0)]),
        ];
        let read = with_buffers(fixture, records).read().unwrap();
        assert_eq!(read.meshes[0].draws[0].uvs, [[0.25, 2.0]; 3]);
    }
}

#[test]
fn rejects_draws_that_reach_outside_their_buffers() {
    for (name, value) in [
        // Index 2 is then outside the draw's two vertices.
        ("m_nVertexCount", 2),
        ("m_nBaseVertex", 3),
        ("m_nStartIndex", 4),
        ("m_nIndexCount", 2),
    ] {
        let call = with(draw_call("a.vmat"), name, int(value));
        assert!(model(vec![call]).read().is_err(), "{name}={value}");
    }
    let mut truncated = model(vec![draw_call("a.vmat")]);
    truncated.blocks.0[1] = Block::Raw(vec![0; 59]);
    assert!(truncated.read().is_err());
}

#[test]
fn rejects_buffers_whose_counts_are_not_backed_by_bytes() {
    // An empty element would let any count pass against an empty block, and the
    // draw would then allocate for that many vertices.
    let call = with(draw_call("a.vmat"), "m_nVertexCount", int(1 << 60));
    let fixture = model(vec![call]);
    let mut empty = with_buffers(
        fixture.clone(),
        vec![
            buffer(1, 1 << 60, 0, vec![input("POSITION", 0, 6, 0)]),
            buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
        ],
    );
    empty.blocks.0[1] = Block::Raw(Vec::new());
    assert!(empty.read().is_err());

    // A position must fit its element.
    let narrow = with_buffers(
        model(vec![draw_call("a.vmat")]),
        vec![
            buffer(1, 5, 12, vec![input("POSITION", 0, 6, 4)]),
            buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
        ],
    );
    assert!(narrow.read().is_err());
}

#[test]
fn bounds_the_triangles_that_one_model_may_decode() {
    // Each call alone is within the limit; together they are not.
    let half = int(i64::try_from(MAX_TRIANGLES / 2 + 1).unwrap() * 3);
    let call = with(draw_call("a.vmat"), "m_nIndexCount", half);
    assert!(matches!(
        model(vec![call.clone(), call]).read(),
        Err(SourceAssetError::LimitExceeded {
            kind: "map render triangle count",
            ..
        })
    ));
}

#[test]
fn keeps_the_most_detailed_meshes_and_measures_binary_ones() {
    let mut fixture = model(vec![draw_call("a.vmat")]);
    fixture.data = object([("m_refLODGroupMasks", list([int(2)]))]);
    assert_eq!(fixture.read().unwrap().meshes.len(), 1);
    // Mesh 0 is only the coarser level once another mesh fills level 0.
    fixture.data = object([("m_refLODGroupMasks", list([int(2), int(1)]))]);
    assert!(fixture.read().unwrap().meshes.is_empty());

    let mut binary = model(vec![draw_call("a.vmat")]);
    binary.control = object([(
        "embedded_meshes",
        list([object([
            ("mesh_index", int(0)),
            ("data_block", int(0)),
            ("vbib_block", int(1)),
        ])]),
    )]);
    let read = binary.read().unwrap();
    assert!(read.meshes.is_empty());
    assert_eq!(read.unread_triangles, Some(1));

    // Counts that are only reported saturate instead of overflowing.
    let endless = with(
        draw_call("a.vmat"),
        "m_nIndexCount",
        Kv3Value::Unsigned(u64::MAX),
    );
    let mut fixture = model(vec![endless; 4]);
    fixture.control = binary.control;
    assert_eq!(fixture.read().unwrap().unread_triangles, Some(u64::MAX));
}

#[test]
fn counts_version_0_streams_but_rejects_unknown_ones() {
    let compressed = |first: u8| {
        let mut fixture = model(vec![draw_call("a.vmat")]);
        let meshes = fixture.control.field("embedded_meshes").unwrap();
        let record = with(
            buffer(3, 6, 2, Vec::new()),
            "m_bMeshoptCompressed",
            Kv3Value::Bool(true),
        );
        let mesh = with(
            meshes.array().unwrap()[0].clone(),
            "m_indexBuffers",
            list([record]),
        );
        fixture.control = object([("embedded_meshes", list([mesh]))]);
        fixture.blocks.0[3] = Block::Raw(vec![first; 24]);
        fixture.read()
    };
    let read = compressed(0xe0).unwrap();
    assert!(read.meshes.is_empty());
    assert_eq!(read.unread_triangles, Some(1));
    assert!(compressed(0x42).is_err());
}

#[test]
fn places_scene_objects_by_row_major_transform_and_tint() {
    // A shipped fragment transform: a quarter turn about Z, then a translation.
    // Column vectors give local +X -> world +Y.
    let turn = [
        [-4.371_139e-8, -1.0, 0.0, -1192.0],
        [1.0, -4.371_139e-8, 0.0, -48.0],
        [0.0, 0.0, 1.0, -184.0],
    ];
    let call = with(draw_call("a.vmat"), "m_vTintColor", floats([1.0, 0.0, 1.0]));
    let placed = with(
        scene_object("m.vmdl", turn),
        "m_vTintColor",
        floats([0.2, 1.0, 0.25, 1.0]),
    );
    // A zero alpha tint was never set.
    let unset = with(
        scene_object("m.vmdl", IDENTITY),
        "m_vTintColor",
        floats([0.0; 4]),
    );
    let mut assets = Assets::new(node(vec![placed, unset], Vec::new()));
    assets.models.insert("m.vmdl".to_owned(), model(vec![call]));
    let render = assets.assemble();
    let [batch] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    near(
        &batch.positions[..3],
        [
            [-1192.0, -48.0, -184.0],
            [-1192.0, -47.0, -184.0],
            [-1193.0, -48.0, -184.0],
        ],
    );
    near(&batch.positions[3..], CORNERS);
    assert_eq!(batch.triangles, [[0, 1, 2], [3, 4, 5]]);
    assert_eq!(batch.tints[0], [51, 0, 64, 255]);
    assert_eq!(batch.tints[3], [255, 0, 255, 255]);
    assert_eq!(batch.uvs.len(), 6);
    assert_eq!(render.report.placed_draws, 2);
    assert_eq!(render.report.transformed_draws, 1);
}

#[test]
fn reverses_winding_under_mirroring_and_drops_collapsed_placements() {
    let mirrored = [
        [-1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let flat = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0; 4]];
    let mut assets = Assets::new(node(
        vec![
            scene_object("m.vmdl", mirrored),
            scene_object("m.vmdl", flat),
        ],
        Vec::new(),
    ));
    assets
        .models
        .insert("m.vmdl".to_owned(), model(vec![draw_call("a.vmat")]));
    let render = assets.assemble();
    assert_eq!(render.batches[0].triangles, [[0, 2, 1]]);
    assert!(facing(&render.batches[0], 0) > 0.0);
    assert_eq!(render.report.mirrored_draws, 1);
    assert_eq!(render.report.degenerate_placements, 1);
}

fn fragment(draw: i64, transform: bool, mask: i64, setup: i64) -> Kv3Value {
    object([
        ("m_nDrawCallIndex", int(draw)),
        ("m_bHasTransform", Kv3Value::Bool(transform)),
        ("m_nLODGroupMask", int(mask)),
        ("m_nLODSetupIndex", int(setup)),
        ("m_vTintColor", list([int(255), int(51), int(0)])),
        ("m_objectFlags", int(0x408)),
    ])
}

fn shift(x: f32) -> Kv3Value {
    floats([1.0, 0.0, 0.0, x, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0])
}

#[test]
fn assembles_aggregate_fragments_with_ordered_transforms_and_per_setup_levels() {
    let aggregate = object([
        ("m_renderableModel", string("agg.vmdl")),
        ("m_nLayer", int(0)),
        (
            "m_aggregateMeshes",
            list([
                // Setup 0 holds levels 0 and 1; setup 1 starts at level 1.
                fragment(1, true, 2, 0),
                // A fourth tint byte is ignored.
                with(
                    fragment(0, true, 1, 0),
                    "m_vTintColor",
                    list([int(255), int(51), int(0), int(7)]),
                ),
                fragment(1, true, 2, 1),
                fragment(0, false, 0, -1),
                with(
                    fragment(1, false, 0, -1),
                    "m_objectFlags",
                    string("OBJECT_TYPE_OVERLAY"),
                ),
                with(fragment(1, false, 0, -1), "m_objectFlags", int(0x12000)),
            ]),
        ),
        (
            "m_fragmentTransforms",
            list([shift(10.0), shift(20.0), shift(30.0)]),
        ),
    ]);
    let mut assets = Assets::new(node(Vec::new(), vec![aggregate]));
    assets.models.insert(
        "agg.vmdl".to_owned(),
        model(vec![draw_call("a.vmat"), draw_call("b.vmat")]),
    );
    let render = assets.assemble();
    let keys = render
        .batches
        .iter()
        .map(|batch| (batch.material.as_str(), batch.overlay))
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [("a.vmat", false), ("b.vmat", false), ("b.vmat", true)]
    );
    let first_x = |batch: usize| {
        render.batches[batch]
            .positions
            .iter()
            .step_by(3)
            .map(|position| position[0])
            .collect::<Vec<_>>()
    };
    // The level skipped fragment still consumed the first transform.
    assert_eq!(first_x(0), [20.0, 0.0]);
    assert_eq!(first_x(1), [30.0]);
    assert_eq!(first_x(2), [0.0, 0.0]);
    assert_eq!(render.batches[0].tints[0], [255, 51, 0, 255]);
    assert_eq!(render.report.lod_fragments, 1);
}

#[test]
fn applies_overrides_before_skins_and_counts_what_it_leaves_out() {
    let skinned = with(scene_object("m.vmdl", IDENTITY), "m_skin", string("red"));
    let hidden = scene_object("m.vmdl", IDENTITY);
    let node = with(
        node(
            vec![skinned, hidden, scene_object("gone.vmdl", IDENTITY)],
            Vec::new(),
        ),
        "m_sceneObjectLayerIndices",
        list([int(0), int(1), int(0)]),
    );
    let node = with(
        node,
        "m_materialOverrides",
        list([object([
            ("m_nSceneObjectIndex", int(0)),
            ("m_nSubSceneObject", int(0)),
            ("m_nDrawCallIndex", int(1)),
            ("m_pMaterial", string("c.vmat")),
        ])]),
    );
    let mut assets = Assets::new(node);
    let mut calls = vec![
        draw_call("a.vmat"),
        draw_call("a.vmat"),
        draw_call("materials/tools/clip.vmat"),
        draw_call("nodraw.vmat"),
        draw_call("shaft.vmat"),
        draw_call("sky.vmat"),
        draw_call("water.vmat"),
        draw_call("lost.vmat"),
    ];
    // Enough drawn triangles that one missing material is tolerated.
    calls.extend(vec![draw_call("c.vmat"); 18]);
    let mut fixture = model(calls);
    let group = |name: &str, first: &str| {
        object([
            ("m_name", string(name)),
            ("m_materials", list([string(first)])),
        ])
    };
    fixture.data = with(
        fixture.data,
        "m_materialGroups",
        list([group("default", "a.vmat"), group("red", "b.vmat")]),
    );
    assets.models.insert("m.vmdl".to_owned(), fixture);
    for (name, material) in [
        (
            "nodraw.vmat",
            switched(
                "csgo_simple.vfx",
                "m_intAttributes",
                "tools.toolsmaterial",
                1,
            ),
        ),
        (
            "shaft.vmat",
            switched("csgo_effects.vfx", "m_intParams", "F_DEPTH_FEATHER", 1),
        ),
        (
            "sky.vmat",
            with(surface(), "m_shaderName", string("sky.vfx")),
        ),
        (
            "water.vmat",
            with(surface(), "m_shaderName", string("csgo_water_fancy.vfx")),
        ),
    ] {
        assets.data.insert(name.to_owned(), material);
    }

    let render = assets.assemble();
    let materials = render
        .batches
        .iter()
        .map(|batch| (batch.material.as_str(), batch.triangles.len()))
        .collect::<Vec<_>>();
    assert_eq!(materials, [("b.vmat", 1), ("c.vmat", 19)]);
    let skipped = render
        .report
        .skipped_materials
        .iter()
        .map(|(name, skip)| (name.as_str(), skip.reason, skip.triangles))
        .collect::<Vec<_>>();
    assert_eq!(
        skipped,
        [
            ("lost.vmat", SkipReason::NotInstalled, 1),
            ("materials/tools/clip.vmat", SkipReason::Tool, 1),
            ("nodraw.vmat", SkipReason::Tool, 1),
            ("shaft.vmat", SkipReason::DepthFeather, 1),
            ("sky.vmat", SkipReason::Sky, 1),
            ("water.vmat", SkipReason::Water, 1),
        ]
    );
    assert_eq!(render.report.hidden_layer_objects, 1);
    assert_eq!(
        render.report.skipped_models["gone.vmdl"],
        SkippedModel {
            reason: ModelSkip::NotInstalled,
            placements: 1,
            triangles: 0
        }
    );
}

#[test]
fn skips_materials_that_cannot_be_used_but_not_package_faults() {
    let assemble_with = |materials: &[&str]| {
        let calls = materials.iter().copied().map(draw_call).collect();
        let mut assets = Assets::new(node(vec![scene_object("m.vmdl", IDENTITY)], Vec::new()));
        assets.models.insert("m.vmdl".to_owned(), model(calls));
        // Reads, but names a shader without a base colour texture.
        assets.data.insert(
            "odd.vmat".to_owned(),
            object([("m_shaderName", string("csgo_unknown.vfx"))]),
        );
        assemble(&mut assets, "de_test")
    };
    let render = assemble_with(&["a.vmat", "gone.vmat", "corrupt.vmat", "odd.vmat"]).unwrap();
    assert_eq!(render.batches.len(), 1);
    let reasons = render
        .report
        .skipped_materials
        .iter()
        .map(|(name, skip)| (name.as_str(), skip.reason, skip.triangles))
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [
            ("corrupt.vmat", SkipReason::Unreadable, 1),
            ("gone.vmat", SkipReason::NotInstalled, 1),
            ("odd.vmat", SkipReason::Unsupported, 1),
        ]
    );
    for faulty in ["offline.vmat", "truncated.vmat", "altered.vmat"] {
        let error = assemble_with(&["a.vmat", faulty]).expect_err(faulty);
        assert!(error.is_package_fault(), "{faulty}: {error}");
    }
}

#[test]
fn orders_batches_by_overlay_render_order() {
    let ordered = |model: &str, order: i64| {
        with(
            scene_object(model, IDENTITY),
            "m_nOverlayRenderOrder",
            int(order),
        )
    };
    let mut assets = Assets::new(node(
        vec![
            ordered("a.vmdl", 7),
            ordered("b.vmdl", 2),
            ordered("a.vmdl", 0),
        ],
        Vec::new(),
    ));
    for name in ["a", "b"] {
        assets.models.insert(
            format!("{name}.vmdl"),
            model(vec![draw_call(&format!("{name}.vmat"))]),
        );
    }
    let render = assets.assemble();
    let order = render
        .batches
        .iter()
        .map(|batch| (batch.overlay_order, batch.material.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(order, [(0, "a.vmat"), (2, "b.vmat"), (7, "a.vmat")]);
}

#[test]
fn lays_out_on_the_second_coordinate_set_when_the_material_asks() {
    let mut assets = Assets::new(node(vec![scene_object("m.vmdl", IDENTITY)], Vec::new()));
    let layered = with(
        switched("csgo_environment_blend.vfx", "m_intParams", "g_nUVSet1", 2),
        "m_textureParams",
        list([object([
            ("m_name", string("g_tColor1")),
            ("m_pValue", string("a.vtex")),
        ])]),
    );
    assets.data.insert("second.vmat".to_owned(), layered);
    // The second set reads the first two numbers of each position.
    let records = vec![
        buffer(
            1,
            5,
            12,
            vec![input("POSITION", 0, 6, 0), input("TEXCOORD", 1, 16, 0)],
        ),
        buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
    ];
    assets.models.insert(
        "m.vmdl".to_owned(),
        with_buffers(
            model(vec![draw_call("a.vmat"), draw_call("second.vmat")]),
            records,
        ),
    );
    let render = assets.assemble();
    let base = [2.0, 3.0, 4.0].map(|vertex| [vertex / 32767.0, -1.0]);
    assert_eq!(render.batches[0].uvs, base);
    assert_eq!(render.batches[1].uvs, [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
    assert_eq!(render.report.draws_without_uv, 0);

    // A mesh without that set falls back to the base one, and is counted.
    assets
        .models
        .insert("m.vmdl".to_owned(), model(vec![draw_call("second.vmat")]));
    let render = assets.assemble();
    assert_eq!(render.batches[0].uvs, base);
    assert_eq!(render.report.draws_without_uv, 1);
}

#[test]
fn places_clutter_instances_by_scale_packed_rotation_and_position() {
    // A quarter turn about Z: x and y near zero, z near sin 45 degrees; the top
    // bit negates w and so turns the other way.
    let quarter: i64 = 1023 | (511 << 11) | (873 << 21);
    let clutter = object([
        ("m_renderableModel", string("grass.vmdl")),
        ("m_nLayer", int(0)),
        ("m_flags", string("OBJECT_TYPE_NONE")),
        (
            "m_instancePositions",
            list([
                floats([10.0, 0.0, 0.0]),
                floats([0.0, 20.0, 0.0]),
                floats([0.0, 0.0, 30.0]),
            ]),
        ),
        ("m_instanceScales", floats([2.0, 1.0, 1.0])),
        (
            "m_InstanceOrientations32",
            // A set top bit reads as a negative number in shipped maps.
            list([int(quarter), int(quarter - (1 << 31)), int(quarter)]),
        ),
        (
            "m_instanceTintSrgb",
            list(std::iter::repeat_n(list([int(255), int(51), int(0)]), 3)),
        ),
        // The third instance lies outside every tile.
        (
            "m_tiles",
            list([object([
                ("m_nFirstInstance", int(0)),
                ("m_nLastInstance", int(2)),
            ])]),
        ),
    ]);
    let mut assets = Assets::new(with(
        node(Vec::new(), Vec::new()),
        "m_clutterSceneObjects",
        list([clutter]),
    ));
    assets
        .models
        .insert("grass.vmdl".to_owned(), model(vec![draw_call("a.vmat")]));
    let render = assets.assemble();
    let [batch] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    let expected = [
        [10.0, 0.0, 0.0],
        [10.0, 2.0, 0.0],
        [8.0, 0.0, 0.0],
        [0.0, 20.0, 0.0],
        [0.0, 19.0, 0.0],
        [1.0, 20.0, 0.0],
    ];
    assert_eq!(batch.positions.len(), expected.len());
    for (actual, expected) in batch.positions.iter().zip(expected) {
        for axis in 0..3 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 0.01,
                "{:?}",
                batch.positions
            );
        }
    }
    assert_eq!(batch.tints[0], [255, 51, 0, 255]);
    assert_eq!(render.report.clutter_instances, 2);
}
