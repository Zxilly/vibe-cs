//! Preparing texture coordinates for 16-bit quantisation. Coordinates matter
//! only up to whole repeats of every transform that samples them, which leaves
//! room to move far away pieces back toward the origin.
use std::{borrow::Cow, collections::BTreeMap};

use crate::{
    Result, SourceAssetError, SurfaceMaterial,
    map_scene::shading::{Affine, Blend, SurfaceLayer},
};

// Coordinates are quantised over the range a batch spans, so range costs
// precision: shipped maps hold pieces tens of thousands of repeats from the
// origin. A piece this many repeats out is moved back.
const FAR_REPEATS: f32 = 16.0;
// A piece spanning more than this many sampled repeats gets chunks of its own,
// so that it does not coarsen the rest of its batch.
const WIDE_REPEATS: f32 = 64.0;
// This far out a single precision coordinate cannot address a texel, and some
// shipped meshes hold 2^127. Such values are junk.
const JUNK_REPEATS: f32 = 1_048_576.0;
// A shift must be a multiple of the repeats that make every scaled shift whole;
// scales and rotations with no such multiple up to this leave pieces in place.
const MAX_SHIFT_MULTIPLE: u16 = 64;
// What single precision leaves of a scale such as 1.3 after multiplying by 10.
const WHOLE_TOLERANCE: f64 = 4.0e-6;

/// The linear part of a transform, by rows.
pub(super) type Matrix = [[f32; 2]; 2];

fn linear([a, b, _, c, d, _]: Affine) -> Matrix {
    [[a, b], [c, d]]
}

/// The transforms that sample the first and the second coordinate set.
pub(super) fn sampled(
    surface: &SurfaceMaterial,
    detail: &[super::Detail<String>],
) -> [Vec<Matrix>; 2] {
    let [u, v] = surface.uv_scale;
    let own = [[u, 0.0], [0.0, v]];
    let mut sets = match surface.blend.as_deref() {
        None => [vec![own], Vec::new()],
        Some(Blend::Decal { .. }) => [vec![own], vec![[[1.0, 0.0], [0.0, 1.0]]]],
        Some(Blend::Mask {
            layer1_uv,
            layer2_uv,
            mask,
            ..
        }) => [
            [*layer1_uv, *layer2_uv]
                .into_iter()
                .chain(mask.iter().map(|mask| mask.params.uv))
                .map(linear)
                .collect(),
            Vec::new(),
        ],
        Some(Blend::Height {
            layers, overlay, ..
        }) => [1, 2].map(|set| {
            layers
                .iter()
                .map(|layer| (layer.params.uv_set, layer.params.uv))
                .chain(
                    overlay
                        .iter()
                        .map(|overlay| (overlay.params.uv_set, overlay.params.uv)),
                )
                .filter(|&(used, _)| used == set)
                .map(|(_, uv)| linear(uv))
                .collect()
        }),
    };
    if let Some(layer) = &surface.two_texture {
        sets[0] = vec![linear(layer.primary_uv), linear(layer.secondary_uv)];
    }
    for (set, uv) in surface
        .surface_layers
        .iter()
        .flat_map(SurfaceLayer::coordinates)
    {
        if set > 0 {
            let sampled = &mut sets[usize::from(set - 1)];
            let transform = linear(uv);
            if !sampled.contains(&transform) {
                sampled.push(transform);
            }
        }
    }
    for detail in detail {
        if detail.uv_set > 0 {
            sets[usize::from(detail.uv_set - 1)].push(linear(detail.uv));
        }
        if detail.mask.is_some() {
            sets[usize::from(detail.mask_uv_set - 1)].push([[1.0, 0.0], [0.0, 1.0]]);
        }
    }
    sets
}

/// What the chunks of one batch are cut from.
pub(super) struct Rebased<'a> {
    /// The coordinates to quantise, one per vertex.
    pub(super) uvs: Cow<'a, [[f32; 2]]>,
    /// The same for the second set; empty when the batch has none.
    pub(super) uvs2: Cow<'a, [[f32; 2]]>,
    /// The triangles of ordinary pieces, then those of pieces that would
    /// coarsen them, grouped so that those do not coarsen each other either.
    /// Each group keeps source order and gets chunks of its own.
    pub(super) groups: Vec<Cow<'a, [[u32; 3]]>>,
}

/// The root of a vertex's connected piece, halving the path on the way.
fn root(parent: &mut [u32], mut vertex: u32) -> u32 {
    while parent[vertex as usize] != vertex {
        let next = parent[parent[vertex as usize] as usize];
        parent[vertex as usize] = next;
        vertex = next;
    }
    vertex
}

/// Prepare both coordinate sets of a batch.
///
/// A piece is the triangles that share vertices. An atlas cell is not invariant
/// under whole repeats, so an animated material's pieces stay where they are.
pub(super) fn rebase<'a>(
    transforms: &[Vec<Matrix>; 2],
    movable: bool,
    uvs: &'a [[f32; 2]],
    uvs2: &'a [[f32; 2]],
    triangles: &'a [[u32; 3]],
) -> Result<Rebased<'a>> {
    let [first, second] = transforms;
    let [first_stretch, second_stretch] = [stretch(first), stretch(second)];
    // If the whole batch is near the origin and narrow enough, so is each
    // connected piece. The original streams and triangle order are usable.
    if ordinary(uvs, first_stretch) && ordinary(uvs2, second_stretch) {
        return Ok(Rebased {
            uvs: Cow::Borrowed(uvs),
            uvs2: Cow::Borrowed(uvs2),
            groups: vec![Cow::Borrowed(triangles)],
        });
    }
    let count = u32::try_from(uvs.len())
        .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
    let mut parent = (0..count).collect::<Vec<_>>();
    for &[a, b, c] in triangles {
        let a = root(&mut parent, a);
        for other in [b, c] {
            let other = root(&mut parent, other);
            parent[other as usize] = a;
        }
    }
    let roots = (0..count)
        .map(|vertex| root(&mut parent, vertex))
        .collect::<Vec<_>>();

    // Indexed by the root of each piece.
    let mut apart = vec![false; uvs.len()];
    let uvs = Cow::Owned(move_back(
        uvs,
        &roots,
        first,
        first_stretch,
        movable,
        &mut apart,
    ));
    let uvs2 = if uvs2.is_empty() {
        Cow::Borrowed(uvs2)
    } else {
        Cow::Owned(move_back(
            uvs2,
            &roots,
            second,
            second_stretch,
            movable,
            &mut apart,
        ))
    };
    let places = places(&roots, [&uvs, &uvs2], &apart);
    if places.is_empty() {
        return Ok(Rebased {
            uvs,
            uvs2,
            groups: vec![Cow::Borrowed(triangles)],
        });
    }
    let mut ordinary = Vec::new();
    let mut others = BTreeMap::<Place, Vec<[u32; 3]>>::new();
    for &triangle in triangles {
        match places.get(&roots[triangle[0] as usize]) {
            Some(&place) => others.entry(place).or_default().push(triangle),
            None => ordinary.push(triangle),
        }
    }
    let groups = std::iter::once(ordinary)
        .chain(others.into_values())
        .map(Cow::Owned)
        .collect();
    Ok(Rebased { uvs, uvs2, groups })
}

fn ordinary(uvs: &[[f32; 2]], stretch: [f32; 2]) -> bool {
    if uvs.is_empty() {
        return true;
    }
    let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for uv in uvs {
        for axis in 0..2 {
            let value = uv[axis];
            if !(1.0 - FAR_REPEATS..FAR_REPEATS).contains(&value) {
                return false;
            }
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    (0..2).all(|axis| (high[axis] - low[axis]) * stretch[axis] <= WIDE_REPEATS)
}

/// Where a piece starts and about how wide it is, for each set.
type Place = [[i32; 3]; 2];

/// The place of every piece set apart, by its root. Pieces of one place lie
/// within a few `WIDE_REPEATS` of each other, or are themselves about as wide
/// as the range they share.
fn places(roots: &[u32], sets: [&[[f32; 2]]; 2], apart: &[bool]) -> BTreeMap<u32, Place> {
    let mut extents = BTreeMap::<u32, [([f32; 2], [f32; 2]); 2]>::new();
    for (vertex, &piece) in roots.iter().enumerate() {
        if !apart[piece as usize] {
            continue;
        }
        let extent = extents
            .entry(piece)
            .or_insert([([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]); 2]);
        for (set, (low, high)) in sets.iter().zip(extent) {
            let Some(uv) = set.get(vertex) else {
                continue;
            };
            for i in 0..2 {
                low[i] = low[i].min(uv[i]);
                high[i] = high[i].max(uv[i]);
            }
        }
    }
    extents
        .into_iter()
        .map(|(piece, extent)| {
            let place = extent.map(|(low, high)| {
                // An absent set leaves the bounds empty.
                if low[0] > high[0] {
                    return [0; 3];
                }
                let width = (high[0] - low[0]).max(high[1] - low[1]);
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "coordinates are below the junk bound"
                )]
                let whole = |value: f32| value.floor() as i32;
                [
                    whole(low[0] / WIDE_REPEATS),
                    whole(low[1] / WIDE_REPEATS),
                    whole((width / WIDE_REPEATS).max(1.0).log2()),
                ]
            });
            (piece, place)
        })
        .collect()
}

/// The least number of repeats along `axis` that every transform turns into
/// whole repeats.
fn shift_multiple(transforms: &[Matrix], axis: usize) -> Option<f32> {
    (1..=MAX_SHIFT_MULTIPLE)
        .find(|&multiple| {
            transforms.iter().all(|rows| {
                rows.iter().all(|row| {
                    let scaled = f64::from(row[axis]) * f64::from(multiple);
                    (scaled - scaled.round()).abs() <= WHOLE_TOLERANCE
                })
            })
        })
        .map(f32::from)
}

/// How many sampled repeats one unit along each axis covers.
fn stretch(transforms: &[Matrix]) -> [f32; 2] {
    std::array::from_fn(|axis| {
        transforms
            .iter()
            .map(|rows| rows[0][axis].hypot(rows[1][axis]))
            .fold(0.0, f32::max)
    })
}

/// One coordinate set with far pieces moved back, marking in `apart` the pieces
/// that are very wide or far out and cannot move. A coordinate that is junk or
/// not a number would ruin the grid of its neighbours and becomes zero.
fn move_back(
    uvs: &[[f32; 2]],
    roots: &[u32],
    transforms: &[Matrix],
    stretch: [f32; 2],
    movable: bool,
    apart: &mut [bool],
) -> Vec<[f32; 2]> {
    let mut uvs = uvs
        .iter()
        .map(|uv| {
            uv.map(|value| {
                if value.abs() < JUNK_REPEATS {
                    value
                } else {
                    0.0
                }
            })
        })
        .collect::<Vec<_>>();
    let mut extents = vec![([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]); uvs.len()];
    for (&piece, uv) in roots.iter().zip(&uvs) {
        let (low, high) = &mut extents[piece as usize];
        for i in 0..2 {
            low[i] = low[i].min(uv[i]);
            high[i] = high[i].max(uv[i]);
        }
    }
    let multiples: [Option<f32>; 2] =
        std::array::from_fn(|axis| movable.then(|| shift_multiple(transforms, axis)).flatten());
    for (&piece, uv) in roots.iter().zip(&mut uvs) {
        let (low, high) = extents[piece as usize];
        for i in 0..2 {
            if (high[i] - low[i]) * stretch[i] > WIDE_REPEATS {
                apart[piece as usize] = true;
            }
            let whole = low[i].floor();
            if whole.abs() < FAR_REPEATS {
                continue;
            }
            match multiples[i] {
                Some(multiple) => uv[i] -= (whole / multiple).floor() * multiple,
                None => apart[piece as usize] = true,
            }
        }
    }
    uvs
}
