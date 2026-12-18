//! CPU mirror tests for full-sphere 6-face planar omni local shadows.

use glam::{Vec3, Vec4Swizzles};
use vibe_cs_source_assets::NativeLocalLightKind;

use super::{
    LOCAL_ATLAS_TILE_COUNT, LOCAL_ATLAS_TILES, LOCAL_SHADOW_ATLAS_SIZE, LOCAL_SHADOW_TILE_SIZE,
    MAX_LOCAL_SHADOW_SLOTS, MAX_OMNI_SHADOW_CASTERS, SHADOW_SAMPLE_WGSL,
    local_shadows::select_local_shadow_lights,
    omni_shadows::{
        OMNI_FACE_COUNT, OMNI_FACE_DIRS, OmniShadowSlotState, atlas_tile_rect, omni_face_tile,
        pack_omni_uniforms,
    },
    tests::make_local_light,
};

const LIGHT_POS: Vec3 = Vec3::new(64.0, 96.0, -32.0);

/// Mirror of `omni_shadow_face_index` in `shadow_sample.wgsl` (x wins ties over y over z).
fn omni_face_index(d: Vec3) -> usize {
    let a = d.abs();
    if a.x >= a.y && a.x >= a.z {
        usize::from(d.x < 0.0)
    } else if a.y >= a.z {
        2 + usize::from(d.y < 0.0)
    } else {
        4 + usize::from(d.z < 0.0)
    }
}

fn slot() -> OmniShadowSlotState {
    OmniShadowSlotState::new(7, LIGHT_POS, 8.0, 600.0)
}

/// Returns `(face, uvz, clip_w)` for a world receiver through its dominant face.
fn project(slot: &OmniShadowSlotState, p: Vec3) -> (usize, Vec3, f32) {
    let face = omni_face_index(p - slot.position);
    let clip = slot.face_shadow[face] * p.extend(1.0);
    (face, clip.xyz() / clip.w, clip.w)
}

#[test]
fn omni_cardinal_directions_project_into_distinct_valid_faces() {
    let s = slot();
    let mut tiles = Vec::new();
    for (expected_face, dir) in OMNI_FACE_DIRS.iter().enumerate() {
        let p = s.position + *dir * 200.0;
        let (face, uvz, w) = project(&s, p);
        assert_eq!(face, expected_face, "dir {dir:?}");
        assert!(w > 0.0);
        assert!(
            (uvz.x - 0.5).abs() < 1e-3 && (uvz.y - 0.5).abs() < 1e-3,
            "cardinal must hit face centre: {uvz:?}"
        );
        assert!(uvz.z > 0.0 && uvz.z < 1.0, "depth {uvz:?}");
        let tile = omni_face_tile(0, face);
        assert!((MAX_LOCAL_SHADOW_SLOTS..LOCAL_ATLAS_TILE_COUNT).contains(&tile));
        let rect = atlas_tile_rect(tile);
        let atlas_uv = [uvz.x * rect[2] + rect[0], uvz.y * rect[3] + rect[1]];
        assert!(atlas_uv[0] > rect[0] && atlas_uv[0] < rect[0] + rect[2]);
        assert!(atlas_uv[1] > rect[1] && atlas_uv[1] < rect[1] + rect[3]);
        tiles.push(tile);
        // The opposite face sees this receiver behind its eye, so the wrong face would be invalid.
        let back = s.face_shadow[face ^ 1] * p.extend(1.0);
        assert!(back.w < 0.0, "opposite face must reject {dir:?}");
    }
    tiles.sort_unstable();
    tiles.dedup();
    assert_eq!(tiles.len(), OMNI_FACE_COUNT);
}

#[test]
fn omni_edge_and_corner_receivers_stay_inside_guard_band() {
    let s = slot();
    // PCF taps reach 0.75 texel; require >= 4 texels of rendered guard band at every cube edge/corner.
    let margin = 4.0 / LOCAL_SHADOW_TILE_SIZE as f32;
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                if (x, y, z) == (0, 0, 0) {
                    continue;
                }
                let dir = Vec3::new(x as f32, y as f32, z as f32).normalize();
                for jitter in [Vec3::ZERO, Vec3::new(1e-3, -1e-3, 2e-3)] {
                    let p = s.position + (dir + jitter).normalize() * 150.0;
                    let (face, uvz, w) = project(&s, p);
                    assert!(w > 0.0);
                    assert!(
                        uvz.x >= margin
                            && uvz.x <= 1.0 - margin
                            && uvz.y >= margin
                            && uvz.y <= 1.0 - margin,
                        "dir {dir:?} face {face} uv {uvz:?}"
                    );
                    assert!(uvz.z > 0.0 && uvz.z < 1.0);
                }
            }
        }
    }
}

#[test]
fn tiled_atlas_layout_keeps_directional_and_omni_tiles_disjoint() {
    assert_eq!(LOCAL_SHADOW_ATLAS_SIZE, LOCAL_SHADOW_TILE_SIZE * 4);
    let mut rects: Vec<[f32; 4]> = LOCAL_ATLAS_TILES.to_vec();
    for o in 0..MAX_OMNI_SHADOW_CASTERS {
        for f in 0..OMNI_FACE_COUNT {
            rects.push(atlas_tile_rect(omni_face_tile(o, f)));
        }
    }
    assert_eq!(rects.len(), LOCAL_ATLAS_TILE_COUNT);
    for (i, a) in rects.iter().enumerate() {
        assert!(
            a[0] >= 0.0 && a[1] >= 0.0 && a[0] + a[2] <= 1.0 + 1e-6 && a[1] + a[3] <= 1.0 + 1e-6
        );
        for b in &rects[i + 1..] {
            let overlap = a[0] < b[0] + b[2] - 1e-6
                && b[0] < a[0] + a[2] - 1e-6
                && a[1] < b[1] + b[3] - 1e-6
                && b[1] < a[1] + a[3] - 1e-6;
            assert!(!overlap, "{a:?} overlaps {b:?}");
        }
    }
    for (i, t) in LOCAL_ATLAS_TILES.iter().enumerate() {
        assert_eq!(*t, atlas_tile_rect(i));
    }
}

#[test]
fn omni_uniform_packing_matches_face_tiles_and_slots() {
    let s = slot();
    let u = pack_omni_uniforms(&[s]);
    assert_eq!(u.slots, [7, -1, 1, 0]);
    assert_eq!(u.pos[0][..3], s.position.to_array());
    for (f, m) in s.face_shadow.iter().enumerate() {
        assert_eq!(u.face_matrices[f], m.to_cols_array_2d());
        assert_eq!(u.face_tiles[f], atlas_tile_rect(omni_face_tile(0, f)));
    }
    assert_eq!(std::mem::size_of_val(&u), 1008);
}

#[test]
fn omni_and_directional_lights_fill_separate_pools() {
    let down = [0.0, 0.0, -1.0];
    let lights = [
        make_local_light(
            NativeLocalLightKind::Omni,
            [0.0, 0.0, 64.0],
            down,
            512.0,
            None,
        ),
        make_local_light(
            NativeLocalLightKind::Spot,
            [32.0, 0.0, 64.0],
            down,
            512.0,
            None,
        ),
        make_local_light(
            NativeLocalLightKind::Omni,
            [64.0, 0.0, 64.0],
            down,
            512.0,
            None,
        ),
        make_local_light(
            NativeLocalLightKind::Omni,
            [96.0, 0.0, 64.0],
            down,
            512.0,
            None,
        ),
    ];
    let eye = crate::camera::source_to_world([0.0, 0.0, 0.0]);
    let sel = select_local_shadow_lights(&lights, eye, &[]);
    let omni: Vec<i32> = sel.omni.iter().map(|s| s.light_index).collect();
    let directional: Vec<i32> = sel.directional.iter().map(|s| s.light_index).collect();
    assert_eq!(omni, [0, 2]);
    assert_eq!(directional, [1]);
    let expected = crate::camera::source_to_world([0.0, 0.0, 64.0]);
    assert!(sel.omni[0].position.distance(expected) < 1e-4);
}

#[test]
fn shader_selects_cube_face_in_the_same_order_as_rust() {
    for needle in [
        "struct OmniShadowUniforms {",
        "omni: OmniShadowUniforms,",
        "fn omni_shadow_face_index(d: vec3<f32>) -> u32 {",
        "return select(1u, 0u, d.x >= 0.0);",
        "return select(3u, 2u, d.y >= 0.0);",
        "return select(5u, 4u, d.z >= 0.0);",
        "fn sample_omni_shadow_caster(",
        "fn sample_local_shadow_atlas(light_index: i32, world_pos: vec3<f32>, world_normal: vec3<f32>) -> f32 {",
    ] {
        assert!(SHADOW_SAMPLE_WGSL.contains(needle), "missing `{needle}`");
    }
    assert_eq!(omni_face_index(Vec3::new(1.0, 1.0, 1.0)), 0);
    assert_eq!(omni_face_index(Vec3::new(0.0, -1.0, -1.0)), 3);
    assert_eq!(omni_face_index(Vec3::new(0.0, 0.0, -1.0)), 5);
}
