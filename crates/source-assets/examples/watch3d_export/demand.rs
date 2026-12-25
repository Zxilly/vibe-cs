//! Sparse surface coverage for selecting texture upgrades at camera time.
use super::{bounds::Bounds, material};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use vibe_cs_source_assets::{NativeBatch, NativeMaterial};

const CELL_SIZE: f32 = 256.;
const MIN_AREA: f64 = 16. * 16.;
const DEFAULT_UNITS_PER_UV: f64 = 256.;

// Centre, sphere radius, surface area, Source units per UV tile, glTF
// material index and the two vertical limits for split-floor filtering.
type Row = [i64; 9];

#[derive(Default)]
struct Cell<'a> {
    bounds: Bounds,
    area: f64,
    uv_area: f64,
    triangles: Vec<&'a [u32; 3]>,
}

impl Cell<'_> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "compact integral Source coordinates and areas"
    )]
    fn row(&self, positions: &[[f32; 3]], index: i64) -> Row {
        let center = self.bounds.center().map(f32::round);
        // A large face may extend far outside the grid cube containing its
        // centroid. Enclose its real vertices relative to the stored centre.
        let radius = self
            .triangles
            .iter()
            .flat_map(|tri| tri.iter())
            .map(|&i| {
                let [x, y, z] = positions[i as usize];
                (x - center[0]).powi(2) + (y - center[1]).powi(2) + (z - center[2]).powi(2)
            })
            .fold(0., f32::max)
            .sqrt()
            .ceil();
        let units = if self.uv_area > 0. {
            (self.area / self.uv_area).sqrt().round().max(1.)
        } else {
            DEFAULT_UNITS_PER_UV
        };
        let [x, y, z] = center.map(|v| v as i64);
        [
            x,
            y,
            z,
            radius as i64,
            self.area.round() as i64,
            units as i64,
            index,
            self.bounds.min[2].floor() as i64,
            self.bounds.max[2].ceil() as i64,
        ]
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "floor signed grid coordinates before conversion"
)]
fn coverage(positions: &[[f32; 3]], uvs: &[[f32; 2]], indices: &[u32], index: i64) -> Vec<Row> {
    let mut grid = BTreeMap::<[i32; 3], Cell>::new();
    for tri in indices.as_chunks::<3>().0 {
        let [a, b, c] = tri.map(|i| positions[i as usize]);
        let [dx, dy, dz] = std::array::from_fn(|i| b[i] - a[i]);
        let [ex, ey, ez] = std::array::from_fn(|i| c[i] - a[i]);
        let area = ((dy * ez - dz * ey).powi(2)
            + (dz * ex - dx * ez).powi(2)
            + (dx * ey - dy * ex).powi(2))
        .sqrt()
            * 0.5;
        if area == 0. {
            continue;
        }
        let key = std::array::from_fn(|i| ((a[i] + b[i] + c[i]) / (3. * CELL_SIZE)).floor() as i32);
        let cell = grid.entry(key).or_default();
        for point in [a, b, c] {
            cell.bounds.extend(point);
        }
        cell.triangles.push(tri);
        cell.area += f64::from(area);
        let [[u0, v0], [u1, v1], [u2, v2]] = tri.map(|i| uvs[i as usize]);
        // Mirrored islands contribute positive coverage too.
        let determinant = (u1 - u0) * (v2 - v0) - (u2 - u0) * (v1 - v0);
        cell.uv_area += f64::from(determinant.abs()) * 0.5;
    }
    grid.into_values()
        .filter(|cell| cell.area >= MIN_AREA)
        .map(|cell| cell.row(positions, index))
        .collect()
}

pub(super) fn cells(
    batches: &[&NativeBatch],
    materials: &[NativeMaterial],
    descriptions: &[Value],
) -> Value {
    // One glTF material per batch, including when u16 indices made the
    // geometry exporter split that batch into several mesh primitives.
    let rows = batches
        .par_iter()
        .zip_eq(descriptions.par_iter())
        .enumerate()
        .map(|(index, (batch, desc))| {
            if desc["pbrMetallicRoughness"]["baseColorTexture"].is_null()
                && desc["normalTexture"].is_null()
                && desc["occlusionTexture"].is_null()
                && desc["extras"]["layer"].is_null()
                && desc["extras"]["third"].is_null()
            {
                return Vec::new();
            }
            let surface = &materials[batch.material];
            let uv: Vec<_> = (0..batch.positions.len())
                .map(|i| material::uvs(batch, i, surface).base)
                .collect();
            coverage(
                &batch.positions,
                &uv,
                &batch.indices,
                i64::try_from(index).expect("glTF material index"),
            )
        })
        .collect::<Vec<_>>();
    let rows: Vec<_> = rows.into_iter().flatten().collect();
    println!("{} texture demand cells", rows.len());
    json!(rows)
}

#[cfg(test)]
mod tests {
    use super::coverage;

    #[test]
    fn reversed_uv_winding_adds_area_and_shared_faces_merge() {
        let points = [[0., 0., 0.], [32., 0., 0.], [0., 32., 0.]];
        let uv = [[0., 0.], [1., 0.], [0., 1.]];
        assert_eq!(
            coverage(&points, &uv, &[0, 1, 2, 2, 1, 0], 7),
            [[16, 16, 0, 23, 1024, 32, 7, 0, 0]]
        );
    }

    #[test]
    fn signed_cells_use_real_radius_and_round_height_outwards() {
        let points = [
            [-32., 16., -5.5],
            [-16., 0., -5.5],
            [0., 16., -5.5],
            [-16., 32., -5.5],
            [32., 16., -5.5],
            [16., 0., -5.5],
            [16., 32., -5.5],
        ];
        let faces = [0, 1, 2, 2, 3, 0, 2, 5, 4, 4, 6, 2];
        assert_eq!(
            coverage(&points, &[[0., 0.]; 7], &faces, 3),
            [
                [-16, 16, -6, 17, 512, 256, 3, -6, -5],
                [16, 16, -6, 17, 512, 256, 3, -6, -5]
            ]
        );
    }

    #[test]
    fn prune_small_cells_after_aggregation() {
        let points = [[0., 0., 0.], [16., 0., 0.], [0., 16., 0.], [16., 16., 0.]];
        let uv = [[0., 0.]; 4];
        assert!(coverage(&points, &uv, &[0, 1, 2], 0).is_empty());
        assert_eq!(coverage(&points, &uv, &[0, 1, 2, 2, 1, 3], 0)[0][4], 256);
    }
}
