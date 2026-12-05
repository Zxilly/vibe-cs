//! Vertex streams a world node binds to single draw calls of its scene objects,
//! such as paint a map author applied to one placement, or the light the
//! baker left in each vertex. Each replaces the model's stream of the same
//! semantic.
//!
//! Follows `ValveResourceFormat` `WorldNode.cs` and `WorldNodeLoader.cs`,
//! revision de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use std::{
    borrow::Cow,
    collections::{HashMap, hash_map::Entry},
    rc::Rc,
};

use super::{
    invalid, items,
    model::{Draw, Model, lighting_stream, painted, semantic, vertex_lighting},
};
use crate::{Kv3Value, Result};

/// One stream, reduced to the semantics that are read.
#[derive(Debug, Default)]
struct Elements {
    count: usize,
    paint: Option<Vec<[u8; 4]>>,
    colors: Option<Vec<[u8; 4]>>,
    lighting: Option<Vec<[u8; 4]>>,
}

/// A stream bound to one draw call of one scene object.
#[derive(Debug)]
pub(super) struct Override {
    mesh: u64,
    draw: u64,
    /// The draw takes its light from the stream.
    lighting: bool,
    /// `None` when the binding starts inside the stream, which is not read.
    elements: Option<Rc<Elements>>,
}

/// What became of the overrides of a placed scene object.
#[derive(Debug, Default)]
pub(super) struct Tally {
    pub(super) applied: usize,
    /// Painted on a model whose draw call now has another vertex count.
    pub(super) mismatched: usize,
    /// For a draw call that is not read.
    pub(super) unmatched: usize,
}

/// The overrides of a world node by scene object.
pub(super) fn overrides(node: &Kv3Value) -> Result<HashMap<u64, Vec<Override>>> {
    let streams = items(node, "m_extraVertexStreams")?;
    let mut read = HashMap::<usize, Rc<Elements>>::new();
    let mut overrides = HashMap::<u64, Vec<Override>>::new();
    for entry in items(node, "m_extraVertexStreamOverrides")? {
        let binding = entry.field("m_extraBufferBinding")?;
        let offset = binding
            .get("m_nBindOffsetBytes")
            .map_or(Ok(0), Kv3Value::unsigned)?;
        let elements = if offset == 0 {
            let handle = binding.field("m_hBuffer")?.index()?;
            let elements = match read.entry(handle) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let stream = streams
                        .get(handle)
                        .ok_or_else(|| invalid("extra vertex stream index"))?;
                    entry.insert(Rc::new(elements(stream)?))
                }
            };
            Some(Rc::clone(elements))
        } else {
            None
        };
        overrides
            .entry(entry.field("m_nSceneObjectIndex")?.unsigned()?)
            .or_default()
            .push(Override {
                mesh: entry.field("m_nSubSceneObject")?.unsigned()?,
                draw: entry.field("m_nDrawCallIndex")?.unsigned()?,
                lighting: vertex_lighting(entry.get("m_nAdditionalMeshDrawPrimitiveFlags"))?,
                elements,
            });
    }
    Ok(overrides)
}

/// The data of a stream lies in the node itself, as bytes or as a list of them.
fn elements(stream: &Kv3Value) -> Result<Elements> {
    let count = stream.field("m_nElementCount")?.index()?;
    let stride = stream.field("m_nElementSizeInBytes")?.index()?;
    let data = match stream.field("m_pData")? {
        Kv3Value::Blob(bytes) => Cow::Borrowed(bytes.as_slice()),
        list => Cow::Owned(
            list.array()?
                .iter()
                .map(|byte| {
                    u8::try_from(byte.unsigned()?).map_err(|_| invalid("extra stream byte"))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
    };
    if count.checked_mul(stride) != Some(data.len()) {
        return Err(invalid("extra vertex stream length"));
    }
    let mut elements = Elements {
        count,
        ..Elements::default()
    };
    for field in items(stream, "m_inputLayoutFields")? {
        let (semantic, index, format) = (
            semantic(field)?,
            field.field("m_nSemanticIndex")?.unsigned()?,
            field.field("m_Format")?.unsigned()?,
        );
        let (paint, color) = painted(semantic, index, format);
        let lighting = lighting_stream(semantic, index, format);
        if !paint && !color && !lighting {
            continue;
        }
        let offset = field.field("m_nOffset")?.index()?;
        if offset.checked_add(4).is_none_or(|end| end > stride) {
            return Err(invalid("extra vertex stream attribute"));
        }
        let values = data
            .chunks_exact(stride)
            .map(|element| std::array::from_fn(|i| element[offset + i]))
            .collect();
        if paint {
            elements.paint = Some(values);
        } else if color {
            elements.colors = Some(values);
        } else {
            elements.lighting = Some(values);
        }
    }
    Ok(elements)
}

/// Count what each override of a scene object meets in its model, `None` when
/// the model is not installed.
pub(super) fn tally(overrides: &[Override], model: Option<&Model>, tally: &mut Tally) {
    for entry in overrides {
        let draw = model.and_then(|model| {
            let mesh = model
                .meshes
                .iter()
                .find(|mesh| mesh.index as u64 == entry.mesh)?;
            mesh.draws.get(usize::try_from(entry.draw).ok()?)
        });
        match (draw, &entry.elements) {
            (Some(draw), Some(elements)) if draw.vertex_count == elements.count => {
                tally.applied += 1;
            }
            (Some(_), Some(_)) => tally.mismatched += 1,
            _ => tally.unmatched += 1,
        }
    }
}

/// The painted streams of one draw call as placed: the model's, unless an
/// override replaces them. Empty means the draw has none.
pub(super) struct Painted<'a> {
    pub(super) paint: Cow<'a, [[u8; 4]]>,
    pub(super) colors: Cow<'a, [[u8; 4]]>,
    /// The baked light of each vertex in the scene format's light bytes
    /// ([`baked_light`]): the model's when its draw is lit from a stream, or an
    /// override's. Empty when the draw has none.
    pub(super) lighting: Vec<[u8; 4]>,
    /// An override marked its stream as the draw's light, which then wins over
    /// the lightmap too (`RenderableMesh.UseBakedLightingFromVertexStream`).
    pub(super) forced: bool,
}

impl<'a> Painted<'a> {
    pub(super) fn of(draw: &'a Draw) -> Self {
        Self {
            paint: Cow::Borrowed(&draw.paint),
            colors: Cow::Borrowed(&draw.colors),
            lighting: draw.lighting.iter().copied().map(baked_light).collect(),
            forced: false,
        }
    }

    pub(super) fn replaced(
        draw: &'a Draw,
        overrides: &[Override],
        mesh: usize,
        ordinal: usize,
    ) -> Self {
        let mut painted = Self::of(draw);
        for entry in overrides {
            let Some(elements) = &entry.elements else {
                continue;
            };
            if entry.mesh != mesh as u64
                || entry.draw != ordinal as u64
                || elements.count != draw.vertex_count
            {
                continue;
            }
            // Element i belongs to index value i, all below the vertex count.
            let pick = |values: &[[u8; 4]]| {
                draw.sources
                    .iter()
                    .map(|&index| values[index as usize])
                    .collect::<Vec<_>>()
            };
            if let Some(values) = &elements.paint {
                painted.paint = Cow::Owned(pick(values));
            }
            if let Some(values) = &elements.colors {
                painted.colors = Cow::Owned(pick(values));
            }
            if let Some(values) = elements
                .lighting
                .as_ref()
                .filter(|_| entry.lighting || draw.stream_lit)
            {
                painted.lighting = pick(values).into_iter().map(baked_light).collect();
                painted.forced |= entry.lighting;
            }
        }
        painted
    }
}

/// A baked light byte quad as the game stores it, irradiance
/// `(rgb / 255 * 6 * a / 255)^2`, in the scene format's, `(rgb / 255)^2 * 4`.
/// The sun's share is whole: the game samples no baked shadows for a draw lit
/// from a stream (`SampleBakedLightShadows` in `lighting.slang`).
pub(super) fn baked_light([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    // sqrt(E / 4) * 255 = rgb * a * 3 / 255.
    let byte = |value: u8| {
        u8::try_from((u32::from(value) * u32::from(a) * 3 + 127) / 255).unwrap_or(u8::MAX)
    };
    [byte(r), byte(g), byte(b), u8::MAX]
}
