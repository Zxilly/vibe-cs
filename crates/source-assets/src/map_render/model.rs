//! The LOD 0 triangle draws of a compiled model, reduced to positions and the
//! two texture coordinate sets a base colour can be laid out on.
//!
//! Layout follows `ValveResourceFormat` `Model.cs`, `ModelLodInfo.cs`,
//! `VBIB.cs` and `GltfModelExporter.Mesh.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::collections::HashMap;

use super::{MAX_TRIANGLES, invalid, items, text, too_many_triangles};
use crate::{
    Kv3Value, Resource, Result, SourceAssetError, decode_kv3,
    meshopt::{decode_meshopt_index_buffer, decode_meshopt_vertex_buffer},
};

// DXGI formats observed for these two semantics in the shipped maps.
const R32G32B32_FLOAT: u64 = 6;
const R32G32_FLOAT: u64 = 16;
const R16G16_FLOAT: u64 = 34;
const R16G16_SNORM: u64 = 37;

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
    /// Set when meshes use buffer encodings that are not read (see
    /// [`ModelSkip::LegacyBuffers`](super::ModelSkip::LegacyBuffers)); holds the
    /// LOD 0 triangles thereby missing from one placement.
    pub(super) unread_triangles: Option<u64>,
}

#[derive(Debug)]
pub(super) struct Mesh {
    /// Index that LOD masks and material overrides refer to.
    pub(super) index: usize,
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
    /// Parallel to `positions`; zero when the draw binds no base coordinate.
    pub(super) uvs: Vec<[f32; 2]>,
    pub(super) has_uv: bool,
    /// Parallel to `positions`, or empty when the draw binds no second set.
    pub(super) second_uvs: Vec<[f32; 2]>,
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
        Self::read(&data, control.as_ref(), &resource)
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
            let triangles = calls.iter().try_fold(0_u64, |sum, call| {
                let indices = call.field("m_nIndexCount")?.unsigned()?;
                Ok::<_, SourceAssetError>(sum.saturating_add(indices / 3))
            })?;
            if binary || uses_version_0(mesh, blocks)? {
                let unread = model.unread_triangles.get_or_insert(0);
                *unread = unread.saturating_add(triangles);
                continue;
            }
            decoded_triangles = decoded_triangles.saturating_add(triangles);
            if decoded_triangles > MAX_TRIANGLES as u64 {
                return Err(too_many_triangles(decoded_triangles));
            }
            let mut buffers = Buffers::new(mesh, blocks)?;
            let draws = calls
                .into_iter()
                .map(|call| buffers.draw(call))
                .collect::<Result<Vec<_>>>()?;
            model.meshes.push(Mesh { index, draws });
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

/// Some older models keep the current layout but hold version 0 meshopt
/// streams. Any other unexpected stream stays an error when it is decoded.
fn uses_version_0(mesh: &Kv3Value, blocks: &impl ModelBlocks) -> Result<bool> {
    for (list, header) in [("m_vertexBuffers", 0xa0), ("m_indexBuffers", 0xe0)] {
        for record in items(mesh, list)? {
            if flag(record, "m_bMeshoptCompressed")?
                && blocks
                    .bytes(record.field("m_nBlockIndex")?.index()?)?
                    .first()
                    == Some(&header)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A boolean member, false when absent.
fn flag(record: &Kv3Value, name: &str) -> Result<bool> {
    record.get(name).map_or(Ok(false), Kv3Value::boolean)
}

struct Buffer<'a> {
    record: &'a Kv3Value,
    bytes: Vec<u8>,
    count: usize,
    stride: usize,
}

impl<'a> Buffer<'a> {
    fn read(record: &'a Kv3Value, blocks: &impl ModelBlocks, vertices: bool) -> Result<Self> {
        let count = record.field("m_nElementCount")?.index()?;
        let stride = record.field("m_nElementSizeInBytes")?.index()?;
        // The byte length bounds the element count only when elements have one.
        if stride == 0 {
            return Err(invalid("mesh buffer with empty elements"));
        }
        let length = count
            .checked_mul(stride)
            .filter(|&length| length <= MAX_BUFFER_BYTES)
            .ok_or_else(|| invalid(format!("mesh buffer of {count} x {stride} bytes")))?;
        // No shipped map uses either wrapping, so neither is guessed at.
        for unsupported in ["m_bCompressedZSTD", "m_bMeshoptIndexSequence"] {
            if flag(record, unsupported)? {
                return Err(invalid(format!("unsupported mesh buffer: {unsupported}")));
            }
        }
        let block = blocks.bytes(record.field("m_nBlockIndex")?.index()?)?;
        let bytes = if flag(record, "m_bMeshoptCompressed")? {
            let decode = if vertices {
                decode_meshopt_vertex_buffer
            } else {
                decode_meshopt_index_buffer
            };
            decode(block, count, stride)?
        } else if block.len() == length {
            block.to_vec()
        } else {
            return Err(invalid(format!(
                "raw mesh buffer holds {} bytes, expected {length}",
                block.len()
            )));
        };
        Ok(Self {
            record,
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

struct Attributes {
    position: Attribute,
    uv: Option<Attribute>,
    second_uv: Option<Attribute>,
}

/// The buffers of one embedded mesh, each decoded once and only if drawn from.
struct Buffers<'a, B> {
    blocks: &'a B,
    vertex_records: &'a [Kv3Value],
    index_records: &'a [Kv3Value],
    vertex: HashMap<usize, Buffer<'a>>,
    index: HashMap<usize, Buffer<'a>>,
}

fn load<'map, 'a, B: ModelBlocks>(
    cache: &'map mut HashMap<usize, Buffer<'a>>,
    records: &'a [Kv3Value],
    blocks: &B,
    handle: usize,
    vertices: bool,
) -> Result<&'map Buffer<'a>> {
    use std::collections::hash_map::Entry;
    Ok(match cache.entry(handle) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            let record = records
                .get(handle)
                .ok_or_else(|| invalid("draw call names a missing buffer"))?;
            entry.insert(Buffer::read(record, blocks, vertices)?)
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

impl<'a, B: ModelBlocks> Buffers<'a, B> {
    fn new(mesh: &'a Kv3Value, blocks: &'a B) -> Result<Self> {
        Ok(Self {
            blocks,
            vertex_records: mesh.field("m_vertexBuffers")?.array()?,
            index_records: mesh.field("m_indexBuffers")?.array()?,
            vertex: HashMap::new(),
            index: HashMap::new(),
        })
    }

    fn vertex(&mut self, handle: usize) -> Result<&Buffer<'a>> {
        load(
            &mut self.vertex,
            self.vertex_records,
            self.blocks,
            handle,
            true,
        )
    }

    /// Position and texture coordinates, wherever in the draw call's streams
    /// they live.
    fn attributes(&mut self, call: &Kv3Value) -> Result<Attributes> {
        let mut position = None;
        let mut uv = None;
        let mut second_uv = None;
        for stream in call.field("m_vertexBuffers")?.array()? {
            let handle = binding(stream)?;
            let record = self.vertex(handle)?.record;
            for field in items(record, "m_inputLayoutFields")? {
                let semantic = text(field, "m_pSemanticName")?;
                let index = field.field("m_nSemanticIndex")?.unsigned()?;
                let slot = if index == 0 && semantic.eq_ignore_ascii_case("POSITION") {
                    &mut position
                } else if index == 0 && semantic.eq_ignore_ascii_case("TEXCOORD") {
                    &mut uv
                } else if index == 1 && semantic.eq_ignore_ascii_case("TEXCOORD") {
                    &mut second_uv
                } else {
                    continue;
                };
                slot.get_or_insert(Attribute {
                    buffer: handle,
                    offset: field.field("m_nOffset")?.index()?,
                    format: field.field("m_Format")?.unsigned()?,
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
            uv,
            second_uv,
        })
    }

    fn position(&mut self, attribute: Attribute, vertex: usize) -> Result<[f32; 3]> {
        let bytes: [u8; 12] = self
            .vertex(attribute.buffer)?
            .element(vertex, attribute.offset)?;
        let point = std::array::from_fn(|axis| {
            f32::from_le_bytes(bytes[axis * 4..][..4].try_into().expect("four bytes"))
        });
        if point.iter().any(|value: &f32| !value.is_finite()) {
            return Err(invalid("non-finite vertex position"));
        }
        Ok(point)
    }

    fn uv(&mut self, attribute: Attribute, vertex: usize) -> Result<[f32; 2]> {
        let buffer = self.vertex(attribute.buffer)?;
        let uv = match attribute.format {
            R32G32_FLOAT => {
                let bytes: [u8; 8] = buffer.element(vertex, attribute.offset)?;
                [0, 4].map(|at| f32::from_le_bytes(bytes[at..][..4].try_into().expect("four")))
            }
            R16G16_FLOAT | R16G16_SNORM => {
                let bytes: [u8; 4] = buffer.element(vertex, attribute.offset)?;
                [[bytes[0], bytes[1]], [bytes[2], bytes[3]]].map(|pair| {
                    if attribute.format == R16G16_FLOAT {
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

        let Attributes {
            position,
            uv,
            second_uv,
        } = self.attributes(call)?;
        let base = call.field("m_nBaseVertex")?.index()?;
        let vertex_count = call.field("m_nVertexCount")?.index()?;
        let start = call.field("m_nStartIndex")?.index()?;
        let count = call.field("m_nIndexCount")?.index()?;
        let handle = binding(call.field("m_indexBuffer")?)?;
        let indices = load(
            &mut self.index,
            self.index_records,
            self.blocks,
            handle,
            false,
        )?;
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
        let mut remap = vec![u32::MAX; vertex_count];
        let mut draw = Draw {
            material,
            tint,
            positions: Vec::new(),
            uvs: Vec::new(),
            has_uv: uv.is_some(),
            second_uvs: Vec::new(),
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
                draw.positions.push(self.position(position, base + index)?);
                let coordinate = uv.map(|uv| self.uv(uv, base + index)).transpose()?;
                draw.uvs.push(coordinate.unwrap_or_default());
                if let Some(second_uv) = second_uv {
                    draw.second_uvs.push(self.uv(second_uv, base + index)?);
                }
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

/// IEEE 754 binary16, which stable Rust has no type for.
fn half_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from(bits >> 10) & 0x1f;
    let mantissa = u32::from(bits) & 0x3ff;
    let magnitude = match exponent {
        // Subnormal: mantissa * 2^-24.
        0 => {
            #[allow(clippy::cast_precision_loss, reason = "ten bits are exact")]
            let value = mantissa as f32 * (1.0 / 16_777_216.0);
            value.to_bits()
        }
        0x1f => 0x7f80_0000 | (mantissa << 13),
        _ => ((exponent + 112) << 23) | (mantissa << 13),
    };
    f32::from_bits(sign | magnitude)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::float_cmp, reason = "these halves are exact in f32")]
    fn widens_half_floats() {
        for (bits, value) in [
            (0x0000, 0.0),
            (0x3c00, 1.0),
            (0xc000, -2.0),
            (0x3800, 0.5),
            (0x7bff, 65504.0),
            (0x0400, 1.0 / 16384.0),
            (0x0001, 1.0 / 16_777_216.0),
            (0x7c00, f32::INFINITY),
        ] {
            assert_eq!(half_to_f32(bits), value, "{bits:#06x}");
        }
        assert!(half_to_f32(0x7e00).is_nan());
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
