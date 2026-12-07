//! Triangle geometry, spatial grid queries, and sampling helpers for real-map audits.
use std::collections::HashMap;

use super::super::MapRender;
use crate::MapGeometry;

pub(super) type Point = [f32; 3];
pub(super) type Triangle = [Point; 3];

pub(super) fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Unit normal and twice the area.
pub(super) fn normal([a, b, c]: Triangle) -> (Point, f32) {
    let normal = cross(sub(b, a), sub(c, a));
    let length = dot(normal, normal).sqrt();
    if length == 0.0 {
        return ([0.0; 3], 0.0);
    }
    (normal.map(|value| value / length), length)
}

pub(super) fn bounds(points: impl Iterator<Item = Point>) -> [Point; 2] {
    points.fold(
        [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]],
        |[low, high], point| {
            [
                std::array::from_fn(|axis| low[axis].min(point[axis])),
                std::array::from_fn(|axis| high[axis].max(point[axis])),
            ]
        },
    )
}

pub(super) fn render_triangles(render: &MapRender) -> Vec<Triangle> {
    render
        .batches
        .iter()
        .flat_map(|batch| {
            batch
                .triangles
                .iter()
                .map(|triangle| triangle.map(|index| batch.positions[index as usize]))
        })
        .collect()
}

pub(super) fn physics_triangles(geometry: &MapGeometry) -> Vec<Triangle> {
    geometry
        .triangles
        .iter()
        .map(|triangle| triangle.map(|index| geometry.vertices[index as usize]))
        .collect()
}

/// Triangles binned by the XY cells their bounds touch.
pub(super) struct Grid<'a> {
    triangles: &'a [Triangle],
    cells: HashMap<[i32; 2], Vec<u32>>,
}

const CELL: f32 = 64.0;

fn cell(value: f32) -> i32 {
    (value / CELL).floor() as i32
}

impl<'a> Grid<'a> {
    pub(super) fn new(triangles: &'a [Triangle]) -> Self {
        let mut cells = HashMap::<_, Vec<u32>>::new();
        for (index, triangle) in triangles.iter().enumerate() {
            let [low, high] = bounds(triangle.iter().copied());
            for x in cell(low[0])..=cell(high[0]) {
                for y in cell(low[1])..=cell(high[1]) {
                    cells.entry([x, y]).or_default().push(index as u32);
                }
            }
        }
        Self { triangles, cells }
    }

    fn column(&self, x: i32, y: i32) -> impl Iterator<Item = Triangle> + '_ {
        self.cells
            .get(&[x, y])
            .into_iter()
            .flatten()
            .map(|&index| self.triangles[index as usize])
    }

    /// The signed height and normal Z of the nearest roughly level surface
    /// straight above or below a point.
    pub(super) fn nearest_floor(&self, point: Point) -> Option<(f32, f32)> {
        self.nearest_surface(point)
            .map(|(gap, normal)| (gap, normal[2]))
    }

    /// [`Self::nearest_floor`] with the whole unit normal.
    pub(super) fn nearest_surface(&self, point: Point) -> Option<(f32, Point)> {
        self.column(cell(point[0]), cell(point[1]))
            .filter_map(|triangle| {
                let (normal, area) = normal(triangle);
                if area == 0.0 || normal[2].abs() < 0.5 {
                    return None;
                }
                let [a, b, c] = triangle;
                let edge = |from: Point, to: Point| {
                    (to[0] - from[0]) * (point[1] - from[1])
                        - (to[1] - from[1]) * (point[0] - from[0])
                };
                let sides = [edge(a, b), edge(b, c), edge(c, a)];
                let inside = sides.iter().all(|&side| side >= -1e-3)
                    || sides.iter().all(|&side| side <= 1e-3);
                if !inside {
                    return None;
                }
                let z = a[2]
                    - (normal[0] * (point[0] - a[0]) + normal[1] * (point[1] - a[1])) / normal[2];
                Some((z - point[2], normal))
            })
            .min_by(|left, right| left.0.abs().total_cmp(&right.0.abs()))
    }

    /// Distance to the closest triangle within `limit`, which must not exceed
    /// one cell.
    pub(super) fn distance(&self, point: Point, limit: f32) -> f32 {
        let mut best = limit;
        for x in cell(point[0] - limit)..=cell(point[0] + limit) {
            for y in cell(point[1] - limit)..=cell(point[1] + limit) {
                for triangle in self.column(x, y) {
                    best = best.min(point_triangle_distance(point, triangle));
                }
            }
        }
        best
    }
}

/// Ericson, Real-Time Collision Detection, closest point on a triangle.
fn point_triangle_distance(p: Point, [a, b, c]: Triangle) -> f32 {
    let along = |from: Point, direction: Point, t: f32| -> Point {
        std::array::from_fn(|axis| from[axis] + direction[axis] * t)
    };
    let distance = |q: Point| dot(sub(p, q), sub(p, q)).sqrt();
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return distance(a);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return distance(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return distance(along(a, ab, d1 / (d1 - d3)));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return distance(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return distance(along(a, ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return distance(along(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let denominator = 1.0 / (va + vb + vc);
    distance(along(along(a, ab, vb * denominator), ac, vc * denominator))
}

pub(super) struct Random(pub(super) u64);

impl Random {
    /// xorshift64, seeded so that reruns sample the same points.
    pub(super) fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / 16_777_216.0
    }
}

pub(super) fn percentile(sorted: &[f32], fraction: f32) -> f32 {
    sorted
        .get(((sorted.len().saturating_sub(1)) as f32 * fraction) as usize)
        .copied()
        .unwrap_or(f32::NAN)
}
