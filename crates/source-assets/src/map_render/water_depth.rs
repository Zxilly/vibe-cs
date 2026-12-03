//! The depth under each water vertex and the median by material, which stands
//! in where the bed is missing. Measure before the authored surface lift, so
//! a solid coplanar sheet does not become a shallow bed.
use std::collections::{BTreeMap, HashMap};

use super::MapRenderBatch;
use crate::AlphaMode;

/// What a water with nothing drawn under it is taken to be, in units.
const UNKNOWN_DEPTH: f32 = 200.0;
const SAMPLES: u32 = 512;
// The floor must lie at least this far below the mesh, so that a surface level
// with it is not taken for the bed.
const CLEARANCE: f32 = 0.05;
const CELL: f32 = 256.0;

type Triangle = [[f32; 3]; 3];

fn corners(batch: &MapRenderBatch, triangle: [u32; 3]) -> Triangle {
    triangle.map(|index| batch.positions[index as usize])
}

/// Points spread over `triangles` in proportion to area, the same on every run.
fn samples(triangles: &[Triangle]) -> Vec<[f32; 3]> {
    let area = |[a, b, c]: &Triangle| {
        let [u, v] = [b, c].map(|p| [p[0] - a[0], p[1] - a[1]]);
        f64::from((u[0] * v[1] - u[1] * v[0]).abs()) * 0.5
    };
    let total = triangles.iter().map(area).sum::<f64>();
    let spacing = total / f64::from(SAMPLES);
    let mut points = Vec::new();
    let (mut seen, mut next, mut ordinal) = (0.0, spacing * 0.5, 0_u32);
    for triangle in triangles {
        seen += area(triangle);
        while spacing > 0.0 && next < seen {
            next += spacing;
            ordinal += 1;
            // A low discrepancy sequence folded into the triangle.
            #[allow(clippy::cast_possible_truncation, reason = "a fraction")]
            let [r1, r2] = [0.754_877_666_2, 0.569_840_290_9]
                .map(|step: f64| (f64::from(ordinal) * step).fract() as f32);
            let root = r1.sqrt();
            let weights = [1.0 - root, root * (1.0 - r2), root * r2];
            points.push(std::array::from_fn(|axis| {
                (0..3).map(|i| weights[i] * triangle[i][axis]).sum()
            }));
        }
    }
    points
}

/// Height of the triangle at `(x, y)`, if that point lies inside it from above.
#[allow(clippy::many_single_char_names, reason = "corners and weights")]
fn height([a, b, c]: &Triangle, x: f32, y: f32) -> Option<f32> {
    let d = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    if d.abs() < 1e-6 {
        return None;
    }
    let u = ((b[1] - c[1]) * (x - c[0]) + (c[0] - b[0]) * (y - c[1])) / d;
    let v = ((c[1] - a[1]) * (x - c[0]) + (a[0] - c[0]) * (y - c[1])) / d;
    let w = 1.0 - u - v;
    (u >= 0.0 && v >= 0.0 && w >= 0.0).then(|| u * a[2] + v * b[2] + w * c[2])
}

#[allow(clippy::cast_possible_truncation, reason = "a grid cell of a map")]
fn cell(value: f32) -> i32 {
    (value / CELL).floor() as i32
}

/// Give each water vertex a column length and each material a fallback depth.
pub(super) fn measure(batches: &mut [MapRenderBatch]) {
    let mut surfaces = BTreeMap::<String, Vec<Triangle>>::new();
    for batch in batches.iter() {
        if batch.surface.water.is_some() {
            let lift = batch.surface.lift;
            surfaces.entry(batch.material.clone()).or_default().extend(
                batch
                    .triangles
                    .iter()
                    .map(|&triangle| corners(batch, triangle).map(|[x, y, z]| [x, y, z - lift])),
            );
        }
    }
    if surfaces.is_empty() {
        return;
    }

    // Every sample of every material, binned so that the map is walked once.
    let mut points = surfaces
        .values()
        .map(|triangles| samples(triangles))
        .collect::<Vec<_>>();
    let median_counts = points.iter().map(Vec::len).collect::<Vec<_>>();
    let by_material = surfaces
        .keys()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect::<BTreeMap<_, _>>();
    let ranges = batches
        .iter()
        .map(|batch| {
            let material = *by_material.get(&batch.material)?;
            if batch.surface.water.is_none() {
                return None;
            }
            let samples = &mut points[material];
            let start = samples.len();
            samples.extend(
                batch
                    .positions
                    .iter()
                    .map(|&[x, y, z]| [x, y, z - batch.surface.lift]),
            );
            Some((material, start..samples.len()))
        })
        .collect::<Vec<_>>();
    let mut floors = points
        .iter()
        .map(|points| vec![f32::NEG_INFINITY; points.len()])
        .collect::<Vec<_>>();
    let mut cells = HashMap::<[i32; 2], Vec<(usize, usize)>>::new();
    let (mut low, mut high) = ([i32::MAX; 2], [i32::MIN; 2]);
    for (material, points) in points.iter().enumerate() {
        for (sample, point) in points.iter().enumerate() {
            let key = [cell(point[0]), cell(point[1])];
            for axis in 0..2 {
                low[axis] = low[axis].min(key[axis]);
                high[axis] = high[axis].max(key[axis]);
            }
            cells.entry(key).or_default().push((material, sample));
        }
    }

    let solid = batches.iter().filter(|batch| {
        batch.surface.water.is_none()
            && !batch.overlay
            && !batch.surface.overlay
            && matches!(
                batch.surface.alpha,
                AlphaMode::Opaque | AlphaMode::Cutout { .. }
            )
    });
    for batch in solid {
        for &triangle in &batch.triangles {
            let triangle = corners(batch, triangle);
            let span: [[i32; 2]; 2] = std::array::from_fn(|axis| {
                let values = triangle.map(|corner| corner[axis]);
                [
                    cell(values[0].min(values[1]).min(values[2])).max(low[axis]),
                    cell(values[0].max(values[1]).max(values[2])).min(high[axis]),
                ]
            });
            let mut raise = |samples: &[(usize, usize)]| {
                for &(material, sample) in samples {
                    let point = points[material][sample];
                    let floor = &mut floors[material][sample];
                    if let Some(z) = height(&triangle, point[0], point[1])
                        && z < point[2] - CLEARANCE
                        && z > *floor
                    {
                        *floor = z;
                    }
                }
            };
            // A wide floor under waters far apart can span far more cells than
            // hold a sample, so whichever are fewer are walked.
            let spanned = span
                .iter()
                .map(|&[first, last]| {
                    u64::try_from(i64::from(last) - i64::from(first) + 1).unwrap_or(0)
                })
                .fold(1, u64::saturating_mul);
            if spanned <= cells.len() as u64 {
                for x in span[0][0]..=span[0][1] {
                    for y in span[1][0]..=span[1][1] {
                        raise(cells.get(&[x, y]).map_or(&[], Vec::as_slice));
                    }
                }
            } else {
                for (key, samples) in &cells {
                    if (0..2).all(|axis| (span[axis][0]..=span[axis][1]).contains(&key[axis])) {
                        raise(samples);
                    }
                }
            }
        }
    }

    let depths = points
        .iter()
        .zip(&floors)
        .zip(median_counts)
        .map(|((points, floors), count)| {
            let mut depths = points
                .iter()
                .zip(floors)
                .take(count)
                .filter(|(_, floor)| floor.is_finite())
                .map(|(point, floor)| point[2] - floor)
                .collect::<Vec<_>>();
            depths.sort_by(f32::total_cmp);
            depths
                .get(depths.len() / 2)
                .copied()
                .unwrap_or(UNKNOWN_DEPTH)
        })
        .collect::<Vec<_>>();
    for (batch, range) in batches.iter_mut().zip(ranges) {
        if let Some((material, range)) = range {
            let median = depths[material];
            batch
                .surface
                .water
                .as_mut()
                .expect("known water batch")
                .params
                .depth = median;
            batch.water_depth = points[material][range.clone()]
                .iter()
                .zip(&floors[material][range])
                .map(|(point, &floor)| {
                    if floor.is_finite() {
                        point[2] - floor
                    } else {
                        median
                    }
                })
                .collect();
        }
    }
}
