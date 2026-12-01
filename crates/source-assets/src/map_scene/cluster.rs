//! Splits an opaque draw into tighter consecutive index ranges for culling.
use std::ops::Range;

const MIN_TRIANGLES: usize = 2_048;
const SEGMENT_TRIANGLES: usize = 1_024;
const MIN_EXTENT: f32 = 768.0;
const MAX_SPLIT_COST_RATIO: f64 = 0.78;
pub(super) const MAX_SECTIONS: usize = 4;

#[derive(Clone, Copy)]
struct Bounds {
    low: [f32; 3],
    high: [f32; 3],
}

impl Bounds {
    const EMPTY: Self = Self {
        low: [f32::INFINITY; 3],
        high: [f32::NEG_INFINITY; 3],
    };

    fn include(&mut self, point: [f32; 3]) {
        for (axis, value) in point.into_iter().enumerate() {
            self.low[axis] = self.low[axis].min(value);
            self.high[axis] = self.high[axis].max(value);
        }
    }

    fn union(mut self, other: Self) -> Self {
        self.include(other.low);
        self.include(other.high);
        self
    }

    fn extent(self) -> [f32; 3] {
        std::array::from_fn(|axis| self.high[axis] - self.low[axis])
    }

    /// Squared diameter, a proxy for the part of the screen a draw can cover.
    fn cost(self, index_count: usize) -> f64 {
        #[allow(clippy::cast_precision_loss, reason = "draw index count is bounded")]
        let count = index_count as f64;
        self.extent()
            .into_iter()
            .map(|side| f64::from(side).powi(2))
            .sum::<f64>()
            * count
    }
}

struct Segment {
    end: usize,
    bounds: Bounds,
}

pub(super) struct Section {
    pub(super) index_count: usize,
    pub(super) min: [f32; 3],
    pub(super) max: [f32; 3],
}

struct Cut {
    segment: usize,
    saving: f64,
}

/// A cut samples candidate boundaries between triangles. Its bounds still
/// include every corner, even for triangles that straddle a spatial region.
fn cut(segments: &[Segment], begin: usize) -> Option<Cut> {
    let (last, preceding) = segments.split_last()?;
    let end = last.end;
    if end - begin < 2 * MIN_TRIANGLES * 3 {
        return None;
    }
    // For each candidate cut, record the bounds strictly to its right.
    let mut right_bounds = Vec::with_capacity(preceding.len());
    let mut total = last.bounds;
    for segment in preceding.iter().rev() {
        right_bounds.push(total);
        total = segment.bounds.union(total);
    }
    if total.extent().into_iter().all(|side| side < MIN_EXTENT) {
        return None;
    }
    let original = total.cost(end - begin);
    let mut lowest = original * MAX_SPLIT_COST_RATIO;
    let mut best = None;
    let mut left = Bounds::EMPTY;
    for (segment, (next, right)) in preceding
        .iter()
        .zip(right_bounds.into_iter().rev())
        .enumerate()
    {
        left = left.union(next.bounds);
        if next.end - begin < MIN_TRIANGLES * 3 || end - next.end < MIN_TRIANGLES * 3 {
            continue;
        }
        let cost = left.cost(next.end - begin) + right.cost(end - next.end);
        if cost < lowest {
            lowest = cost;
            best = Some(Cut {
                segment: segment + 1,
                saving: original - cost,
            });
        }
    }
    best
}

fn bounds(points: impl Iterator<Item = [f32; 3]>) -> Bounds {
    let mut bounds = Bounds::EMPTY;
    for point in points {
        bounds.include(point);
    }
    bounds
}

/// Preserves primitive order and never splits a triangle. Adjacent visible
/// ranges can be submitted together with the original buffers.
pub(super) fn sections(positions: &[[f32; 3]], vertices: &[u32], indices: &[u16]) -> Vec<Section> {
    if indices.len() < 2 * MIN_TRIANGLES * 3 {
        return Vec::new();
    }
    let position = |index: u16| positions[vertices[usize::from(index)] as usize];
    let mut end = 0;
    let segments = indices
        .chunks(SEGMENT_TRIANGLES * 3)
        .map(|indices| {
            end += indices.len();
            Segment {
                end,
                bounds: bounds(indices.iter().copied().map(position)),
            }
        })
        .collect::<Vec<_>>();
    let mut parts = std::iter::once(0..segments.len()).collect::<Vec<_>>();
    let index = |boundary: usize| boundary.checked_sub(1).map_or(0, |last| segments[last].end);
    for _ in 1..MAX_SECTIONS {
        let Some((part, proposed)) = parts
            .iter()
            .enumerate()
            .filter_map(|(part, range)| {
                cut(&segments[range.clone()], index(range.start)).map(|cut| (part, cut))
            })
            .max_by(|(_, a), (_, b)| a.saving.total_cmp(&b.saving))
        else {
            break;
        };
        let boundary = parts[part].start + proposed.segment;
        let right = boundary..parts[part].end;
        parts[part].end = boundary;
        parts.insert(part + 1, right);
    }
    if parts.len() == 1 {
        return Vec::new();
    }
    parts
        .into_iter()
        .map(|part: Range<usize>| {
            let index_count = index(part.end) - index(part.start);
            let bounds = segments[part]
                .iter()
                .fold(Bounds::EMPTY, |bounds, segment| {
                    bounds.union(segment.bounds)
                });
            Section {
                index_count,
                min: bounds.low,
                max: bounds.high,
            }
        })
        .collect()
}
