//! The LOD 0 triangle draws of a compiled model, reduced to positions, normals,
//! the two texture coordinate sets a material samples, the painted blend
//! weights and colours, the lightmap coordinates of draws that have them, and
//! the baked light of draws lit from a vertex stream. Newer models
//! describe their buffers in KV3, older ones in a binary block
//! ([`vbib`](super::vbib)).
//!
//! Layout follows `ValveResourceFormat` `Model.cs`, `ModelLodInfo.cs`,
//! `VBIB.cs` and `GltfModelExporter.Mesh.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::HashMap;

use super::{MAX_TRIANGLES, invalid, items, pose::Rig, text, too_many_triangles, vbib};
use crate::{
    Kv3Value, Resource, Result,
    bc6h::half_to_f32,
    decode_kv3,
    material::linear_to_srgb,
    meshopt::{decode_meshopt_index_buffer, decode_meshopt_vertex_buffer},
};

// DXGI formats observed for these semantics in the shipped maps, and those
// `ValveResourceFormat` `VBIB.cs` decodes for them.
const R32G32B32_FLOAT: u64 = 6;
const R32G32_FLOAT: u64 = 16;
const R32_UINT: u64 = 42;
const R16G16_FLOAT: u64 = 34;
const R16G16_UNORM: u64 = 35;
const R16G16_SNORM: u64 = 37;
const R8G8B8A8_UNORM: u64 = 28;
// The coordinate set the light baker writes.
const LIGHTMAP_SET: u64 = 3;
// Vertex paint for blend weights and water, despite the semantic.
const PAINT_SET: u64 = 4;

// The largest decoded buffer in the shipped maps is a few MiB.
const MAX_BUFFER_BYTES: usize = 64 * 1024 * 1024;

/// Where a model's blocks come from: a parsed resource, or a test fixture.
pub(super) trait ModelBlocks {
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
pub(super) struct Model {
    /// Meshes of the most detailed level the model populates.
    pub(super) meshes: Vec<Mesh>,
    /// Skins by name; the first is what the draw calls themselves name.
    pub(super) material_groups: Vec<(String, Vec<String>)>,
    /// What poses the skinned meshes, when the model has animations of its own.
    pub(super) rig: Option<Rig>,
}

#[derive(Debug)]
pub(super) struct Mesh {
    /// Index that LOD masks and material overrides refer to.
    pub(super) index: usize,
    /// Its vertices name bones, so an animation of the model moves them.
    pub(super) skinned: bool,
    /// Part of the mesh groups that show unless an entity chooses others.
    pub(super) shown: bool,
    /// Draw calls of all the mesh's scene objects, in the order that aggregate
    /// fragments and material overrides count them.
    pub(super) draws: Vec<Draw>,
}

#[derive(Debug)]
pub(super) struct Draw {
    pub(super) material: String,
    /// sRGB colour and linear alpha.
    pub(super) tint: [f32; 4],
    /// Only the vertices the indices reach, in model space.
    pub(super) positions: Vec<[f32; 3]>,
    /// Parallel to `positions`, unit length in model space; empty when the
    /// draw binds no normal in a layout that is read, or one that is no
    /// direction.
    pub(super) normals: Vec<[f32; 3]>,
    /// Parallel to `positions`; zero when the draw binds no base coordinate.
    pub(super) uvs: Vec<[f32; 2]>,
    pub(super) has_uv: bool,
    /// Parallel to `positions`, or empty when the draw binds no second set.
    pub(super) second_uvs: Vec<[f32; 2]>,
    /// Parallel to `positions` and as stored, unsigned normalised; empty when
    /// the draw is not lightmapped.
    pub(super) lightmap_uvs: Vec<[u16; 2]>,
    /// The draw says it is lightmapped but has no coordinates to show for it.
    pub(super) unread_lightmap_uvs: bool,
    /// Parallel to `positions`, or empty when the draw binds none.
    pub(super) paint: Vec<[u8; 4]>,
    pub(super) colors: Vec<[u8; 4]>,
    /// The draw takes its light from a vertex stream, its own or one a world
    /// node binds to it ([`streams`](super::streams)), unless it is
    /// lightmapped.
    pub(super) stream_lit: bool,
    /// Parallel to `positions` and as stored (`vPerVertexLighting`), or empty
    /// unless the draw is `stream_lit` and binds one itself.
    pub(super) lighting: Vec<[u8; 4]>,
    /// The index value each vertex was read at, which a stream that replaces
    /// one of the above is addressed by.
    pub(super) sources: Vec<u32>,
    /// Vertices the draw call declares, referenced or not.
    pub(super) vertex_count: usize,
    pub(super) triangles: Vec<[u32; 3]>,
}

impl Model {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let data = decode_kv3(resource.required(*b"DATA")?.data)?;
        let control = resource
            .unique(*b"CTRL")?
            .map(|block| decode_kv3(block.data))
            .transpose()?;
        let mut model = Self::read(&data, control.as_ref(), &resource)?;
        if model.meshes.iter().any(|mesh| mesh.skinned) {
            model.rig = Rig::read(&data, &resource);
        }
        Ok(model)
    }

    pub(super) fn read(
        data: &Kv3Value,
        control: Option<&Kv3Value>,
        blocks: &impl ModelBlocks,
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
        let mut model = Self::default();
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
                .map(|call| buffers.draw(call))
                .collect::<Result<Vec<_>>>()?;
            let shown = group_masks
                .get(index)
                .zip(default_groups)
                .is_none_or(|(&mask, default)| mask & default != 0);
            model.meshes.push(Mesh {
                index,
                skinned,
                shown,
                draws,
            });
        }
        Ok(model)
    }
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
struct Buffer {
    bytes: Vec<u8>,
    count: usize,
    stride: usize,
}

impl Buffer {
    fn read(stored: &Stored<'_>, vertices: bool) -> Result<Self> {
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
                decode(block, count, stride)?
            }
            // Stored bytes past the elements are padding, as VRF `VBIB.cs` reads them.
            Packing::Raw if block.len() >= length => block[..length].to_vec(),
            Packing::Raw => {
                return Err(invalid(format!(
                    "raw mesh buffer holds {} bytes, needs at least {length}",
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

    fn position(&self, attribute: Attribute, vertex: usize) -> Result<[f32; 3]> {
        let bytes: [u8; 12] = self.element(vertex, attribute.offset)?;
        let point = std::array::from_fn(|axis| {
            f32::from_le_bytes(bytes[axis * 4..][..4].try_into().expect("four bytes"))
        });
        if point.iter().any(|value: &f32| !value.is_finite()) {
            return Err(invalid("non-finite vertex position"));
        }
        Ok(point)
    }

    fn uv(&self, attribute: Attribute, vertex: usize) -> Result<[f32; 2]> {
        let uv = match attribute.format {
            R32G32_FLOAT => {
                let bytes: [u8; 8] = self.element(vertex, attribute.offset)?;
                [0, 4].map(|at| f32::from_le_bytes(bytes[at..][..4].try_into().expect("four")))
            }
            R16G16_FLOAT | R16G16_SNORM | R16G16_UNORM => {
                let bytes: [u8; 4] = self.element(vertex, attribute.offset)?;
                [[bytes[0], bytes[1]], [bytes[2], bytes[3]]].map(|pair| match attribute.format {
                    R16G16_FLOAT => half_to_f32(u16::from_le_bytes(pair)),
                    R16G16_SNORM => f32::from(i16::from_le_bytes(pair)) / 32767.0,
                    _ => f32::from(u16::from_le_bytes(pair)) / 65535.0,
                })
            }
            format => return Err(invalid(format!("TEXCOORD format {format}"))),
        };
        // A stray non-finite coordinate only smears one triangle's texture.
        Ok(uv.map(|value| if value.is_finite() { value } else { 0.0 }))
    }

    /// A unit normal in one of the layouts `attributes` keeps, `None`
    /// where three stored floats are no direction.
    fn normal(&self, attribute: Attribute, vertex: usize) -> Result<Option<[f32; 3]>> {
        Ok(match attribute.format {
            R32G32B32_FLOAT => {
                let bytes: [u8; 12] = self.element(vertex, attribute.offset)?;
                let normal: [f32; 3] = std::array::from_fn(|axis| {
                    f32::from_le_bytes(bytes[axis * 4..][..4].try_into().expect("four bytes"))
                });
                let length = normal.iter().map(|part| part * part).sum::<f32>().sqrt();
                (length.is_finite() && length > 1e-6).then(|| normal.map(|part| part / length))
            }
            R32_UINT => Some(normal_tangent_2(u32::from_le_bytes(
                self.element(vertex, attribute.offset)?,
            ))),
            _ => {
                let [x, y, ..] = self.bytes4(attribute, vertex)?;
                Some(normal_1(x, y))
            }
        })
    }

    fn bytes4(&self, attribute: Attribute, vertex: usize) -> Result<[u8; 4]> {
        self.element(vertex, attribute.offset)
    }

    fn lightmap_uv(&self, attribute: Attribute, vertex: usize) -> Result<[u16; 2]> {
        let bytes: [u8; 4] = self.element(vertex, attribute.offset)?;
        Ok([[bytes[0], bytes[1]], [bytes[2], bytes[3]]].map(u16::from_le_bytes))
    }
}

#[derive(Clone, Copy)]
struct Attribute {
    buffer: usize,
    offset: usize,
    format: u64,
}

struct Attributes {
    position: Attribute,
    normal: Option<Attribute>,
    uv: Option<Attribute>,
    second_uv: Option<Attribute>,
    lightmap_uv: Option<Attribute>,
    paint: Option<Attribute>,
    color: Option<Attribute>,
    lighting: Option<Attribute>,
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

/// Whether an input layout field is the baked light of each vertex
/// (`vPerVertexLighting`).
pub(super) fn lighting_stream(semantic: &str, index: u64, format: u64) -> bool {
    format == R8G8B8A8_UNORM && index == 1 && semantic.eq_ignore_ascii_case("COLOR")
}

/// Whether draw flags, a number or their names, say the light comes from a
/// vertex stream (`Mesh.HasVertexLightingFlag`).
pub(super) fn vertex_lighting(flags: Option<&Kv3Value>) -> Result<bool> {
    const FROM_VERTEX_STREAM: i64 = 0x10;
    Ok(match flags {
        None => false,
        Some(Kv3Value::String(names)) => {
            names.contains("MESH_DRAW_FLAGS_USE_COMPRESSED_PER_VERTEX_LIGHTING")
        }
        Some(flags) => flags.integer()? & FROM_VERTEX_STREAM != 0,
    })
}

/// The buffers of one embedded mesh, each decoded once and only if drawn from.
struct Buffers<'a> {
    vertex_records: Vec<Stored<'a>>,
    index_records: Vec<Stored<'a>>,
    vertex: HashMap<usize, Buffer>,
    index: HashMap<usize, Buffer>,
}

fn load<'map>(
    cache: &'map mut HashMap<usize, Buffer>,
    records: &[Stored<'_>],
    handle: usize,
    vertices: bool,
) -> Result<&'map Buffer> {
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

    fn vertex(&mut self, handle: usize) -> Result<&Buffer> {
        load(&mut self.vertex, &self.vertex_records, handle, true)
    }

    /// Position and texture coordinates, wherever in the draw call's streams
    /// they live; the baked light of each vertex only when `stream_lit`.
    fn attributes(&mut self, call: &Kv3Value, stream_lit: bool) -> Result<Attributes> {
        let mut position = None;
        let mut normal = None;
        let mut uv = None;
        let mut second_uv = None;
        let mut lightmap_uv = None;
        let mut paint = None;
        let mut color = None;
        let mut lighting = None;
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
                } else if stream_lit && lighting_stream(semantic, index, format) {
                    &mut lighting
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
            matches!(
                attribute.format,
                R32G32_FLOAT | R16G16_FLOAT | R16G16_SNORM | R16G16_UNORM
            )
        });
        // Without a normal it can read, a draw is lit by its face normals.
        let normal = normal.filter(|attribute| {
            matches!(
                attribute.format,
                R32G32B32_FLOAT | R8G8B8A8_UNORM | R32_UINT
            )
        });
        Ok(Attributes {
            position,
            normal,
            uv,
            second_uv,
            lightmap_uv: lightmap_uv.filter(|attribute| attribute.format == R16G16_UNORM),
            paint,
            color,
            lighting,
        })
    }

    fn draw(&mut self, call: &Kv3Value) -> Result<Draw> {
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

        // `Mesh.HasBakedLightingFromVertexStream`.
        let stream_lit = if call.get("m_bHasBakedLightingFromVertexStream").is_some() {
            flag(call, "m_bHasBakedLightingFromVertexStream")?
        } else {
            vertex_lighting(call.get("m_nFlags"))?
        };
        let Attributes {
            position,
            normal,
            uv,
            second_uv,
            lightmap_uv,
            paint,
            color,
            lighting,
        } = self.attributes(call, stream_lit)?;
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
        let indices = indices.bytes[range]
            .chunks_exact(width)
            .map(|bytes| {
                let mut wide = [0; 4];
                wide[..width].copy_from_slice(bytes);
                u32::from_le_bytes(wide) as usize
            })
            .collect::<Vec<_>>();

        // Declared vertex ranges of different draws overlap heavily, so only
        // the referenced vertices are copied out. The range itself must lie
        // inside the position buffer, which also bounds the remap table.
        let available = self.vertex(position.buffer)?.count;
        if base
            .checked_add(vertex_count)
            .is_none_or(|end| end > available)
        {
            return Err(invalid("draw call vertex range"));
        }
        // `attributes` decoded every bound buffer.
        let bound = |attribute: Attribute| (&self.vertex[&attribute.buffer], attribute);
        let (positions, position) = bound(position);
        let [normal, uv, second_uv, lightmap_uv, paint, color, lighting] =
            [normal, uv, second_uv, lightmap_uv, paint, color, lighting]
                .map(|attribute| attribute.map(bound));
        let mut directions = normal.is_some();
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
            stream_lit,
            lighting: Vec::new(),
            sources: Vec::new(),
            vertex_count,
            triangles: Vec::with_capacity(count / 3),
        };
        let mut corners = [0; 3];
        for (corner, &index) in indices.iter().enumerate() {
            let slot = remap
                .get_mut(index)
                .ok_or_else(|| invalid("index outside the draw call's vertices"))?;
            if *slot == u32::MAX {
                *slot = u32::try_from(draw.positions.len())
                    .map_err(|_| invalid("draw call vertex count"))?;
                let vertex = base + index;
                draw.positions.push(positions.position(position, vertex)?);
                if let Some((buffer, normal)) = normal.filter(|_| directions) {
                    match buffer.normal(normal, vertex)? {
                        Some(normal) => draw.normals.push(normal),
                        None => directions = false,
                    }
                }
                let coordinate = uv.map(|(buffer, uv)| buffer.uv(uv, vertex)).transpose()?;
                draw.uvs.push(coordinate.unwrap_or_default());
                if let Some((buffer, second_uv)) = second_uv {
                    draw.second_uvs.push(buffer.uv(second_uv, vertex)?);
                }
                if let Some((buffer, lightmap_uv)) = lightmap_uv {
                    draw.lightmap_uvs
                        .push(buffer.lightmap_uv(lightmap_uv, vertex)?);
                }
                if let Some((buffer, paint)) = paint {
                    draw.paint.push(buffer.bytes4(paint, vertex)?);
                }
                if let Some((buffer, color)) = color {
                    draw.colors.push(buffer.bytes4(color, vertex)?);
                }
                if let Some((buffer, lighting)) = lighting {
                    draw.lighting.push(buffer.bytes4(lighting, vertex)?);
                }
                draw.sources
                    .push(u32::try_from(index).map_err(|_| invalid("draw call vertex index"))?);
            }
            corners[corner % 3] = *slot;
            if corner % 3 == 2 {
                draw.triangles.push(corners);
            }
        }
        if !directions {
            draw.normals = Vec::new();
        }
        Ok(draw)
    }
}

/// A version 1 compressed normal from the first two bytes of its `R8G8B8A8`
/// frame: the signs of z and of the bitangent in the top bits, those of x and
/// y next, and `|x|`, `|y|` in six bits each, `|z| = 1 - |x| - |y|` before
/// normalising. Ported from VRF `VBIB.cs` `DecompressNormal`.
fn normal_1(x: u8, y: u8) -> [f32; 3] {
    let (x, y) = (f32::from(x) - 128.0, f32::from(y) - 128.0);
    let z_sign = if x < 0.0 { -1.0 } else { 1.0 };
    let t_sign = if y < 0.0 { -1.0 } else { 1.0 };
    // 0..=127, then -64..=63.
    let x = x * z_sign - f32::from(u8::from(x < 0.0)) - 64.0;
    let y = y * t_sign - f32::from(u8::from(y < 0.0)) - 64.0;
    let x_sign = if x < 0.0 { -1.0 } else { 1.0 };
    let y_sign = if y < 0.0 { -1.0 } else { 1.0 };
    let x = (x * x_sign - f32::from(u8::from(x < 0.0))) / 63.0;
    let y = (y * y_sign - f32::from(u8::from(y < 0.0))) / 63.0;
    let z = 1.0 - x - y;
    let length = (x * x + y * y + z * z).sqrt();
    [x * x_sign, y * y_sign, z * z_sign].map(|part| part / length)
}

/// A version 2 compressed normal, the CS2 layout: bits 12-21 and 22-31 hold x
/// and y of an octahedral encoding, the rest the tangent's rotation and sign.
/// Ported from VRF `VBIB.cs` `DecompressNormalTangents2`.
fn normal_tangent_2(frame: u32) -> [f32; 3] {
    #[allow(clippy::cast_precision_loss, reason = "ten bits")]
    let unpack = |shift: u32| ((frame >> shift) & 0x3ff) as f32 / 1023.0 * 2.0 - 1.0;
    let (mut x, mut y) = (unpack(12), unpack(22));
    let z = 1.0 - x.abs() - y.abs();
    // Where z is negative, x and y were pushed outwards by as much.
    let fold = (-z).clamp(0.0, 1.0);
    x += if x >= 0.0 { -fold } else { fold };
    y += if y >= 0.0 { -fold } else { fold };
    let length = (x * x + y * y + z * z).sqrt();
    [x, y, z].map(|part| part / length)
}

#[cfg(test)]
mod tests;
