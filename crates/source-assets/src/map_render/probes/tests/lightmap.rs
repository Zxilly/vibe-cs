//! Vertex baking, lightmap bilinear sampling, unbaked blending, and volume extraction tests.
use crate::{
    map_render::MapRenderBatch,
    map_scene::{Encoding, Lightmap, LightmapImage},
};

use super::*;

fn triangle_batch(positions: Vec<[f32; 3]>, triangle: [u32; 3]) -> MapRenderBatch {
    MapRenderBatch {
        distance_fade: None,
        material: String::new(),
        surface: surface(),
        response: MapMaterialResponse::default(),
        overlay: false,
        overlay_order: 0,
        positions,
        normals: Vec::new(),
        tangents: Vec::new(),
        uvs: Vec::new(),
        tints: Vec::new(),
        uvs2: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        light: BatchLight::Vertex(Vec::new()),
        triangles: vec![triangle],
    }
}

#[test]
fn actor_grid_matches_serial_sampling_across_partial_slices_and_a_short_last_chunk() {
    let far = [26., 24., 22.].map(|n| n * ACTOR_GRID_STEP);
    let mut source = source(atlas(2, |x, _| FACES[usize::from(x)]));
    let probes = load(
        &mut source,
        &[
            volume([0.; 3], [0; 3], [4, 4, 1]),
            volume(far, [4, 0, 0], [4, 4, 1]),
        ],
        None,
    );
    let batches = [triangle_batch(
        vec![[0.; 3], [0., far[1], 0.], far],
        [0, 1, 2],
    )];
    let sample = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| probes.actor_lighting(&batches).unwrap())
    };
    let serial = sample(1);
    assert_eq!(serial.dimensions, [29, 27, 25]);
    assert_ne!(serial.data.first(), serial.data.last());
    assert_eq!(sample(4), serial);
}

#[test]
fn bakes_each_vertex_with_the_area_weighted_normal_of_its_faces() {
    // A floor triangle and a wall a quarter of its size share an edge.
    let positions = vec![
        [0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [0.0, 4.0, 0.0],
        [0.0, 0.0, 1.0],
        [9.0, 9.0, 9.0],
    ];
    let found = normals(&positions, &[[0, 1, 2], [0, 2, 3]]);
    let length = (16.0_f32 * 16.0 + 4.0 * 4.0).sqrt();
    assert_close(found[0], [4.0 / length, 0.0, 16.0 / length]);
    assert_close(found[1], [0.0, 0.0, 1.0]);
    assert_close(found[3], [1.0, 0.0, 0.0]);
    // No face says anything about a vertex that none uses.
    assert_close(found[4], [0.0, 0.0, 1.0]);

    // Faces up get +Z, faces down -Z; the probes are sampled off the surface.
    let mut source = source(atlas(1, |_, face| FACES[face]));
    let probes = load(&mut source, &[volume([0.0; 3], [0; 3], [4, 4, 1])], None);
    for (triangle, face) in [([0, 1, 2], 2), ([0, 2, 1], 5)] {
        let mut batch = triangle_batch(positions[..3].to_vec(), triangle);
        // All three corners stay inside the box when lifted off the surface.
        assert_eq!(probes.bake(&mut Blocks::new(), &mut batch), 0);
        let expected = encode(Sample {
            irradiance: colour(FACES[face]),
            sun: 1.0,
        });
        assert!(
            matches!(&batch.light, BatchLight::Vertex(light) if *light == vec![expected; 3]),
            "{:?}",
            batch.light
        );
        batch
            .positions
            .iter_mut()
            .for_each(|point| point[0] += 50.0);
        batch.light = BatchLight::Vertex(Vec::new());
        assert_eq!(probes.bake(&mut Blocks::new(), &mut batch), 3);
        // A lightmapped batch keeps its coordinates and gets the probe light
        // beside them.
        batch.light = BatchLight::Lightmap {
            coordinates: vec![[1, 2]; 3],
            light: Vec::new(),
        };
        assert_eq!(probes.bake(&mut Blocks::new(), &mut batch), 3);
        assert!(
            matches!(&batch.light, BatchLight::Lightmap { coordinates, light }
                if *coordinates == vec![[1, 2]; 3] && light.len() == 3),
            "{:?}",
            batch.light
        );
        // A batch that is not lit is left alone.
        batch.light = BatchLight::None;
        assert_eq!(probes.bake(&mut Blocks::new(), &mut batch), 0);
        assert!(matches!(batch.light, BatchLight::None));

        // Without volumes nothing stands in for a lightmap: no probe light,
        // where a batch without one is lit by the fallback.
        let none = Probes::new(None);
        batch.light = BatchLight::Lightmap {
            coordinates: vec![[1, 2]; 3],
            light: Vec::new(),
        };
        assert_eq!(none.bake(&mut Blocks::new(), &mut batch), 0);
        assert!(
            matches!(&batch.light, BatchLight::Lightmap { light, .. } if *light == vec![[0; 4]; 3]),
            "{:?}",
            batch.light
        );
        batch.light = BatchLight::Vertex(Vec::new());
        assert_eq!(none.bake(&mut Blocks::new(), &mut batch), 0);
        assert!(
            matches!(&batch.light, BatchLight::Vertex(light) if *light == vec![[36, 36, 36, 255]; 3]),
            "{:?}",
            batch.light
        );
    }
}

#[test]
fn samples_a_lightmap_bilinearly_and_shadows_by_its_mask() {
    let dim = [200, 200, 200];
    let bright = [495, 495, 495];
    // Two blocks side by side: dim and wholly shadowed, then bright and lit.
    let image = |encoding, data: Vec<u8>| LightmapImage {
        encoding,
        level: crate::VtexMip {
            width: 8,
            height: 4,
            data,
        },
    };
    let lightmap = |shadow_mask| Lightmap {
        directional: None,
        irradiance: image(
            Encoding::Bc6h,
            [bc6h_block(dim), bc6h_block(bright)].concat(),
        ),
        shadow: image(
            Encoding::Bc4,
            [[255, 255, 0, 0, 0, 0, 0, 0], [0; 8]].concat(),
        ),
        shadow_mask,
        // The second coordinate only covers half of the texture.
        uv_scale: [1.0, 0.5],
    };
    let shadowed = lightmap([1.0, 0.0, 0.0, 0.0]);
    let mut sampler = LightmapSampler::new(&shadowed);
    let level = |rgb| {
        encode(Sample {
            irradiance: colour(rgb),
            sun: 1.0,
        })[0]
    };
    // Probes darker than the lightmap leave it as it is.
    let unlit = [0; 4];
    let left = sampler.vertex([0, 0], unlit);
    let right = sampler.vertex([u16::MAX, u16::MAX], unlit);
    assert_eq!(left, [level(dim), level(dim), level(dim), 0]);
    assert_eq!(right, [level(bright), level(bright), level(bright), 255]);
    // Half way between the two columns at the block edge: half of each.
    let middle = sampler.vertex([32_768, 0], unlit);
    assert!(left[0] < middle[0] && middle[0] < right[0], "{middle:?}");
    assert!((i16::from(middle[3]) - 128).abs() <= 1, "{middle:?}");

    // Without a channel for the sun nothing is shadowed.
    let open = lightmap([0.0; 4]);
    assert_eq!(LightmapSampler::new(&open).vertex([0, 0], unlit)[3], 255);
}

#[test]
fn the_probes_light_only_what_the_baker_left_unlit() {
    // Exactly the lightmap from BAKED_FROM of the probes up, exactly the
    // probes from UNBAKED_BELOW down, and a smooth step between.
    assert_eq!(unbaked(1.0, 1.0), 0.0);
    assert_eq!(unbaked(BAKED_FROM, 1.0), 0.0);
    assert_eq!(unbaked(0.002, 0.5), 0.0);
    assert_eq!(unbaked(UNBAKED_BELOW, 1.0), 1.0);
    assert_eq!(unbaked(0.0, 0.3), 1.0);
    let between = unbaked(f32::midpoint(UNBAKED_BELOW, BAKED_FROM), 1.0);
    assert!((between - 0.5).abs() < 1e-3, "{between}");
    // Where the probes are as dark as the lightmap, nothing is lifted: a dark
    // room stays dark.
    assert_eq!(unbaked(0.0, 0.0), 0.0);
    assert_eq!(unbaked(1e-5, 2e-3), 0.0);

    // A texel the baker left black and shadowed, under probes that are lit
    // and see the sun, takes the probes' irradiance but stays shadowed: the
    // probes are too coarse to say the sun reaches it. A lit one ignores them.
    let black = [0_u16; 3];
    let lit = [400_u16; 3];
    let image = |encoding, data: Vec<u8>| LightmapImage {
        encoding,
        level: crate::VtexMip {
            width: 8,
            height: 4,
            data,
        },
    };
    let lightmap = Lightmap {
        directional: None,
        irradiance: image(
            Encoding::Bc6h,
            [bc6h_block(black), bc6h_block(lit)].concat(),
        ),
        shadow: image(
            Encoding::Bc4,
            [[255, 255, 0, 0, 0, 0, 0, 0], [0; 8]].concat(),
        ),
        shadow_mask: [1.0, 0.0, 0.0, 0.0],
        uv_scale: [1.0, 1.0],
    };
    let probes = encode(Sample {
        irradiance: [0.5, 0.4, 0.3],
        sun: 1.0,
    });
    let mut sampler = LightmapSampler::new(&lightmap);
    assert_eq!(
        sampler.vertex([0, 0], probes),
        [probes[0], probes[1], probes[2], 0]
    );
    let baked = sampler.vertex([u16::MAX, u16::MAX], [0; 4]);
    assert_eq!(sampler.vertex([u16::MAX, u16::MAX], probes), baked);
}

#[test]
fn extracts_six_face_rgb9e5_probe_volumes_and_collapsed_sun_visibility() {
    let mut assets = source(atlas(2, |_, face| FACES[face]));
    assets.files.insert(
        SHADOWS.to_owned(),
        light_texture(
            20,
            [8, 4, 1],
            VOLUME,
            &[bc7_block(0, 51), bc7_block(0, 201)].concat(),
        ),
    );
    let inner = entity(
        "env_light_probe_volume",
        &with(
            volume([0.0; 3], [0, 0, 0], [2, 1, 1]),
            "indoor_outdoor_level",
            text("2"),
        ),
    );
    let outer = entity(
        "env_light_probe_volume",
        &with(
            volume([0.0; 3], [4, 0, 0], [2, 1, 1]),
            "lightprobetexture_dlshd",
            text(""),
        ),
    );
    let mut report = LightingReport::default();
    let probes = Probes::load(&mut assets, &[outer, inner], Some(0), &mut report).unwrap();
    let volumes = probes.extract_volumes().unwrap();
    assert_eq!(volumes.len(), 2);
    // Inner volume sorts ahead of outer.
    assert_eq!(volumes[0].dimensions, [2, 1, 1]);
    assert_eq!(volumes[0].irradiance_rgb9e5.len(), 2 * 6);
    assert_eq!(volumes[0].sun_dimensions, [1, 1, 1]);
    assert_eq!(volumes[0].sun, vec![255 - 51]);
    for (face, &expected) in FACES.iter().enumerate() {
        assert_eq!(volumes[0].irradiance_rgb9e5[face], rgb9e5(colour(expected)));
    }
    // Outer volume has no shadow atlas, so sun visibility collapses to constant 255.
    assert_eq!(volumes[1].sun_dimensions, [1, 1, 1]);
    assert_eq!(volumes[1].sun, vec![255]);
}
