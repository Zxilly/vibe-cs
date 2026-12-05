//! Synthetic probe atlases built in code: no game bytes are involved.
use super::{
    super::lighting::tests::{Source, entity, numbers, text},
    *,
};
use crate::{
    Kv3Value, SurfaceMaterial, map_scene::MapMaterialResponse, material::AlphaMode,
    test_support::light_texture,
};

const VOLUME: u16 = 1 << 5;
const IRRADIANCE: &str = "atlas.vtex";
const SHADOWS: &str = "atlas_dlshd.vtex";

/// A BC6H block of one colour: mode 3, both endpoints equal, every index zero.
fn bc6h_block(rgb: [u16; 3]) -> [u8; 16] {
    let mut bits = 0x03_u128;
    for (i, value) in (0_u32..).zip(rgb.into_iter().chain(rgb)) {
        bits |= u128::from(value) << (5 + 10 * i);
    }
    bits.to_le_bytes()
}

/// What that block reads as.
fn colour(rgb: [u16; 3]) -> [f32; 3] {
    decode_bc6h_block(&bc6h_block(rgb))[0]
}

/// A BC7 block of one value in every channel but `channel`, which holds
/// `value`: mode 6, both endpoints equal, every index zero. Odd values only, as
/// the shared low bit is one.
fn bc7_block(channel: usize, value: u8) -> [u8; 16] {
    let mut bits = 1_u128 << 6;
    for i in 0..4_u32 {
        let stored = if i as usize == channel { value } else { 1 };
        for end in 0..2 {
            bits |= u128::from(stored >> 1) << (7 + 14 * i + 7 * end);
        }
    }
    bits |= 0b11 << 63;
    bits.to_le_bytes()
}

/// The six faces of an ambient cube, +X +Y +Z -X -Y -Z, told apart by colour.
const FACES: [[u16; 3]; 6] = [
    [495, 0, 0],
    [0, 495, 0],
    [0, 0, 495],
    [400, 400, 0],
    [0, 400, 400],
    [400, 0, 400],
];

/// An atlas `blocks` blocks wide with one slice for each face. `texel` colours
/// the block at `(x, face)`.
fn atlas(blocks: u16, texel: impl Fn(u16, usize) -> [u16; 3]) -> Vec<u8> {
    let data: Vec<u8> = (0..6)
        .flat_map(|face| {
            (0..blocks)
                .flat_map(|x| bc6h_block(texel(x, face)))
                .collect::<Vec<_>>()
        })
        .collect();
    light_texture(19, [blocks * 4, 4, 6], VOLUME, &data)
}

fn source(irradiance: Vec<u8>) -> Source {
    let mut source = Source::default();
    source.files.insert(IRRADIANCE.to_owned(), irradiance);
    source
}

/// The key values of a volume.
type Keys = Vec<(&'static str, Kv3Value)>;

/// A volume of `size` probes at `offset` whose box spans -8 to 8 around
/// `origin`. Its keys are spelled as the shipped files spell them.
fn volume(origin: [f32; 3], offset: [i64; 3], size: [i64; 3]) -> Keys {
    let mut values = vec![
        ("origin", numbers(origin)),
        ("angles", numbers([0.0; 3])),
        ("scales", numbers([1.0; 3])),
        ("box_mins", numbers([-8.0; 3])),
        ("box_maxs", numbers([8.0; 3])),
        ("indoor_outdoor_level", text("0")),
        ("lightprobetexture", text(IRRADIANCE)),
        ("lightprobetexture_dlshd", text(SHADOWS)),
    ];
    for (key, value) in [
        "light_probe_atlas_x",
        "light_probe_atlas_Y",
        "light_probe_atlas_Z",
    ]
    .into_iter()
    .zip(offset)
    {
        values.push((key, Kv3Value::Integer(value)));
    }
    for (key, value) in [
        "light_probe_size_x",
        "light_probe_size_y",
        "light_probe_size_z",
    ]
    .into_iter()
    .zip(size)
    {
        values.push((key, Kv3Value::Integer(value)));
    }
    values
}

/// Replace one key of a volume.
fn with(mut volume: Keys, key: &str, value: Kv3Value) -> Keys {
    let slot = volume
        .iter_mut()
        .find(|(name, _)| *name == key)
        .expect("a key of the volume");
    slot.1 = value;
    volume
}

fn entities(volumes: &[Keys]) -> Vec<Entity> {
    volumes
        .iter()
        .map(|values| entity("env_combined_light_probe_volume", values))
        .collect()
}

fn load(source: &mut Source, volumes: &[Keys], channel: Option<usize>) -> Probes {
    let mut report = LightingReport::default();
    let probes = Probes::load(source, &entities(volumes), channel, &mut report).expect("probes");
    assert_eq!(report.unread_probe_volumes, 0, "{report:?}");
    assert_eq!(report.probe_volumes, volumes.len());
    probes
}

fn assert_close(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    }
}

fn mixed(parts: &[([u16; 3], f32)]) -> [f32; 3] {
    parts.iter().fold([0.0; 3], |sum, &(rgb, share)| {
        let colour = colour(rgb);
        std::array::from_fn(|i| sum[i] + share * colour[i])
    })
}

#[test]
fn reads_the_faces_of_the_ambient_cube_that_a_normal_points_into() {
    let mut source = source(atlas(1, |_, face| FACES[face]));
    let probes = load(&mut source, &[volume([0.0; 3], [0; 3], [4, 4, 1])], None);
    for (face, normal) in [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [-1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, -1.0],
    ]
    .into_iter()
    .enumerate()
    {
        let (sample, inside) = probes.sample(&mut Blocks::new(), [0.0; 3], normal);
        assert!(inside);
        assert_close(sample.irradiance, colour(FACES[face]));
        // No shadow atlas and no sun channel: nothing shadows the sun.
        assert!((sample.sun - 1.0).abs() < f32::EPSILON);
    }
    // Between faces each weighs the square of its component.
    let (sample, _) = probes.sample(&mut Blocks::new(), [0.0; 3], [0.6, 0.0, -0.8]);
    assert_close(
        sample.irradiance,
        mixed(&[(FACES[0], 0.36), (FACES[5], 0.64)]),
    );
}

#[test]
fn reads_atlases_that_a_map_names_with_backslashes() {
    let mut source = Source::default();
    source.files.insert(
        "maps/x/lightmaps/atlas.vtex".to_owned(),
        atlas(1, |_, face| FACES[face]),
    );
    let named = with(
        volume([0.0; 3], [0; 3], [4, 4, 1]),
        "lightprobetexture",
        text("maps\\x/lightmaps/atlas.vtex"),
    );
    let probes = load(&mut source, &[named], None);
    let (sample, _) = probes.sample(&mut Blocks::new(), [0.0; 3], [0.0, 0.0, 1.0]);
    assert_close(sample.irradiance, colour(FACES[2]));
}

#[test]
fn filters_within_the_volumes_own_probes_and_turns_with_it() {
    let (left, right, other) = ([495, 0, 0], [0, 495, 0], [0, 0, 495]);
    // Twelve probes along x: other, left, right.
    let colours = [other, left, right];
    let mut source = source(atlas(3, |x, _| colours[usize::from(x)]));
    // The volume holds the eight probes from atlas x 4: four left, four right.
    let eight = volume([100.0, 0.0, 0.0], [4, 0, 0], [8, 4, 1]);
    let probes = load(&mut source, &[eight], None);
    let up = [0.0, 0.0, 1.0];
    let at = |probes: &Probes, x: f32, y: f32| {
        probes
            .sample(&mut Blocks::new(), [x, y, 0.0], up)
            .0
            .irradiance
    };
    assert_close(at(&probes, 94.0, 0.0), colour(left));
    assert_close(at(&probes, 106.0, 0.0), colour(right));
    // Halfway between the last left probe and the first right one.
    assert_close(at(&probes, 100.0, 0.0), mixed(&[(left, 0.5), (right, 0.5)]));
    // At the box's edge the filter stays half a probe inside, clear of the
    // neighbouring volume's probes.
    assert_close(at(&probes, 92.0, 0.0), colour(left));

    // Turned a quarter about z, the volume's x runs along the world's y.
    let turned = with(
        volume([100.0, 0.0, 0.0], [4, 0, 0], [8, 4, 1]),
        "angles",
        numbers([0.0, 90.0, 0.0]),
    );
    let probes = load(&mut source, &[turned], None);
    assert_close(at(&probes, 100.0, -6.0), colour(left));
    assert_close(at(&probes, 100.0, 6.0), colour(right));
}

#[test]
fn prefers_inner_and_smaller_volumes_and_falls_back_to_the_nearest() {
    let colours = [[495, 0, 0], [0, 495, 0], [0, 0, 495]];
    let mut source = source(atlas(3, |x, _| colours[usize::from(x)]));
    let large = with(
        volume([0.0; 3], [0, 0, 0], [4, 4, 1]),
        "box_maxs",
        numbers([40.0, 8.0, 8.0]),
    );
    let small = volume([0.0; 3], [4, 0, 0], [4, 4, 1]);
    let inner = with(
        with(
            volume([24.0, 0.0, 0.0], [8, 0, 0], [4, 4, 1]),
            "box_maxs",
            numbers([60.0, 8.0, 8.0]),
        ),
        "indoor_outdoor_level",
        Kv3Value::Integer(2),
    );
    let probes = load(&mut source, &[large, small, inner], None);
    let up = [0.0, 0.0, 1.0];
    let at = |x: f32| {
        let (sample, inside) = probes.sample(&mut Blocks::new(), [x, 0.0, 0.0], up);
        (sample.irradiance, inside)
    };
    // The smaller of two volumes of one level.
    assert_eq!(at(0.0), (colour(colours[1]), true));
    // The higher level, though it is the larger volume.
    assert_eq!(at(20.0), (colour(colours[2]), true));
    assert_eq!(at(12.0), (colour(colours[0]), true));
    // Outside all of them the nearest answers.
    assert_eq!(at(500.0), (colour(colours[2]), false));
}

#[test]
fn shadows_the_sun_by_its_channel_of_the_shadow_atlas() {
    let mut source = source(atlas(1, |_, face| FACES[face]));
    // One slice: the shadow atlas holds no faces.
    source.files.insert(
        SHADOWS.to_owned(),
        light_texture(20, [4, 4, 1], VOLUME, &bc7_block(2, 205)),
    );
    let whole = || volume([0.0; 3], [0; 3], [4, 4, 1]);
    for (channel, expected) in [
        (Some(2), 1.0 - 205.0 / 255.0),
        (Some(0), 1.0 - 1.0 / 255.0),
        (None, 1.0),
    ] {
        let probes = load(&mut source, &[whole()], channel);
        let (sample, _) = probes.sample(&mut Blocks::new(), [0.0; 3], [0.0, 0.0, 1.0]);
        assert!(
            (sample.sun - expected).abs() < 1e-4,
            "{channel:?} {}",
            sample.sun
        );
    }
    // A shadow atlas laid out otherwise is not trusted.
    source.files.insert(
        SHADOWS.to_owned(),
        light_texture(20, [4, 4, 2], VOLUME, &bc7_block(2, 205).repeat(2)),
    );
    let probes = load(&mut source, &[whole()], Some(2));
    assert!(
        (probes
            .sample(&mut Blocks::new(), [0.0; 3], [0.0, 0.0, 1.0])
            .0
            .sun
            - 1.0)
            .abs()
            < f32::EPSILON
    );
}

#[test]
fn packs_native_hdr_at_black_the_shared_exponent_carry_and_saturation() {
    assert_eq!(artifact::rgb9e5([0.0; 3]), 0);
    assert_eq!(artifact::rgb9e5([2.0_f32.powi(-24), 0.0, 0.0]), 1);
    assert_eq!(
        artifact::rgb9e5([1.0, 0.5, 0.25]),
        (16 << 27) | (64 << 18) | (128 << 9) | 256
    );
    assert_eq!(artifact::rgb9e5([0.9999, 0.0, 0.0]), (16 << 27) | 256);
    assert_eq!(artifact::rgb9e5([65504.0; 3]), u32::MAX);
}

#[test]
fn crops_the_selected_native_sun_channel_and_collapses_uniform_volumes() {
    use crate::map_light_probes::{FORMAT, Manifest};

    let mut source = source(atlas(3, |_, face| FACES[face]));
    let blocks: Vec<_> = [51, 205, 13]
        .into_iter()
        .flat_map(|v| bc7_block(2, v))
        .collect();
    source.files.insert(
        SHADOWS.to_owned(),
        light_texture(20, [12, 4, 1], VOLUME, &blocks),
    );
    let mixed = volume([0.0; 3], [3, 2, 0], [3, 2, 1]);
    let uniform = volume([32.0, 0.0, 0.0], [8, 0, 0], [4, 4, 1]);
    let unshadowed = with(
        volume([64.0, 0.0, 0.0], [0; 3], [4, 4, 1]),
        "lightprobetexture_dlshd",
        text(""),
    );
    let volumes = [mixed, uniform, unshadowed];
    let bytes = load(&mut source, &volumes, None).encode().unwrap();
    let (manifest, bin) = FORMAT.open::<Manifest>(&bytes).unwrap();
    assert!(
        manifest
            .volumes
            .iter()
            .all(|v| v.sun_dimensions == [1; 3] && bin[v.sun] == 255)
    );
    let bytes = load(&mut source, &volumes, Some(2)).encode().unwrap();
    crate::validate_map_light_probes(&bytes).unwrap();
    let (manifest, bin) = FORMAT.open::<Manifest>(&bytes).unwrap();
    let probes = &manifest.volumes;
    assert_eq!(probes[0].dimensions, [3, 2, 1]);
    assert_eq!(&bin[probes[0].sun..][..6], &[204, 50, 50, 204, 50, 50]);
    assert_eq!(probes[1].sun_dimensions, [1; 3]);
    assert_eq!(bin[probes[1].sun], 242);
    assert_eq!(bin[probes[2].sun], 255);
    let cube = &bin[probes[0].irradiance..][..24];
    for (face, bytes) in FACES.iter().zip(cube.as_chunks::<4>().0) {
        assert_eq!(u32::from_le_bytes(*bytes), artifact::rgb9e5(colour(*face)));
    }
}

#[test]
fn counts_volumes_that_cannot_be_read_and_stands_in_for_none() {
    let mut source = source(atlas(1, |_, face| FACES[face]));
    // Five slices cannot be six faces.
    source.files.insert(
        "five.vtex".to_owned(),
        light_texture(19, [4, 4, 5], VOLUME, &[0; 80]),
    );
    let broken = |key: &str, value: Kv3Value| with(volume([0.0; 3], [0; 3], [4, 4, 1]), key, value);
    let volumes = [
        broken("lightprobetexture", text("absent.vtex")),
        broken("lightprobetexture", text("five.vtex")),
        broken("box_maxs", numbers([-8.0; 3])),
        broken("light_probe_size_x", Kv3Value::Integer(0)),
        broken("light_probe_atlas_x", Kv3Value::Integer(1)),
        broken("light_probe_atlas_Z", Kv3Value::Integer(1)),
    ];
    let mut report = LightingReport::default();
    let probes =
        Probes::load(&mut source, &entities(&volumes), Some(0), &mut report).expect("probes");
    assert_eq!((report.probe_volumes, report.unread_probe_volumes), (0, 6));
    assert!(report.fallbacks.contains_key(&LightingFallback::Probes));
    let (sample, inside) = probes.sample(&mut Blocks::new(), [0.0; 3], [0.0, 0.0, 1.0]);
    assert_eq!(
        sample,
        Sample {
            irradiance: [0.5; 3],
            sun: 1.0
        }
    );
    assert!(!inside);
}

#[test]
fn keeps_no_more_atlas_bytes_than_its_budget() {
    // 96 bytes of irradiance each, and 16 of shadows that both share.
    let irradiance = atlas(1, |_, face| FACES[face]);
    let mut source = source(irradiance.clone());
    source.files.insert("second.vtex".to_owned(), irradiance);
    source.files.insert(
        SHADOWS.to_owned(),
        light_texture(20, [4, 4, 1], VOLUME, &bc7_block(0, 255)),
    );
    let volumes = entities(&[
        volume([0.0; 3], [0; 3], [4, 4, 1]),
        with(
            volume([100.0, 0.0, 0.0], [0; 3], [4, 4, 1]),
            "lightprobetexture",
            text("second.vtex"),
        ),
    ]);
    // Budget, volumes kept, volumes counted, shadow atlases kept.
    for (budget, kept, unread, shadows) in [
        (208, 2, 0, 1),
        (207, 1, 1, 1),
        (111, 1, 1, 0),
        (95, 0, 2, 0),
    ] {
        let mut report = LightingReport::default();
        let probes = Probes::load_within(&mut source, &volumes, Some(0), &mut report, budget)
            .expect("probes");
        assert_eq!(
            (report.probe_volumes, report.unread_probe_volumes),
            (kept, unread),
            "{budget}"
        );
        assert_eq!(probes.shadows.len(), shadows, "{budget}");
        assert_eq!(
            report.fallbacks.contains_key(&LightingFallback::Probes),
            budget < 208,
            "{budget}"
        );
    }
}

#[test]
fn stores_irradiance_as_its_square_root_over_four() {
    let light = |irradiance: [f32; 3], sun: f32| encode(Sample { irradiance, sun });
    assert_eq!(light([0.0, 1.0, 4.0], 1.0), [0, 128, 255, 255]);
    assert_eq!(light([0.25, 9.0, -1.0], 0.5), [64, 255, 0, 128]);
}

fn surface() -> SurfaceMaterial {
    SurfaceMaterial {
        wetness: None,
        shader: "test".to_owned(),
        color_texture: None,
        tint: [1.0; 3],
        model_tint_amount: 0.0,
        tint_mask: None,
        alpha: AlphaMode::Opaque,
        opacity: 1.0,
        two_sided: false,
        dont_flip_backface_normals: false,
        no_shadow_cast: false,
        alpha_edge_strength: None,
        uv_model_scale_axes: [None; 2],
        two_texture: None,
        overlay: false,
        second_uv_set: false,
        surface_layers: Vec::new(),
        uv_scale: [1.0; 2],
        uv_offset: [0.0; 2],
        unlit: false,
        scroll: [0.0; 2],
        animation: None,
        blend: None,
        color_adjust: Vec::new(),
        water: None,
        lift: 0.0,
    }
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
        let mut batch = MapRenderBatch {
            distance_fade: None,
            material: String::new(),
            surface: surface(),
            response: MapMaterialResponse::default(),
            overlay: false,
            overlay_order: 0,
            positions: positions[..3].to_vec(),
            normals: Vec::new(),
            uvs: Vec::new(),
            tints: Vec::new(),
            uvs2: Vec::new(),
            paint: Vec::new(),
            colors: Vec::new(),
            light: BatchLight::Vertex(Vec::new()),
            triangles: vec![triangle],
        };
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
            matches!(&batch.light, BatchLight::Vertex(light) if *light == vec![[90, 90, 90, 255]; 3]),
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
