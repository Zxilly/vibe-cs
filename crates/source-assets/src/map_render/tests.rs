//! Synthetic worlds built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{
    model::{Model, ModelBlocks},
    pose::tests::{Segment, rig},
    *,
};
use crate::{Kv3Value, SourceAssetError};

mod lighting_blend_tests;
mod model_tests;
mod placement_tests;
mod water_overlay_tests;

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
