//! Synthetic worlds built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{
    model::ModelBlocks,
    pose::tests::{Segment, rig},
    *,
};
use crate::test_support::light_texture;

pub(super) fn object<const N: usize>(fields: [(&str, Kv3Value); N]) -> Kv3Value {
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

pub(super) fn list(values: impl IntoIterator<Item = Kv3Value>) -> Kv3Value {
    Kv3Value::Array(values.into_iter().collect())
}

pub(super) fn int(value: i64) -> Kv3Value {
    Kv3Value::Integer(value)
}

pub(super) fn string(value: &str) -> Kv3Value {
    Kv3Value::String(value.to_owned())
}

pub(super) fn floats<const N: usize>(values: [f32; N]) -> Kv3Value {
    list(
        values
            .into_iter()
            .map(|value| Kv3Value::Float(value.into())),
    )
}

/// Replace one member of an object fixture.
pub(super) fn with(mut value: Kv3Value, name: &str, member: Kv3Value) -> Kv3Value {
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
pub(super) struct ModelFixture {
    pub(super) data: Kv3Value,
    control: Kv3Value,
    blocks: Blocks,
}

impl ModelFixture {
    fn read(&self) -> Result<Model> {
        Model::read(
            &self.data,
            Some(&self.control),
            &self.blocks,
            model::Skinning::Ignored,
        )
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

pub(super) fn draw_call(material: &str) -> Kv3Value {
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

pub(super) const CORNERS: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

/// One mesh of one right triangle facing +Z per draw call. The vertices start
/// at base vertex 2, the indices at element 3, and the coordinates live in their
/// own stream.
pub(super) fn model(calls: Vec<Kv3Value>) -> ModelFixture {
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
pub(super) fn surface() -> Kv3Value {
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
pub(super) struct Assets {
    pub(super) data: HashMap<String, Kv3Value>,
    pub(super) models: HashMap<String, ModelFixture>,
    pub(super) files: HashMap<String, Vec<u8>>,
    /// By model: its skeleton and its one animation. The first of its meshes
    /// is skinned.
    pub(super) rigs: HashMap<String, (Kv3Value, &'static str, Vec<Segment>)>,
}

impl AssetSource for Assets {
    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.files.get(name).cloned())
    }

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
        let model = self.models.get(name).map(ModelFixture::read).transpose()?;
        Ok(model.map(|mut model| {
            if let Some((skeleton, animation, segments)) = self.rigs.get(name) {
                model.meshes[0].skinned = true;
                model.rig = Some(rig(skeleton, animation, segments));
            }
            model
        }))
    }
}

impl Assets {
    /// File `entities` as the one entity lump of the world of `map`.
    pub(super) fn place_entities(&mut self, map: &str, entities: Vec<Kv3Value>) {
        let lump = format!("maps/{map}/entities/default_ents.vents");
        let world = format!("maps/{map}/world.vwrld");
        let named = with(
            self.data[&world].clone(),
            "m_entityLumps",
            list([string(&lump)]),
        );
        self.data.insert(world, named);
        let entries = entities
            .into_iter()
            .map(|values| object([("keyValues3Data", object([("values", values)]))]));
        self.data
            .insert(lump, object([("m_entityKeyValues", list(entries))]));
    }

    pub(super) fn new(node: Kv3Value) -> Self {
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

    pub(super) fn assemble(&mut self) -> MapRender {
        assemble(self, &mut Self::default(), "de_test").unwrap()
    }
}

pub(super) const IDENTITY: [[f32; 4]; 3] = Transform::IDENTITY.0;

pub(super) fn scene_object(model: &str, transform: [[f32; 4]; 3]) -> Kv3Value {
    object([
        ("m_renderableModel", string(model)),
        ("m_vTransform", list(transform.map(floats))),
        ("m_vTintColor", floats([1.0; 4])),
        ("m_skin", string("")),
        ("m_nObjectTypeFlags", int(0x408)),
    ])
}

pub(super) fn node(scene_objects: Vec<Kv3Value>, aggregates: Vec<Kv3Value>) -> Kv3Value {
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

pub(super) fn near(actual: &[[f32; 3]], expected: [[f32; 3]; 3]) {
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
fn keeps_the_most_detailed_meshes() {
    let mut fixture = model(vec![draw_call("a.vmat")]);
    fixture.data = object([("m_refLODGroupMasks", list([int(2)]))]);
    assert_eq!(fixture.read().unwrap().meshes.len(), 1);
    // Mesh 0 is only the coarser level once another mesh fills level 0.
    fixture.data = object([("m_refLODGroupMasks", list([int(2), int(1)]))]);
    assert!(fixture.read().unwrap().meshes.is_empty());
}

#[test]
fn reads_the_buffers_of_a_binary_block_like_described_ones() {
    let described = model(vec![draw_call("a.vmat")]);
    let raw = |index: usize| match &described.blocks.0[index] {
        Block::Raw(bytes) => bytes.clone(),
        Block::Tree(_) => panic!("raw block"),
    };
    let block = crate::test_support::mbuf(
        &[
            (5, 12, &[("POSITION", 0, 6, 0)], &raw(1)),
            (
                5,
                4,
                &[("texcoord", 3, 35, 0), ("TEXCOORD", 0, 37, 0)],
                &raw(2),
            ),
        ],
        &[(6, 2, &[], &raw(3))],
    );
    let mut binary = described.clone();
    binary.control = object([(
        "embedded_meshes",
        list([object([
            ("mesh_index", int(0)),
            ("data_block", int(0)),
            ("vbib_block", int(1)),
        ])]),
    )]);
    binary.blocks.0[1] = Block::Raw(block);
    let read = binary.read().unwrap();
    let expected = described.read().unwrap();
    let draws = |model: &Model| {
        let draw = &model.meshes[0].draws[0];
        (
            draw.positions.clone(),
            draw.uvs.clone(),
            draw.triangles.clone(),
        )
    };
    assert_eq!(draws(&read), draws(&expected));
    assert!(!read.meshes[0].skinned && !expected.meshes[0].skinned);
}

#[test]
fn reads_semantic_names_stored_as_padded_characters() {
    let mut characters = b"POSITION".to_vec();
    characters.resize(32, 0);
    let position = with(
        input("", 0, 6, 0),
        "m_pSemanticName",
        Kv3Value::Blob(characters),
    );
    let records = vec![
        buffer(1, 5, 12, vec![position]),
        buffer(2, 5, 4, vec![input("TEXCOORD", 0, 37, 0)]),
    ];
    let read = with_buffers(model(vec![draw_call("a.vmat")]), records)
        .read()
        .unwrap();
    assert_eq!(read.meshes[0].draws[0].positions, CORNERS);
}

#[test]
fn marks_meshes_whose_vertices_name_bones() {
    let mut fixture = model(vec![draw_call("a.vmat")]);
    fixture = with_buffers(
        fixture,
        vec![
            buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
            buffer(2, 5, 4, vec![input("BlendIndices", 0, 30, 0)]),
        ],
    );
    assert!(fixture.read().unwrap().meshes[0].skinned);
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
        ]
    );
    assert_eq!(render.report.hidden_layer_objects, 1);
    assert_eq!(
        render.report.skipped_models["gone.vmdl"],
        SkippedModel {
            reason: ModelSkip::NotInstalled,
            placements: 1,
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
        assemble(&mut assets, &mut Assets::default(), "de_test")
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
        matches!(&probed.light, BatchLight::Vertex(light) if *light == [[90, 90, 90, 255]; 3]),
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

/// A material naming `textures`, with integer switches and numbers.
fn layered_material(
    shader: &str,
    textures: &[(&str, &str)],
    ints: &[(&str, i64)],
    floats_: &[(&str, f64)],
) -> Kv3Value {
    let entry =
        |name: &str, key: &str, value: Kv3Value| object([("m_name", string(name)), (key, value)]);
    object([
        ("m_shaderName", string(shader)),
        (
            "m_textureParams",
            list(
                textures
                    .iter()
                    .map(|&(name, path)| entry(name, "m_pValue", string(path))),
            ),
        ),
        (
            "m_intParams",
            list(
                ints.iter()
                    .map(|&(name, value)| entry(name, "m_nValue", int(value))),
            ),
        ),
        (
            "m_floatParams",
            list(
                floats_
                    .iter()
                    .map(|&(name, value)| entry(name, "m_flValue", Kv3Value::Float(value))),
            ),
        ),
    ])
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
