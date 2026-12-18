//! Vertex attribute unpacking and per-draw-call mesh extraction.
use std::collections::HashMap;

use crate::{Kv3Value, Result, bc6h::half_to_f32};

use super::{
    super::{invalid, text},
    Draw, Skinning,
    buffers::{Buffer, Input, Stored, binding, load},
    flag, tangent_frame,
};

// DXGI formats observed for these semantics in the shipped maps.
const R32G32B32A32_FLOAT: u64 = 2;
const R32G32B32_FLOAT: u64 = 6;
const R32G32_FLOAT: u64 = 16;
const R32_FLOAT: u64 = 41;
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

    /// The authored tangent with its bitangent sign in `w`: an explicit `TANGENT`
    /// stream, else the frame packed into a compressed NORMAL (VRF
    /// `GetNormalTangentArray`). `None` for full float normals, which carry none.
    fn tangent(self, vertex: usize) -> Result<Option<[f32; 4]>> {
        Ok(match self.format {
            R32G32B32A32_FLOAT => {
                let bytes: [u8; 16] = self.buffer.element(vertex, self.offset)?;
                let tangent: [f32; 4] = std::array::from_fn(|axis| {
                    f32::from_le_bytes(bytes[axis * 4..][..4].try_into().expect("four bytes"))
                });
                tangent
                    .iter()
                    .all(|value| value.is_finite())
                    .then_some(tangent)
            }
            R32_UINT => {
                let packed = u32::from_le_bytes(self.bytes4(vertex)?);
                Some(tangent_frame::r32_uint_frame(packed).1)
            }
            R8G8B8A8_UNORM => Some(tangent_frame::rgba8_tangent(self.bytes4(vertex)?)),
            _ => None,
        })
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
    sss_curvature: Option<Attribute>,
    lightmap_uv: Option<Attribute>,
    paint: Option<Attribute>,
    color: Option<Attribute>,
    joints: Option<Attribute>,
    weights: Option<Attribute>,
    tangent: Option<Attribute>,
}

/// Whether an input layout field is the painted blend weights or the painted
/// colour, as `(paint, colour)`.
pub(in crate::map_render) fn painted(semantic: &str, index: u64, format: u64) -> (bool, bool) {
    let bytes = format == R8G8B8A8_UNORM;
    (
        bytes && index == PAINT_SET && semantic.eq_ignore_ascii_case("TEXCOORD"),
        bytes && index == 0 && semantic.eq_ignore_ascii_case("COLOR"),
    )
}

/// The buffers of one embedded mesh, each decoded once and only if drawn from.
pub(super) struct Buffers<'a> {
    vertex_records: Vec<Stored<'a>>,
    index_records: Vec<Stored<'a>>,
    vertex: HashMap<usize, Buffer<'a>>,
    index: HashMap<usize, Buffer<'a>>,
}

impl<'a> Buffers<'a> {
    pub(super) fn new(vertex_records: Vec<Stored<'a>>, index_records: Vec<Stored<'a>>) -> Self {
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
        let mut sss_curvature = None;
        let mut lightmap_uv = None;
        let mut paint = None;
        let mut color = None;
        let mut joints = None;
        let mut weights = None;
        let mut tangent = None;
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
                } else if index == 2
                    && format == R32_FLOAT
                    && semantic.eq_ignore_ascii_case("TEXCOORD")
                {
                    &mut sss_curvature
                } else if index == LIGHTMAP_SET && semantic.eq_ignore_ascii_case("TEXCOORD") {
                    &mut lightmap_uv
                } else if index == 0 && semantic.eq_ignore_ascii_case("BLENDINDICES") {
                    &mut joints
                } else if index == 0 && semantic.eq_ignore_ascii_case("BLENDWEIGHT") {
                    &mut weights
                } else if index == 0 && semantic.eq_ignore_ascii_case("TANGENT") {
                    &mut tangent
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
            sss_curvature,
            lightmap_uv: lightmap_uv.filter(|attribute| attribute.format == R16G16_UNORM),
            paint,
            color,
            joints,
            weights,
            tangent: tangent.filter(|attribute| attribute.format == R32G32B32A32_FLOAT),
        })
    }

    pub(super) fn draw(&mut self, call: &Kv3Value, skinning: Skinning) -> Result<Draw> {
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
            sss_curvature,
            lightmap_uv,
            paint,
            color,
            joints,
            weights,
            tangent,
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
        let tangent = tangent
            .map(reader)
            .or_else(|| normal.filter(|normal| normal.format != R32G32B32_FLOAT));
        let [uv, second_uv, lightmap_uv, paint, color, joints, weights] =
            [uv, second_uv, lightmap_uv, paint, color, joints, weights]
                .map(|attr| attr.map(reader));
        let sss_curvature = match skinning {
            Skinning::Read => sss_curvature.map(reader),
            Skinning::Ignored => None,
        };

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
            tangents: Vec::new(),
            uvs: Vec::new(),
            has_uv: uv.is_some(),
            second_uvs: Vec::new(),
            sss_curvatures: Vec::new(),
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
                if let Some(tangent) = tangent {
                    draw.tangents
                        .push(tangent.tangent(vertex)?.unwrap_or_default());
                }
                let coordinate = uv.map(|uv| uv.uv(vertex)).transpose()?;
                draw.uvs.push(coordinate.unwrap_or_default());
                if let Some(second_uv) = second_uv {
                    draw.second_uvs.push(second_uv.uv(vertex)?);
                }
                if let Some(sss_curvature) = sss_curvature {
                    let value = f32::from_le_bytes(sss_curvature.bytes4(vertex)?);
                    if !value.is_finite() {
                        return Err(invalid("non-finite SSS vertex curvature"));
                    }
                    draw.sss_curvatures.push(value);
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
mod tests;
