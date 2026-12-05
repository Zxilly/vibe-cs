//! Scene batches and grids built in code: no game bytes are involved.

use super::*;
use crate::{
    SurfaceMaterial,
    map_scene::tests::{Decoded, Random, Textures, batch, encoded, soup, surface},
};

#[test]
fn quantisation_stays_within_half_a_step() {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let positions = (0..3000)
        .map(|_| {
            [
                random.within(-9000.0, 12000.0),
                random.within(-4096.0, 4096.0),
                random.within(-600.0, 1100.0),
            ]
        })
        .collect::<Vec<_>>();
    let mut noisy = batch("a", surface(), positions, soup(3000));
    noisy.uvs = (0..1000)
        .flat_map(|_| {
            let u = random.within(-3.0, 220.0);
            [0.0, 0.5, 1.0].map(|v| [u + random.within(0.0, 4.0), v])
        })
        .collect();
    let (positions, uvs) = (noisy.positions.clone(), noisy.uvs.clone());
    let scene = encoded(vec![noisy], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [written] = decoded.manifest.batches.as_slice() else {
        panic!("one batch");
    };
    let step = decoded.manifest.position.step;
    // Half a step, plus what single precision loses at these magnitudes.
    for (source, read) in positions.iter().zip(decoded.positions(written)) {
        for i in 0..3 {
            assert!((source[i] - read[i]).abs() <= step[i] / 2.0 + 0.002);
        }
    }
    // Each triangle is a piece of its own, and those far out move by whole
    // repeats.
    for (source, read) in uvs.iter().zip(decoded.uvs(written)) {
        for i in 0..2 {
            let moved = source[i] - read[i];
            assert!((moved - moved.round()).abs() <= written.uv_step[i] / 2.0 + 3e-5);
        }
    }
    assert!(step[0] <= 21000.0 / 65535.0 + 1e-6);
    assert!(scene.report.max_position_error <= step[0] / 2.0 + 0.002);
}

#[test]
fn coplanar_vertices_of_different_batches_stay_coplanar() {
    const PLANE: f32 = 37.317;
    let shared = [12.345, -67.89, PLANE];
    let floor = batch(
        "floor",
        surface(),
        vec![
            shared,
            [4000.7, -3.2, PLANE],
            [0.1, 900.9, PLANE],
            [0.0, 0.0, -1000.3],
        ],
        vec![[0, 1, 2], [0, 1, 3]],
    );
    let decal = batch(
        "decal",
        SurfaceMaterial {
            two_sided: true,
            ..surface()
        },
        vec![
            shared,
            [-55.5, 66.6, PLANE],
            [3.0, 4.0, PLANE],
            [9.9, 9.9, 911.1],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    );
    let scene = encoded(vec![floor, decal], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [first, second] = decoded.manifest.batches.as_slice() else {
        panic!("two batches");
    };
    assert_ne!(first.material, second.material);
    let (first, second) = (decoded.positions(first), decoded.positions(second));
    let height = first[0][2].to_bits();
    for point in first[..3].iter().chain(&second[..3]) {
        assert_eq!(point[2].to_bits(), height);
    }
    assert_eq!(first[0].map(f32::to_bits), second[0].map(f32::to_bits));
}

#[test]
fn splits_batches_so_that_indices_fit_sixteen_bits() {
    // A fan around one vertex that every chunk therefore copies.
    let spokes = 70_000_u32;
    let triangles = (0..spokes / 2)
        .map(|t| [0, 1 + t * 2, 2 + t * 2])
        .collect::<Vec<_>>();
    #[allow(clippy::cast_precision_loss, reason = "small test coordinates")]
    let positions = (0..=spokes)
        .map(|v| [v as f32, (v % 7) as f32, 0.0])
        .collect::<Vec<_>>();
    let source = positions.clone();
    let scene = encoded(
        vec![batch("a", surface(), positions, triangles.clone())],
        &mut Textures::default(),
    );
    let decoded = Decoded::new(&scene.bytes);
    let batches = &decoded.manifest.batches;
    assert_eq!(
        batches
            .iter()
            .map(|batch| batch.vertex_count)
            .collect::<Vec<_>>(),
        [65_535, 4_467]
    );
    let step = decoded.manifest.position.step;
    let mut expected = triangles.iter();
    for written in batches {
        let points = decoded.positions(written);
        for corners in decoded.indices(written).as_chunks::<3>().0 {
            let triangle = expected.next().expect("no extra triangle");
            for (&local, &vertex) in corners.iter().zip(triangle) {
                let (read, want) = (points[usize::from(local)], source[vertex as usize]);
                for i in 0..3 {
                    assert!((read[i] - want[i]).abs() <= step[i] / 2.0 + 0.01);
                }
            }
        }
    }
    assert_eq!(expected.next(), None);
    assert_eq!(scene.report.triangles, triangles.len() as u64);
    assert_eq!(scene.report.vertices, u64::from(spokes) + 2);
}

#[test]
fn fills_a_chunk_exactly_before_starting_the_next() {
    let chunks = |vertices: usize| {
        let mut sizes = Vec::new();
        split(vertices, &soup(vertices), |chunk| {
            sizes.push(chunk.vertices.len());
            Ok(())
        })
        .expect("split");
        sizes
    };
    assert_eq!(chunks(65_535), [65_535]);
    assert_eq!(chunks(65_538), [65_535, 3]);
}

#[test]
fn leaves_out_weights_and_paint_of_chunks_that_have_none() {
    // Two chunks; only the last triangle is painted.
    let vertices = 65_538;
    let mut painted = batch("a", surface(), vec![[0.0; 3]; vertices], soup(vertices));
    painted.paint = vec![[0, 0, 0, 255]; vertices];
    painted.colors = vec![[255; 4]; vertices];
    painted.paint[vertices - 1] = [9, 8, 7, 6];
    painted.colors[vertices - 2] = [1, 2, 3, 4];
    let scene = encoded(vec![painted], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [plain, last] = decoded.manifest.batches.as_slice() else {
        panic!("two chunks");
    };
    assert_eq!((plain.paint, plain.colors), (None, None));
    assert_eq!(decoded.bytes(last.paint, last)[2], [9, 8, 7, 6]);
    assert_eq!(decoded.bytes(last.colors, last)[1], [1, 2, 3, 4]);
}

/// What the shader makes of two octahedral bytes.
fn unfold([x, y]: [i8; 2]) -> [f32; 3] {
    let (mut x, mut y) = (f32::from(x) / 127.0, f32::from(y) / 127.0);
    let z = 1.0 - x.abs() - y.abs();
    let fold = (-z).max(0.0);
    x += if x >= 0.0 { -fold } else { fold };
    y += if y >= 0.0 { -fold } else { fold };
    let length = (x * x + y * y + z * z).sqrt();
    [x / length, y / length, z / length]
}

#[test]
fn folds_normals_onto_the_octahedron_with_exact_axes() {
    for axis in 0..3 {
        for sign in [1.0, -1.0] {
            let mut normal = [0.0; 3];
            normal[axis] = sign;
            assert_eq!(unfold(octahedral(normal)), normal, "{normal:?}");
        }
    }
    // Two bytes keep any direction within about a degree.
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..10_000 {
        let direction: [f32; 3] = std::array::from_fn(|_| random.within(-1.0, 1.0));
        let length = direction.iter().map(|part| part * part).sum::<f32>().sqrt();
        if length < 0.1 {
            continue;
        }
        let normal = direction.map(|part| part / length);
        let read = unfold(octahedral(normal));
        let cosine = (0..3).map(|axis| normal[axis] * read[axis]).sum::<f32>();
        assert!(cosine > 1.2_f32.to_radians().cos(), "{normal:?} {read:?}");
    }
}

#[test]
fn writes_the_normals_of_lit_batches_after_their_positions() {
    let mut lit = batch("lit", surface(), vec![[0.0; 3]; 3], soup(3));
    lit.normals = vec![[0.0, 0.0, -1.0], [0.6, 0.0, 0.8], [0.0, 1.0, 0.0]];
    let unlit = batch(
        "unlit",
        SurfaceMaterial {
            unlit: true,
            ..surface()
        },
        vec![[0.0; 3]; 3],
        soup(3),
    );
    let scene = encoded(vec![lit, unlit], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [lit, unlit] = decoded.manifest.batches.as_slice() else {
        panic!("two batches");
    };
    // The fourth word of each vertex.
    let normals = |batch: &Batch| {
        decoded
            .view(batch.positions, 24)
            .chunks(8)
            .flat_map(|vertex| [vertex[6], vertex[7]].map(|byte| i8::from_le_bytes([byte])))
            .collect::<Vec<_>>()
    };
    assert_eq!(normals(lit), [127, 127, 54, 0, 0, 127]);
    assert_eq!(normals(unlit), [0; 6]);
}
