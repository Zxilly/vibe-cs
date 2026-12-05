//! Texture coordinates built in code: no game bytes are involved.

use super::*;
use crate::map_scene::{
    Animation,
    tests::{Decoded, IDENTITY, Textures, batch, encoded, fixture_textures, soup, surface},
};

#[test]
fn moves_far_pieces_back_by_whole_repeats_and_sets_wide_ones_apart() {
    // Three separate triangles: one near the origin, one that repeats its
    // texture a thousand times and one far out.
    let positions = (0..9_u8)
        .map(|v| [f32::from(v), f32::from(v % 3), 0.0])
        .collect::<Vec<_>>();
    let uvs = vec![
        [0.25, -0.5],
        [1.25, -0.5],
        [0.25, 0.5],
        [0.0, 0.0],
        [1000.0, 0.0],
        [0.0, 1.0],
        [20_000.25, -9000.75],
        [20_001.25, -9000.75],
        [20_000.25, -8999.75],
    ];
    let mut pieces = batch("a", surface(), positions.clone(), soup(9));
    pieces.uvs.clone_from(&uvs);
    let scene = encoded(vec![pieces], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [ordinary, wide] = decoded.manifest.batches.as_slice() else {
        panic!("ordinary and wide pieces apart");
    };
    let expected = [
        uvs[0],
        uvs[1],
        uvs[2],
        // Moved by (-20000, 9001): whole repeats, the same for all corners.
        [0.25, 0.25],
        [1.25, 0.25],
        [0.25, 1.25],
    ];
    assert!(ordinary.uv_step[0] < 1.0e-4 && ordinary.uv_step[1] < 1.0e-4);
    for (read, want) in decoded.uvs(ordinary).iter().zip(expected) {
        for i in 0..2 {
            assert!((read[i] - want[i]).abs() < 1.0e-4, "{read:?} {want:?}");
        }
    }
    assert_eq!((wide.vertex_count, wide.index_count), (3, 3));
    assert!((decoded.uvs(wide)[1][0] - 1000.0).abs() < 0.02);

    let mut junk = batch("a", surface(), positions[..3].to_vec(), soup(3));
    junk.uvs = vec![
        [f32::NAN, 0.5],
        [2.0f32.powi(127), 1.0],
        [0.75, f32::INFINITY],
    ];
    let scene = encoded(vec![junk], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let read = decoded.uvs(&decoded.manifest.batches[0]);
    for (read, want) in read.iter().zip([[0.0, 0.5], [0.0, 1.0], [0.75, 0.0]]) {
        for i in 0..2 {
            assert!((read[i] - want[i]).abs() < 1.0e-4, "{read:?} {want:?}");
        }
    }

    // Half scale makes only every second whole shift invisible, and a scale
    // with no such multiple makes every shift visible, so nothing moves.
    for (scale, expected) in [
        (0.5, [0.25, 1.25]),
        (std::f32::consts::FRAC_1_SQRT_2, [20_000.25, -9000.75]),
    ] {
        let scaled = SurfaceMaterial {
            uv: [scale, 0.0, 0.0, 0.0, scale, 0.0],
            ..surface()
        };
        let mut far = batch("a", scaled, positions[6..].to_vec(), soup(3));
        far.uvs = uvs[6..].to_vec();
        let scene = encoded(vec![far], &mut Textures::default());
        let decoded = Decoded::new(&scene.bytes);
        let read = decoded.uvs(&decoded.manifest.batches[0]);
        for i in 0..2 {
            assert!((read[0][i] - expected[i]).abs() < 0.01, "{scale} {read:?}");
        }
    }
}

/// Every transform of `matrices` must see `source` and `read` a whole number of
/// repeats apart.
fn assert_same_texels(source: &[[f32; 2]], read: &[[f32; 2]], matrices: &[[f32; 4]]) {
    for (source, read) in source.iter().zip(read) {
        let moved = [source[0] - read[0], source[1] - read[1]];
        for [a, b, c, d] in matrices {
            for shift in [a * moved[0] + b * moved[1], c * moved[0] + d * moved[1]] {
                assert!(
                    (shift - shift.round()).abs() < 2.0e-3,
                    "{source:?} {read:?} {shift}"
                );
            }
        }
    }
}

#[test]
fn moves_pieces_only_by_shifts_that_every_blend_transform_hides() {
    let far = [[4001.25, -803.5], [4002.25, -803.5], [4001.25, -802.5]];
    let written = |layer2_uv| {
        let blended = SurfaceMaterial {
            color_texture: Some("fixture/grate.vtex".to_owned()),
            blend: Some(Box::new(Blend::Mask {
                layer2: "fixture/grate.vtex".to_owned(),
                layer1_uv: IDENTITY,
                layer2_uv,
                tint1: [1.0; 3],
                tint2: [1.0; 3],
                mask: None,
            })),
            ..surface()
        };
        let mut one = batch("a", blended, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
        one.uvs = far.to_vec();
        let scene = encoded(vec![one], &mut fixture_textures());
        let decoded = Decoded::new(&scene.bytes);
        decoded.uvs(&decoded.manifest.batches[0])
    };
    // A quarter turn with a scale of 1.25: shifts of four repeats are hidden.
    let turned = written([0.0, -1.25, 0.0, 1.25, 0.0, 0.0]);
    assert!(
        turned
            .iter()
            .all(|uv| uv[0].abs() < 8.0 && uv[1].abs() < 8.0)
    );
    assert_same_texels(
        &far,
        &turned,
        &[[1.0, 0.0, 0.0, 1.0], [0.0, -1.25, 1.25, 0.0]],
    );
    // No whole shift hides a turn of 33 degrees.
    let (sin, cos) = 33.0_f32.to_radians().sin_cos();
    let skewed = written([cos, -sin, 0.0, sin, cos, 0.0]);
    for (read, source) in skewed.iter().zip(far) {
        assert!((read[0] - source[0]).abs() < 0.01 && (read[1] - source[1]).abs() < 0.01);
    }
}

#[test]
fn pieces_that_cannot_move_do_not_coarsen_each_other() {
    let (sin, cos) = 33.0_f32.to_radians().sin_cos();
    let blended = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        blend: Some(Box::new(Blend::Mask {
            layer2: "fixture/grate.vtex".to_owned(),
            layer1_uv: IDENTITY,
            layer2_uv: [cos, -sin, 0.0, sin, cos, 0.0],
            tint1: [1.0; 3],
            tint2: [1.0; 3],
            mask: None,
        })),
        ..surface()
    };
    // Two small pieces thousands of repeats from each other.
    let piece = |u: f32| [[u + 0.25, 0.5], [u + 1.25, 0.5], [u + 0.25, 1.5]];
    let mut one = batch("a", blended, vec![[0.0; 3]; 6], vec![[0, 1, 2], [3, 4, 5]]);
    one.uvs = [piece(500.0), piece(9000.0)].concat();
    let source = one.uvs.clone();
    let scene = encoded(vec![one], &mut fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.batches.len(), 2);
    let read = decoded
        .manifest
        .batches
        .iter()
        .flat_map(|batch| decoded.uvs(batch))
        .collect::<Vec<_>>();
    for (read, source) in read.iter().zip(source) {
        assert!(
            (read[0] - source[0]).abs() < 0.001 && (read[1] - source[1]).abs() < 0.001,
            "{read:?} {source:?}"
        );
    }
}

#[test]
fn moves_each_coordinate_set_on_its_own_and_never_an_atlas() {
    let near = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let far = near.map(|[u, v]| [u + 300.25, v - 70.0]);
    let decal = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        blend: Some(Box::new(Blend::Decal {
            texture: "fixture/grate.vtex".to_owned(),
            multiply: false,
        })),
        ..surface()
    };
    let mut one = batch("a", decal, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    one.uvs = near.to_vec();
    one.uvs2 = far.to_vec();
    let animated = SurfaceMaterial {
        animation: Some(Animation {
            grid: [2, 2],
            frames: 4,
            frame_seconds: 1.0,
            offset_seconds: 0.0,
        }),
        ..surface()
    };
    let mut atlas = batch("b", animated, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    atlas.uvs = far.to_vec();
    let scene = encoded(vec![one, atlas], &mut fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    let [one, atlas] = decoded.manifest.batches.as_slice() else {
        panic!("two batches");
    };
    for (read, want) in [
        (decoded.uvs(one), near),
        (decoded.uvs2(one), near.map(|[u, v]| [u + 0.25, v])),
        (decoded.uvs(atlas), far),
    ] {
        for (read, want) in read.iter().zip(want) {
            assert!(
                (read[0] - want[0]).abs() < 0.01 && (read[1] - want[1]).abs() < 0.01,
                "{read:?} {want:?}"
            );
        }
    }
}
