//! The LOD 0 triangle draws of a compiled model, reduced to positions, normals,
//! the two texture coordinate sets a material samples, the painted blend weights and
//! colours, and the lightmap coordinates of draws that have them. Newer models
//! describe their buffers in KV3, older ones in a binary block
//! ([`vbib`](super::vbib)). Asked to, it also reads what skins a mesh: each
//! vertex's joints and weights, and each joint's model bone and inverse bind
//! pose. Map props and player models are read here alike.
//!
//! Layout follows `ValveResourceFormat` `Model.cs`, `ModelLodInfo.cs`,
//! `VBIB.cs`, `BoneRemapTable.cs` and `GltfModelExporter.Mesh.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::HashMap;

use super::{
    MAX_TRIANGLES, invalid, items,
    pose::{Bone, Rig, model_bones},
    text, too_many_triangles, vbib,
};
use crate::{
    Kv3Value, Resource, Result,
    bc6h::half_to_f32,
    decode_kv3,
    meshopt::{decode_meshopt_index_buffer, decode_meshopt_vertex_buffer},
};

// DXGI formats observed for these semantics in the shipped maps.
const R32G32B32_FLOAT: u64 = 6;
const R32G32_FLOAT: u64 = 16;
const R32_UINT: u64 = 42;
const R16G16_FLOAT: u64 = 34;
const R16G16_UNORM: u64 = 35;
const R16G16_SNORM: u64 = 37;
const R8G8B8A8_UNORM: u64 = 28;
const R8G8B8A8_UINT: u64 = 30;
// The coordinate set the light baker writes.
const LIGHTMAP_SET: u64 = 3;
// Vertex paint for blend weights and water, despite the semantic.
const PAINT_SET: u64 = 4;

// The largest decoded buffer in the shipped maps is a few MiB.
const MAX_BUFFER_BYTES: usize = 64 * 1024 * 1024;

/// Whether to read what skins the meshes. Maps leave it: their animated props
/// move all of a mesh alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skinning {
    Ignored,
    Read,
}

/// Where a model's blocks come from: a parsed resource, or a test fixture.
pub(crate) trait ModelBlocks {
    fn bytes(&self, index: usize) -> Result<&[u8]>;

    fn kv3(&self, index: usize) -> Result<Kv3Value> {
        decode_kv3(self.bytes(index)?)
    }
}

impl ModelBlocks for Resource<'_> {
    fn bytes(&self, index: usize) -> Result<&[u8]> {
        self.block(index)
    }
}

#[derive(Debug, Default)]
#[allow(dead_code, reason = "full Source 2 VMDL metadata")]
pub(crate) struct Model {
    /// Meshes of the most detailed level the model populates.
    pub(crate) meshes: Vec<Mesh>,
    /// Skins by name; the first is what the draw calls themselves name.
    pub(crate) material_groups: Vec<(String, Vec<String>)>,
    /// Mesh group names, in the order of the bits in the entity mask.
    pub(crate) mesh_groups: Vec<String>,
    /// What poses the skinned meshes, when the model has animations of its own.
    pub(super) rig: Option<Rig>,
    /// The model's own skeleton, read only with [`Skinning::Read`].
    pub(crate) skeleton: Vec<Bone>,
}

#[derive(Debug)]
#[allow(dead_code, reason = "full Source 2 VMESH metadata")]
pub(crate) struct Mesh {
    /// Index that LOD masks and material overrides refer to.
    pub(crate) index: usize,
    /// Such as `body_hd`; empty when the model does not say.
    pub(crate) name: String,
    /// Its vertices name bones, so an animation of the model moves them.
    pub(crate) skinned: bool,
    /// Part of the mesh groups that show unless an entity chooses others.
    pub(crate) shown: bool,
    /// Which mesh groups include this mesh.
    pub(crate) groups: Option<u64>,
    /// What the joints of its vertices name, by joint; read only with
    /// [`Skinning::Read`], and empty when the mesh does not say.
    pub(crate) bones: Vec<MeshBone>,
    /// Draw calls of all the mesh's scene objects, in the order that aggregate
    /// fragments and material overrides count them.
    pub(crate) draws: Vec<Draw>,
}

/// One joint of a mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MeshBone {
    /// Index into the model's skeleton.
    pub(crate) model: usize,
    /// Row major, from model space at bind into the bone's space.
    pub(crate) inverse_bind: [[f32; 4]; 3],
}

#[derive(Debug)]
pub(crate) struct Draw {
    pub(crate) material: String,
    /// sRGB colour and linear alpha.
    pub(crate) tint: [f32; 4],
    /// Only the vertices the indices reach, in model space.
    pub(crate) positions: Vec<[f32; 3]>,
    /// Authored Source 2 normals in model space, or empty.
    pub(crate) normals: Vec<[f32; 3]>,
    /// Parallel to `positions`; zero when the draw binds no base coordinate.
    pub(crate) uvs: Vec<[f32; 2]>,
    pub(crate) has_uv: bool,
    /// Parallel to `positions`, or empty when the draw binds no second set.
    pub(crate) second_uvs: Vec<[f32; 2]>,
    /// Parallel to `positions` and as stored, unsigned normalised; empty when
    /// the draw is not lightmapped.
    pub(crate) lightmap_uvs: Vec<[u16; 2]>,
    /// The draw says it is lightmapped but has no coordinates to show for it.
    pub(crate) unread_lightmap_uvs: bool,
    /// Parallel to `positions`, or empty when the draw binds none.
    pub(crate) paint: Vec<[u8; 4]>,
    pub(crate) colors: Vec<[u8; 4]>,
    /// Parallel to `positions`: four joints of the mesh per vertex, empty when
    /// the vertices name none or skinning was not read.
    pub(crate) joints: Vec<[u8; 4]>,
    /// Parallel to `joints`, unsigned normalised; empty when the vertices give
    /// no weights, so that each follows its first joint alone.
    pub(crate) weights: Vec<[u8; 4]>,
    /// The index value each vertex was read at, which a stream that replaces
    /// one of the above is addressed by.
    pub(crate) sources: Vec<u32>,
    /// Vertices the draw call declares, referenced or not.
    pub(crate) vertex_count: usize,
    pub(crate) triangles: Vec<[u32; 3]>,
}

impl Draw {
    /// A draw needs its authored normals if they differ visibly from its faces.
    /// Three degrees leaves room for the error of the packed vertex formats.
    pub(super) fn has_smooth_normals(&self) -> bool {
        const COS_THREE_DEGREES: f32 = 0.998_629_5;
        if self.normals.is_empty() {
            return false;
        }
        self.triangles.iter().any(|&triangle| {
            let [first, second, third] = triangle.map(|index| self.positions[index as usize]);
            let base: [f32; 3] = std::array::from_fn(|axis| second[axis] - first[axis]);
            let side: [f32; 3] = std::array::from_fn(|axis| third[axis] - first[axis]);
            let face = std::array::from_fn::<_, 3, _>(|axis| {
                let j = (axis + 1) % 3;
                let k = (axis + 2) % 3;
                base[j] * side[k] - base[k] * side[j]
            });
            let length = face.iter().map(|value| value * value).sum::<f32>().sqrt();
            length > 0.0
                && triangle.iter().any(|&index| {
                    let normal = self.normals[index as usize];
                    normal.iter().any(|&component| component != 0.0)
                        && face.iter().zip(normal).map(|(a, b)| a * b).sum::<f32>()
                            < length * COS_THREE_DEGREES
                })
        })
    }
}

impl Model {
    pub(crate) fn parse(bytes: &[u8], skinning: Skinning) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let data = decode_kv3(resource.required(*b"DATA")?.data)?;
        let control = resource
            .unique(*b"CTRL")?
            .map(|block| decode_kv3(block.data))
            .transpose()?;
        let mut model = Self::read(&data, control.as_ref(), &resource, skinning)?;
        if skinning == Skinning::Read {
            model.skeleton = model_bones(&data)?;
        }
        if model.meshes.iter().any(|mesh| mesh.skinned) {
            model.rig = Rig::read(&data, &resource);
        }
        Ok(model)
    }

    pub(super) fn read(
        data: &Kv3Value,
        control: Option<&Kv3Value>,
        blocks: &impl ModelBlocks,
        skinning: Skinning,
    ) -> Result<Self> {
        let lod_masks = items(data, "m_refLODGroupMasks")?
            .iter()
            .map(Kv3Value::unsigned)
            .collect::<Result<Vec<_>>>()?;
        let combined = lod_masks.iter().fold(0, |all, mask| all | mask);
        let group_masks = items(data, "m_refMeshGroupMasks")?
            .iter()
            .map(Kv3Value::unsigned)
            .collect::<Result<Vec<_>>>()?;
        let default_groups = data
            .get("m_nDefaultMeshGroupMask")
            .map(Kv3Value::unsigned)
            .transpose()?;
        let mut model = Self {
            mesh_groups: items(data, "m_meshGroups")?
                .iter()
                .map(|group| group.string().map(str::to_owned))
                .collect::<Result<_>>()?,
            ..Self::default()
        };
        for group in items(data, "m_materialGroups")? {
            let materials = items(group, "m_materials")?
                .iter()
                .map(|material| material.string().map(str::to_owned))
                .collect::<Result<Vec<_>>>()?;
            model
                .material_groups
                .push((text(group, "m_name")?.to_owned(), materials));
        }
        let Some(control) = control else {
            return Ok(model);
        };
        // Every draw call copies what it references, so draw calls that repeat
        // one range must not add up to more than a map may hold.
        let mut decoded_triangles = 0_u64;
        for mesh in items(control, "embedded_meshes")? {
            let binary = mesh.get("vbib_block").is_some();
            let (index_key, data_key) = if binary {
                ("mesh_index", "data_block")
            } else {
                ("m_nMeshIndex", "m_nDataBlock")
            };
            let index = mesh.field(index_key)?.index()?;
            // A mesh without a mask entry is present at every level.
            if lod_masks
                .get(index)
                .is_some_and(|&mask| !in_lowest_level(mask, combined))
            {
                continue;
            }
            let mesh_data = blocks.kv3(mesh.field(data_key)?.index()?)?;
            let mut calls = Vec::new();
            for object in mesh_data.field("m_sceneObjects")?.array()? {
                calls.extend(object.field("m_drawCalls")?.array()?);
            }
            for call in &calls {
                let indices = call.field("m_nIndexCount")?.unsigned()?;
                decoded_triangles = decoded_triangles.saturating_add(indices / 3);
            }
            if decoded_triangles > MAX_TRIANGLES as u64 {
                return Err(too_many_triangles(decoded_triangles));
            }
            let (vertices, indices) = if binary {
                vbib::read(blocks.bytes(mesh.field("vbib_block")?.index()?)?)?
            } else {
                (
                    described(mesh, "m_vertexBuffers", blocks)?,
                    described(mesh, "m_indexBuffers", blocks)?,
                )
            };
            let skinned = vertices
                .iter()
                .flat_map(|buffer| &buffer.inputs)
                .any(|input| input.semantic.eq_ignore_ascii_case("BLENDINDICES"));
            let mut buffers = Buffers::new(vertices, indices);
            let draws = calls
                .into_iter()
                .map(|call| buffers.draw(call, skinning))
                .collect::<Result<Vec<_>>>()?;
            let shown = group_masks
                .get(index)
                .zip(default_groups)
                .is_none_or(|(&mask, default)| mask & default != 0);
            let bones = match skinning {
                Skinning::Read => mesh_bones(data, &mesh_data, index)?,
                Skinning::Ignored => Vec::new(),
            };
            model.meshes.push(Mesh {
                index,
                name: text(mesh, if binary { "name" } else { "m_Name" })?.to_owned(),
                skinned,
                shown,
                groups: group_masks.get(index).copied(),
                bones,
                draws,
            });
        }
        Ok(model)
    }
}

/// The joints of a mesh: `m_remappingTable[m_remappingTableStarts[mesh] +
/// joint]` names the model bone, the mesh's own skeleton the inverse bind pose.
fn mesh_bones(data: &Kv3Value, mesh_data: &Kv3Value, mesh: usize) -> Result<Vec<MeshBone>> {
    let Some(skeleton) = mesh_data.get("m_skeleton") else {
        return Ok(Vec::new());
    };
    let joints = items(skeleton, "m_bones")?;
    if joints.is_empty() {
        return Ok(Vec::new());
    }
    let start = items(data, "m_remappingTableStarts")?
        .get(mesh)
        .ok_or_else(|| invalid("mesh without a remapping table start"))?
        .index()?;
    let table = items(data, "m_remappingTable")?;
    joints
        .iter()
        .enumerate()
        .map(|(joint, record)| {
            let model = table
                .get(start + joint)
                .ok_or_else(|| invalid("joint outside the remapping table"))?
                .index()?;
            let m = record.field("m_invBindPose")?.vector::<12>()?;
            if m.iter().any(|value| !value.is_finite()) {
                return Err(invalid("non-finite inverse bind pose"));
            }
            Ok(MeshBone {
                model,
                inverse_bind: [
                    [m[0], m[1], m[2], m[3]],
                    [m[4], m[5], m[6], m[7]],
                    [m[8], m[9], m[10], m[11]],
                ],
            })
        })
        .collect()
}

/// Whether a LOD group mask includes the most detailed level that the combined
/// masks populate.
pub(super) const fn in_lowest_level(mask: u64, combined: u64) -> bool {
    let level = if combined == 0 {
        0
    } else {
        combined.trailing_zeros()
    };
    mask & (1 << level) != 0
}

/// A boolean member, false when absent.
fn flag(record: &Kv3Value, name: &str) -> Result<bool> {
    record.get(name).map_or(Ok(false), Kv3Value::boolean)
}

/// The semantic name of an input layout field. Older resources store it as a
/// fixed array of characters padded with zeros.
pub(super) fn semantic(field: &Kv3Value) -> Result<&str> {
    match field.get("m_pSemanticName") {
        Some(Kv3Value::Blob(bytes)) => {
            let name = bytes.split(|&byte| byte == 0).next().unwrap_or_default();
            std::str::from_utf8(name).map_err(|_| invalid("semantic name"))
        }
        _ => text(field, "m_pSemanticName"),
    }
}

/// One mesh buffer as it is stored.
#[derive(Debug)]
pub(super) struct Stored<'a> {
    pub(super) count: usize,
    pub(super) stride: usize,
    /// What each element holds; empty for index buffers.
    pub(super) inputs: Vec<Input>,
    pub(super) packing: Packing,
    pub(super) bytes: &'a [u8],
}

#[derive(Debug)]
pub(super) struct Input {
    pub(super) semantic: String,
    pub(super) index: u64,
    pub(super) format: u64,
    pub(super) offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Packing {
    Raw,
    Meshopt,
    /// A wrapping that no shipped map uses, so that it is not guessed at.
    Unsupported(&'static str),
}

/// The buffers that a list of KV3 records describes.
fn described<'a>(
    mesh: &Kv3Value,
    list: &str,
    blocks: &'a impl ModelBlocks,
) -> Result<Vec<Stored<'a>>> {
    mesh.field(list)?
        .array()?
        .iter()
        .map(|record| {
            let mut packing = if flag(record, "m_bMeshoptCompressed")? {
                Packing::Meshopt
            } else {
                Packing::Raw
            };
            for unsupported in ["m_bCompressedZSTD", "m_bMeshoptIndexSequence"] {
                if flag(record, unsupported)? {
                    packing = Packing::Unsupported(unsupported);
                }
            }
            let inputs = items(record, "m_inputLayoutFields")?
                .iter()
                .map(|field| {
                    Ok(Input {
                        semantic: semantic(field)?.to_owned(),
                        index: field.field("m_nSemanticIndex")?.unsigned()?,
                        format: field.field("m_Format")?.unsigned()?,
                        offset: field.field("m_nOffset")?.index()?,
                    })
                })
                .collect::<Result<_>>()?;
            Ok(Stored {
                count: record.field("m_nElementCount")?.index()?,
                stride: record.field("m_nElementSizeInBytes")?.index()?,
                inputs,
                packing,
                bytes: blocks.bytes(record.field("m_nBlockIndex")?.index()?)?,
            })
        })
        .collect()
}

/// A decoded mesh buffer.
struct Buffer<'a> {
    bytes: std::borrow::Cow<'a, [u8]>,
    count: usize,
    stride: usize,
}

impl<'a> Buffer<'a> {
    fn read(stored: &Stored<'a>, vertices: bool) -> Result<Self> {
        let &Stored {
            count,
            stride,
            packing,
            bytes: block,
            ..
        } = stored;
        // The byte length bounds the element count only when elements have one.
        if stride == 0 {
            return Err(invalid("mesh buffer with empty elements"));
        }
        let length = count
            .checked_mul(stride)
            .filter(|&length| length <= MAX_BUFFER_BYTES)
            .ok_or_else(|| invalid(format!("mesh buffer of {count} x {stride} bytes")))?;
        let bytes = match packing {
            Packing::Meshopt => {
                let decode = if vertices {
                    decode_meshopt_vertex_buffer
                } else {
                    decode_meshopt_index_buffer
                };
                std::borrow::Cow::Owned(decode(block, count, stride)?)
            }
            Packing::Raw if block.len() == length => std::borrow::Cow::Borrowed(block),
            Packing::Raw => {
                return Err(invalid(format!(
                    "raw mesh buffer holds {} bytes, expected {length}",
                    block.len()
                )));
            }
            Packing::Unsupported(wrapping) => {
                return Err(invalid(format!("unsupported mesh buffer: {wrapping}")));
            }
        };
        Ok(Self {
            bytes,
            count,
            stride,
        })
    }

    fn element<const N: usize>(&self, element: usize, offset: usize) -> Result<[u8; N]> {
        if element >= self.count || offset.checked_add(N).is_none_or(|end| end > self.stride) {
            return Err(invalid("vertex attribute outside its buffer"));
        }
        let start = element * self.stride + offset;
        Ok(self.bytes[start..start + N]
            .try_into()
            .expect("range has N bytes"))
    }
}

#[derive(Clone, Copy)]
struct Attribute {
    buffer: usize,
    offset: usize,
    format: u64,
}

#[derive(Clone, Copy)]
struct AttributeReader<'a, 'data> {
    buffer: &'a Buffer<'data>,
    offset: usize,
    format: u64,
}

impl AttributeReader<'_, '_> {
    fn position(self, vertex: usize) -> Result<[f32; 3]> {
        let bytes: [u8; 12] = self.buffer.element(vertex, self.offset)?;
        let point = std::array::from_fn(|axis| {
            f32::from_le_bytes(bytes[axis * 4..][..4].try_into().expect("four bytes"))
        });
        if point.iter().any(|value: &f32| !value.is_finite()) {
            return Err(invalid("non-finite vertex position"));
        }
        Ok(point)
    }

    fn normal(self, vertex: usize) -> Result<[f32; 3]> {
        let normal = match self.format {
            R32G32B32_FLOAT => self.position(vertex)?,
            R32_UINT => {
                // Source 2's packed tangent frame stores a 10-bit octahedral
                // normal on each axis above the tangent rotation and sign.
                let packed = u32::from_le_bytes(self.bytes4(vertex)?);
                let axis = |shift| f32::from(((packed >> shift) & 0x3ffu32) as u16) / 511.5 - 1.0;
                let (x, y) = (axis(12), axis(22));
                let z = 1.0 - x.abs() - y.abs();
                let fold = (-z).max(0.0);
                [x - fold.copysign(x), y - fold.copysign(y), z]
            }
            R8G8B8A8_UNORM => {
                // The earlier Source 2 encoding folds the two XY coordinates
                // around their sign bits. The outer X bit is the Z sign.
                let [x, y, ..] = self.bytes4(vertex)?;
                let unfold = |byte: u8| {
                    let low = i16::from(if byte < 128 { 255 - byte } else { byte }) - 192;
                    (if low < 0 {
                        f32::from(low + 1)
                    } else {
                        f32::from(low)
                    }) / 63.0
                };
                let (nx, ny) = (unfold(x), unfold(y));
                [
                    nx,
                    ny,
                    (1.0 - nx.abs() - ny.abs()) * if x < 128 { -1.0 } else { 1.0 },
                ]
            }
            _ => unreachable!("normal format checked with the draw layout"),
        };
        let length = normal.iter().map(|value| value * value).sum::<f32>().sqrt();
        Ok(if length > 0.0 {
            normal.map(|value| value / length)
        } else {
            [0.0; 3]
        })
    }

    fn uv(self, vertex: usize) -> Result<[f32; 2]> {
        let uv = match self.format {
            R32G32_FLOAT => {
                let bytes: [u8; 8] = self.buffer.element(vertex, self.offset)?;
                [0, 4].map(|at| f32::from_le_bytes(bytes[at..][..4].try_into().expect("four")))
            }
            R16G16_FLOAT | R16G16_SNORM => {
                let bytes: [u8; 4] = self.buffer.element(vertex, self.offset)?;
                [[bytes[0], bytes[1]], [bytes[2], bytes[3]]].map(|pair| {
                    if self.format == R16G16_FLOAT {
                        half_to_f32(u16::from_le_bytes(pair))
                    } else {
                        f32::from(i16::from_le_bytes(pair)) / 32767.0
                    }
                })
            }
            format => return Err(invalid(format!("TEXCOORD format {format}"))),
        };
        // A stray non-finite coordinate only smears one triangle's texture.
        Ok(uv.map(|value| if value.is_finite() { value } else { 0.0 }))
    }

    fn bytes4(self, vertex: usize) -> Result<[u8; 4]> {
        self.buffer.element(vertex, self.offset)
    }

    fn lightmap_uv(self, vertex: usize) -> Result<[u16; 2]> {
        let bytes = self.bytes4(vertex)?;
        Ok([[bytes[0], bytes[1]], [bytes[2], bytes[3]]].map(u16::from_le_bytes))
    }
}

struct Attributes {
    position: Attribute,
    normal: Option<Attribute>,
    uv: Option<Attribute>,
    second_uv: Option<Attribute>,
    lightmap_uv: Option<Attribute>,
    paint: Option<Attribute>,
    color: Option<Attribute>,
    joints: Option<Attribute>,
    weights: Option<Attribute>,
}

/// Whether an input layout field is the painted blend weights or the painted
/// colour, as `(paint, colour)`.
pub(super) fn painted(semantic: &str, index: u64, format: u64) -> (bool, bool) {
    let bytes = format == R8G8B8A8_UNORM;
    (
        bytes && index == PAINT_SET && semantic.eq_ignore_ascii_case("TEXCOORD"),
        bytes && index == 0 && semantic.eq_ignore_ascii_case("COLOR"),
    )
}

/// The buffers of one embedded mesh, each decoded once and only if drawn from.
struct Buffers<'a> {
    vertex_records: Vec<Stored<'a>>,
    index_records: Vec<Stored<'a>>,
    vertex: HashMap<usize, Buffer<'a>>,
    index: HashMap<usize, Buffer<'a>>,
}

fn load<'map, 'data>(
    cache: &'map mut HashMap<usize, Buffer<'data>>,
    records: &[Stored<'data>],
    handle: usize,
    vertices: bool,
) -> Result<&'map Buffer<'data>> {
    use std::collections::hash_map::Entry;
    Ok(match cache.entry(handle) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            let record = records
                .get(handle)
                .ok_or_else(|| invalid("draw call names a missing buffer"))?;
            entry.insert(Buffer::read(record, vertices)?)
        }
    })
}

/// The handle of a draw call's buffer binding.
fn binding(value: &Kv3Value) -> Result<usize> {
    if value
        .get("m_nBindOffsetBytes")
        .map_or(Ok(0), Kv3Value::unsigned)?
        != 0
    {
        return Err(invalid("buffer bind offsets are not supported"));
    }
    value.field("m_hBuffer")?.index()
}

impl<'a> Buffers<'a> {
    fn new(vertex_records: Vec<Stored<'a>>, index_records: Vec<Stored<'a>>) -> Self {
        Self {
            vertex_records,
            index_records,
            vertex: HashMap::new(),
            index: HashMap::new(),
        }
    }

    fn vertex(&mut self, handle: usize) -> Result<&Buffer<'a>> {
        load(&mut self.vertex, &self.vertex_records, handle, true)
    }

    /// Position and texture coordinates, wherever in the draw call's streams
    /// they live.
    fn attributes(&mut self, call: &Kv3Value) -> Result<Attributes> {
        let mut position = None;
        let mut normal = None;
        let mut uv = None;
        let mut second_uv = None;
        let mut lightmap_uv = None;
        let mut paint = None;
        let mut color = None;
        let mut joints = None;
        let mut weights = None;
        for stream in call.field("m_vertexBuffers")?.array()? {
            let handle = binding(stream)?;
            // Decoded here, which also checks that the record exists.
            self.vertex(handle)?;
            for input in &self.vertex_records[handle].inputs {
                let &Input {
                    ref semantic,
                    index,
                    format,
                    offset,
                } = input;
                let (is_paint, is_color) = painted(semantic, index, format);
                let slot = if is_paint {
                    &mut paint
                } else if is_color {
                    &mut color
                } else if index == 0 && semantic.eq_ignore_ascii_case("POSITION") {
                    &mut position
                } else if index == 0 && semantic.eq_ignore_ascii_case("NORMAL") {
                    &mut normal
                } else if index == 0 && semantic.eq_ignore_ascii_case("TEXCOORD") {
                    &mut uv
                } else if index == 1 && semantic.eq_ignore_ascii_case("TEXCOORD") {
                    &mut second_uv
                } else if index == LIGHTMAP_SET && semantic.eq_ignore_ascii_case("TEXCOORD") {
                    &mut lightmap_uv
                } else if index == 0 && semantic.eq_ignore_ascii_case("BLENDINDICES") {
                    &mut joints
                } else if index == 0 && semantic.eq_ignore_ascii_case("BLENDWEIGHT") {
                    &mut weights
                } else {
                    continue;
                };
                slot.get_or_insert(Attribute {
                    buffer: handle,
                    offset,
                    format,
                });
            }
        }
        let position = position.ok_or_else(|| invalid("draw call without POSITION"))?;
        if position.format != R32G32B32_FLOAT {
            return Err(invalid(format!("POSITION format {}", position.format)));
        }
        // Also what keeps the element count, and so the remap table of a draw,
        // in proportion to the bytes the buffer really holds.
        let stride = self.vertex(position.buffer)?.stride;
        if position
            .offset
            .checked_add(12)
            .is_none_or(|end| end > stride)
        {
            return Err(invalid("POSITION outside its vertex"));
        }
        // Few materials sample the second set, so one in another layout is left
        // alone rather than failing the map.
        let second_uv = second_uv.filter(|attribute| {
            matches!(attribute.format, R32G32_FLOAT | R16G16_FLOAT | R16G16_SNORM)
        });
        Ok(Attributes {
            position,
            normal: normal.filter(|attribute| {
                matches!(
                    attribute.format,
                    R32G32B32_FLOAT | R32_UINT | R8G8B8A8_UNORM
                )
            }),
            uv,
            second_uv,
            lightmap_uv: lightmap_uv.filter(|attribute| attribute.format == R16G16_UNORM),
            paint,
            color,
            joints,
            weights,
        })
    }

    fn draw(&mut self, call: &Kv3Value, skinning: Skinning) -> Result<Draw> {
        let primitive = text(call, "m_nPrimitiveType")?;
        if primitive != "RENDER_PRIM_TRIANGLES" {
            return Err(invalid(format!("primitive type {primitive:?}")));
        }
        let material = match text(call, "m_material")? {
            "" => text(call, "m_pMaterial")?,
            material => material,
        }
        .to_owned();
        let mut tint = [1.0; 4];
        if let Some(color) = call.get("m_vTintColor") {
            // Stored linear on the draw call, unlike the placement tints.
            let color = color.vector::<3>()?.map(linear_to_srgb);
            tint[..3].copy_from_slice(&color);
        }
        if let Some(alpha) = call.get("m_flAlpha") {
            #[allow(clippy::cast_possible_truncation, reason = "an opacity")]
            let alpha = alpha.float()? as f32;
            tint[3] = alpha;
        }

        let Attributes {
            position,
            normal,
            uv,
            second_uv,
            lightmap_uv,
            paint,
            color,
            joints,
            weights,
        } = self.attributes(call)?;
        let (joints, weights) = match skinning {
            Skinning::Read => {
                // Skinned in another layout, a mesh would silently go rigid.
                for (attribute, expected) in [(joints, R8G8B8A8_UINT), (weights, R8G8B8A8_UNORM)] {
                    if let Some(attribute) =
                        attribute.filter(|attribute| attribute.format != expected)
                    {
                        return Err(invalid(format!("skinning format {}", attribute.format)));
                    }
                }
                (joints, joints.and(weights))
            }
            Skinning::Ignored => (None, None),
        };
        // The stream alone does not say whether the baker filled it.
        let baked = flag(call, "m_bHasBakedLightingFromLightMap")?;
        let lightmap_uv = lightmap_uv.filter(|_| baked);
        let base = call.field("m_nBaseVertex")?.index()?;
        let vertex_count = call.field("m_nVertexCount")?.index()?;
        let start = call.field("m_nStartIndex")?.index()?;
        let count = call.field("m_nIndexCount")?.index()?;
        let handle = binding(call.field("m_indexBuffer")?)?;
        let indices = load(&mut self.index, &self.index_records, handle, false)?;
        let width = indices.stride;
        if width != 2 && width != 4 {
            return Err(invalid(format!("{width} byte indices")));
        }
        let range = start
            .checked_add(count)
            .filter(|&end| end <= indices.count && count % 3 == 0)
            .map(|end| start * width..end * width)
            .ok_or_else(|| invalid("draw call index range"))?;
        let indices = indices.bytes[range].chunks_exact(width).map(|bytes| {
            bytes.first_chunk().map_or_else(
                || u32::from(u16::from_le_bytes([bytes[0], bytes[1]])),
                |wide| u32::from_le_bytes(*wide),
            )
        });

        // `attributes` already loaded and checked every named buffer.
        let reader = |attribute: Attribute| AttributeReader {
            buffer: &self.vertex[&attribute.buffer],
            offset: attribute.offset,
            format: attribute.format,
        };
        let position = reader(position);
        let normal = normal.map(reader);
        let [uv, second_uv, lightmap_uv, paint, color, joints, weights] =
            [uv, second_uv, lightmap_uv, paint, color, joints, weights]
                .map(|attr| attr.map(reader));

        // Declared vertex ranges of different draws overlap heavily, so only
        // the referenced vertices are copied out. The range itself must lie
        // inside the position buffer, which also bounds the remap table.
        let available = position.buffer.count;
        if base
            .checked_add(vertex_count)
            .is_none_or(|end| end > available)
        {
            return Err(invalid("draw call vertex range"));
        }
        let mut remap = vec![u32::MAX; vertex_count];
        let mut draw = Draw {
            material,
            tint,
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            has_uv: uv.is_some(),
            second_uvs: Vec::new(),
            lightmap_uvs: Vec::new(),
            unread_lightmap_uvs: baked && lightmap_uv.is_none(),
            paint: Vec::new(),
            colors: Vec::new(),
            joints: Vec::new(),
            weights: Vec::new(),
            sources: Vec::new(),
            vertex_count,
            triangles: Vec::with_capacity(count / 3),
        };
        let mut corners = [0; 3];
        for (corner, index) in indices.enumerate() {
            let slot = remap
                .get_mut(index as usize)
                .ok_or_else(|| invalid("index outside the draw call's vertices"))?;
            if *slot == u32::MAX {
                *slot = u32::try_from(draw.positions.len())
                    .map_err(|_| invalid("draw call vertex count"))?;
                let vertex = base + index as usize;
                draw.positions.push(position.position(vertex)?);
                if let Some(normal) = normal {
                    draw.normals.push(normal.normal(vertex)?);
                }
                let coordinate = uv.map(|uv| uv.uv(vertex)).transpose()?;
                draw.uvs.push(coordinate.unwrap_or_default());
                if let Some(second_uv) = second_uv {
                    draw.second_uvs.push(second_uv.uv(vertex)?);
                }
                if let Some(lightmap_uv) = lightmap_uv {
                    draw.lightmap_uvs.push(lightmap_uv.lightmap_uv(vertex)?);
                }
                if let Some(paint) = paint {
                    draw.paint.push(paint.bytes4(vertex)?);
                }
                if let Some(color) = color {
                    draw.colors.push(color.bytes4(vertex)?);
                }
                if let Some(joints) = joints {
                    draw.joints.push(joints.bytes4(vertex)?);
                }
                if let Some(weights) = weights {
                    draw.weights.push(weights.bytes4(vertex)?);
                }
                draw.sources.push(index);
            }
            corners[corner % 3] = *slot;
            if corner % 3 == 2 {
                draw.triangles.push(corners);
            }
        }
        Ok(draw)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_the_normal_bits_without_reading_the_tangent() {
        let packed = (0x3ffu32 << 22) | (0x3ff << 12) | 0xa55;
        let bytes = packed.to_le_bytes();
        let buffer = Buffer {
            bytes: std::borrow::Cow::Borrowed(&bytes),
            count: 1,
            stride: 4,
        };
        let decoded = AttributeReader {
            buffer: &buffer,
            offset: 0,
            format: R32_UINT,
        }
        .normal(0)
        .unwrap();
        assert_eq!(
            decoded.map(f32::to_bits),
            [0.0f32, 0.0, -1.0].map(f32::to_bits)
        );
    }

    #[test]
    fn picks_the_most_detailed_populated_level() {
        assert!(in_lowest_level(1, 0b111));
        assert!(!in_lowest_level(0b110, 0b111));
        // An empty level 0 makes level 1 the most detailed one.
        assert!(in_lowest_level(0b010, 0b110));
        assert!(!in_lowest_level(0b100, 0b110));
        assert!(in_lowest_level(255, 255));
    }
}
