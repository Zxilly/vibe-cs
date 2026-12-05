//! Synthetic probe atlases built in code: no game bytes are involved.
use super::{
    super::lighting::tests::{Source, entity},
    *,
};
use crate::{
    Kv3Value, SurfaceMaterial,
    map_scene::Encoding,
    material::Transmissive,
    test_support::{
        bc6h_block, bc7_block,
        kv3::{floats, string},
        light_texture,
    },
};

const VOLUME: u16 = 1 << 5;
/// How a probe-lit batch is lit.
const SKY_FLAGS: Flags = Flags {
    sky: true,
    behind: false,
};
const IRRADIANCE: &str = "atlas.vtex";
const SHADOWS: &str = "atlas_dlshd.vtex";

/// What that block reads as.
fn colour(rgb: [u16; 3]) -> [f32; 3] {
    decode_bc6h_block(&bc6h_block(rgb))[0]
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
        ("origin", floats(origin)),
        ("angles", floats([0.0; 3])),
        ("scales", floats([1.0; 3])),
        ("box_mins", floats([-8.0; 3])),
        ("box_maxs", floats([8.0; 3])),
        ("indoor_outdoor_level", string("0")),
        ("lightprobetexture", string(IRRADIANCE)),
        ("lightprobetexture_dlshd", string(SHADOWS)),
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
    let probes = Probes::load(
        source,
        &entities(volumes),
        channel,
        Ambient::default(),
        &mut report,
    )
    .expect("probes");
    assert_eq!(report.unread_probe_volumes, 0, "{report:?}");
    assert_eq!(report.probe_volumes, volumes.len());
    probes
}

fn assert_close(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    }
}

/// A sky brighter below than above.
const SKY: Ambient = Ambient {
    vertical: [-0.25, -0.5, -0.75],
    constant: [0.5; 3],
};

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
    let mut probes = probes.sampler();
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
        let (sample, inside) = probes.sample([0.0; 3], normal, true);
        assert!(inside);
        assert_close(sample.irradiance, colour(FACES[face]));
        // No shadow atlas and no sun channel: nothing shadows the sun.
        assert!((sample.sun - 1.0).abs() < f32::EPSILON);
    }
    // Between faces each weighs the square of its component.
    let (sample, _) = probes.sample([0.0; 3], [0.6, 0.0, -0.8], true);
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
        string("maps\\x/lightmaps/atlas.vtex"),
    );
    let probes = load(&mut source, &[named], None);
    let (sample, _) = probes.sampler().sample([0.0; 3], [0.0, 0.0, 1.0], true);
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
    let mut probes = probes.sampler();
    let up = [0.0, 0.0, 1.0];
    let at =
        |probes: &mut Sampler, x: f32, y: f32| probes.sample([x, y, 0.0], up, true).0.irradiance;
    assert_close(at(&mut probes, 94.0, 0.0), colour(left));
    assert_close(at(&mut probes, 106.0, 0.0), colour(right));
    // Halfway between the last left probe and the first right one.
    assert_close(
        at(&mut probes, 100.0, 0.0),
        mixed(&[(left, 0.5), (right, 0.5)]),
    );
    // At the box's edge the filter stays half a probe inside, clear of the
    // neighbouring volume's probes.
    assert_close(at(&mut probes, 92.0, 0.0), colour(left));

    // Turned a quarter about z, the volume's x runs along the world's y.
    let turned = with(
        volume([100.0, 0.0, 0.0], [4, 0, 0], [8, 4, 1]),
        "angles",
        floats([0.0, 90.0, 0.0]),
    );
    let probes = load(&mut source, &[turned], None);
    let mut probes = probes.sampler();
    assert_close(at(&mut probes, 100.0, -6.0), colour(left));
    assert_close(at(&mut probes, 100.0, 6.0), colour(right));
}

#[test]
fn prefers_inner_and_smaller_volumes_and_leaves_the_sky_to_light_the_rest() {
    let colours = [[495, 0, 0], [0, 495, 0], [0, 0, 495]];
    let mut source = source(atlas(3, |x, _| colours[usize::from(x)]));
    let large = with(
        volume([0.0; 3], [0, 0, 0], [4, 4, 1]),
        "box_maxs",
        floats([40.0, 8.0, 8.0]),
    );
    let small = volume([0.0; 3], [4, 0, 0], [4, 4, 1]);
    let inner = with(
        with(
            volume([24.0, 0.0, 0.0], [8, 0, 0], [4, 4, 1]),
            "box_maxs",
            floats([60.0, 8.0, 8.0]),
        ),
        "indoor_outdoor_level",
        Kv3Value::Integer(2),
    );
    let probes = load(&mut source, &[large, small, inner], None);
    let mut probes = probes.sampler();
    let up = [0.0, 0.0, 1.0];
    let mut at = |x: f32| {
        let (sample, inside) = probes.sample([x, 0.0, 0.0], up, true);
        (sample.irradiance, inside)
    };
    // The smaller of two volumes of one level.
    assert_eq!(at(0.0), (colour(colours[1]), true));
    // The higher level, though it is the larger volume.
    assert_eq!(at(20.0), (colour(colours[2]), true));
    assert_eq!(at(12.0), (colour(colours[0]), true));
    // Outside all of them the sky, here dark, lights the point.
    assert_eq!(at(500.0), ([0.0; 3], false));
    // The skin of a tenth of a unit around a box still counts as inside it.
    assert_eq!(at(84.05), (colour(colours[2]), true));
    assert_eq!(at(84.2), ([0.0; 3], false));
}

#[test]
fn fades_a_combined_volume_over_its_edge_into_the_one_behind_it() {
    let (inner, outer) = ([495, 0, 0], [0, 0, 495]);
    let colours = [inner, outer];
    let mut nested = source(atlas(2, |x, _| colours[usize::from(x)]));
    // An inner volume from -8 to 8 that fades over 4 units on x, inside an
    // outer one from -40 to 40.
    let faded = with(
        volume([0.0; 3], [0, 0, 0], [4, 4, 1]),
        "indoor_outdoor_level",
        Kv3Value::Integer(1),
    );
    let mut faded = faded;
    faded.push(("edge_fade_dists", floats([4.0, 0.0, 0.0])));
    let outer_volume = with(
        with(
            volume([0.0; 3], [4, 0, 0], [4, 4, 1]),
            "box_mins",
            floats([-40.0; 3]),
        ),
        "box_maxs",
        floats([40.0; 3]),
    );
    let up = [0.0, 0.0, 1.0];
    let probes = load(&mut nested, &[faded.clone(), outer_volume.clone()], None);
    let mut sampler = probes.sampler();
    let mut at = |x: f32| sampler.sample([x, 0.0, 0.0], up, true);
    // Beyond the fade band the inner volume alone.
    assert_eq!(at(0.0).0.irradiance, colour(inner));
    // Half way through the band, in units of the box: smoothstep of a half.
    let (sample, covered) = at(8.1 - 2.0);
    assert!(covered);
    assert_close(sample.irradiance, mixed(&[(inner, 0.5), (outer, 0.5)]));
    // Where the band begins, outside the box by its skin, the outer one alone.
    assert_close(at(8.1).0.irradiance, colour(outer));

    // A plain light probe volume ends at its box whatever it says.
    let mut files = source(atlas(2, |x, _| colours[usize::from(x)]));
    let probes = Probes::load(
        &mut files,
        &[
            entity("env_light_probe_volume", &faded),
            entity("env_combined_light_probe_volume", &outer_volume),
        ],
        None,
        Ambient::default(),
        &mut LightingReport::default(),
    )
    .expect("probes");
    assert_eq!(
        probes
            .sampler()
            .sample([6.1, 0.0, 0.0], up, true)
            .0
            .irradiance,
        colour(inner)
    );
}

#[test]
fn fills_what_the_volumes_leave_with_the_sky_and_the_unshadowed_sun() {
    let mut source = source(atlas(1, |_, face| FACES[face]));
    source.files.insert(
        SHADOWS.to_owned(),
        light_texture(20, [4, 4, 1], VOLUME, &bc7_block(2, 255)),
    );
    let mut faded = volume([0.0; 3], [0; 3], [4, 4, 1]);
    faded.push(("edge_fade_dists", floats([16.0, 16.0, 16.0])));
    let mut report = LightingReport::default();
    let probes =
        Probes::load(&mut source, &entities(&[faded]), Some(2), SKY, &mut report).expect("probes");
    let mut sampler = probes.sampler();
    let up = [0.0, 0.0, 1.0];
    // Wholly outside: the sky, the sun unshadowed.
    let (sample, covered) = sampler.sample([100.0, 0.0, 0.0], up, true);
    assert!(!covered);
    assert_eq!(
        sample,
        Sample {
            irradiance: SKY.at(up),
            sun: 1.0
        }
    );
    // A box that fades over its whole width covers its middle by the
    // smoothstep of half its width and the skin: the sky fills in the rest,
    // and the shadow counts by the volume's share.
    let (sample, covered) = sampler.sample([0.0, 0.0, 0.0], up, true);
    let fade = 0.5_f32 + 0.1 / 16.0;
    let share = fade * fade * (3.0 - 2.0 * fade);
    assert!(!covered);
    let expected: [f32; 3] =
        std::array::from_fn(|i| share * colour(FACES[2])[i] + (1.0 - share) * SKY.at(up)[i]);
    assert_close(sample.irradiance, expected);
    assert!((sample.sun - (1.0 - share)).abs() < 1e-4, "{}", sample.sun);
    // A lightmap's stand-in there is the volume's share alone, and wholly
    // outside it is none: the sky never fills in for a lightmap.
    let below = |x: f32| [x, 0.0, -PROBE_LIFT];
    let mut light = [[0; 4]; 2];
    let uncovered = sampler.light(Job {
        vertices: (&[below(0.0), below(100.0)], &[up; 2]),
        light: &mut light,
        shadows: &mut [],
        back_light: &mut [],
        flags: Flags {
            sky: false,
            ..SKY_FLAGS
        },
    });
    assert_eq!(uncovered, 2);
    let expected = encode(Sample {
        irradiance: colour(FACES[2]).map(|part| share * part),
        sun: 1.0 - share,
    });
    assert!(
        light[0]
            .iter()
            .zip(expected)
            .all(|(&found, expected)| found.abs_diff(expected) <= 1),
        "{light:?} {expected:?}"
    );
    assert_eq!(light[1], [0, 0, 0, 255]);
}

#[test]
fn does_not_resize_a_volume_by_the_entitys_scale() {
    let (left, right) = ([495, 0, 0], [0, 495, 0]);
    let mut source = source(atlas(2, |x, _| [left, right][usize::from(x)]));
    let plain = volume([0.0; 3], [0, 0, 0], [8, 4, 1]);
    let scaled = with(plain.clone(), "scales", floats([2.0; 3]));
    let up = [0.0, 0.0, 1.0];
    let plain = load(&mut source, &[plain], None);
    let scaled = load(&mut source, &[scaled], None);
    let (mut plain, mut scaled) = (plain.sampler(), scaled.sampler());
    for x in [-7.0, -3.0, 0.0, 5.0, 7.9] {
        assert_eq!(
            scaled.sample([x, 0.0, 0.0], up, true),
            plain.sample([x, 0.0, 0.0], up, true)
        );
    }
    // Twice as large it would hold this point.
    assert!(!scaled.sample([12.0, 0.0, 0.0], up, true).1);
}

#[test]
fn bakes_a_large_batch_on_several_threads_as_on_one() {
    let mut source = source(atlas(1, |_, face| FACES[face]));
    let mut faded = volume([0.0; 3], [0; 3], [4, 4, 1]);
    faded.push(("edge_fade_dists", floats([4.0, 4.0, 4.0])));
    let probes = load(&mut source, &[faded], None);
    // A fan of thin triangles across and beyond the box, more vertices than
    // one thread takes.
    let count = 3 * JOB_VERTICES + 7;
    #[allow(clippy::cast_precision_loss, reason = "a small test count")]
    let positions = (0..count)
        .map(|i| {
            let t = i as f32 / count as f32;
            [
                -20.0 + 40.0 * t,
                (t * 31.0).sin() * 6.0,
                (t * 17.0).cos() * 6.0,
            ]
        })
        .collect::<Vec<_>>();
    let triangles = (0..u32::try_from(count).unwrap() - 2)
        .map(|i| [i, i + 1, i + 2])
        .collect::<Vec<_>>();
    let mut batch = MapRenderBatch {
        material: String::new(),
        surface: surface(),
        overlay: false,
        overlay_order: 0,
        normals: positions
            .iter()
            .map(|&[x, y, z]| {
                let length = (x * x + y * y + z * z).sqrt();
                [x / length, y / length, z / length]
            })
            .collect(),
        positions,
        uvs: Vec::new(),
        tints: Vec::new(),
        uvs2: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        light: BatchLight::Vertex(Vec::new()),
        shadows: Vec::new(),
        back_light: Vec::new(),
        triangles,
    };
    let outside = probes.bake(std::slice::from_mut(&mut batch), false);
    let mut alone = vec![[0; 4]; count];
    let expected = probes.sampler().light(Job {
        vertices: (&batch.positions, &batch.normals),
        light: &mut alone,
        shadows: &mut [],
        back_light: &mut [],
        flags: SKY_FLAGS,
    });
    assert_eq!(outside, expected);
    assert!(0 < outside && outside < count as u64);
    assert!(matches!(&batch.light, BatchLight::Vertex(light) if *light == alone));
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
        let (sample, _) = probes.sampler().sample([0.0; 3], [0.0, 0.0, 1.0], true);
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
            .sampler()
            .sample([0.0; 3], [0.0, 0.0, 1.0], true)
            .0
            .sun
            - 1.0)
            .abs()
            < f32::EPSILON
    );
}

#[test]
fn counts_volumes_that_cannot_be_read_and_leaves_the_sky_to_light_without_any() {
    let mut source = source(atlas(1, |_, face| FACES[face]));
    // Five slices cannot be six faces.
    source.files.insert(
        "five.vtex".to_owned(),
        light_texture(19, [4, 4, 5], VOLUME, &[0; 80]),
    );
    let broken = |key: &str, value: Kv3Value| with(volume([0.0; 3], [0; 3], [4, 4, 1]), key, value);
    let volumes = [
        broken("lightprobetexture", string("absent.vtex")),
        broken("lightprobetexture", string("five.vtex")),
        broken("box_maxs", floats([-8.0; 3])),
        broken("light_probe_size_x", Kv3Value::Integer(0)),
    ];
    let mut report = LightingReport::default();
    let probes =
        Probes::load(&mut source, &entities(&volumes), Some(0), SKY, &mut report).expect("probes");
    assert_eq!((report.probe_volumes, report.unread_probe_volumes), (0, 4));
    assert!(report.fallbacks.contains_key(&LightingFallback::Probes));
    // Without volumes the sky lights everything, and nothing shadows the sun.
    let (sample, inside) = probes.sampler().sample([0.0; 3], [0.0, 0.0, -1.0], true);
    assert_eq!(
        sample,
        Sample {
            irradiance: [0.75, 1.0, 1.25],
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
            string("second.vtex"),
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
        let probes = Probes::load_within(
            &mut source,
            &volumes,
            Some(0),
            Ambient::default(),
            &mut report,
            budget,
        )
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
        shader: "test".to_owned(),
        model_tint_amount: 0.0,
        ..SurfaceMaterial::default()
    }
}

#[test]
fn bakes_each_vertex_with_its_normal() {
    let positions = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]];

    // Facing up takes +Z, facing down -Z; the probes are sampled off the surface.
    let mut source = source(atlas(1, |_, face| FACES[face]));
    let probes = load(&mut source, &[volume([0.0; 3], [0; 3], [4, 4, 1])], None);
    let bake = |probes: &Probes, batch: &mut MapRenderBatch| {
        probes.bake(std::slice::from_mut(batch), false)
    };
    for (up, face) in [(1.0, 2), (-1.0, 5)] {
        let mut batch = MapRenderBatch {
            material: String::new(),
            surface: surface(),
            overlay: false,
            overlay_order: 0,
            positions: positions.to_vec(),
            normals: vec![[0.0, 0.0, up]; 3],
            uvs: Vec::new(),
            tints: Vec::new(),
            uvs2: Vec::new(),
            paint: Vec::new(),
            colors: Vec::new(),
            light: BatchLight::Vertex(Vec::new()),
            shadows: Vec::new(),
            back_light: Vec::new(),
            triangles: vec![[0, 1, 2]],
        };
        // All three corners stay inside the box when lifted off the surface.
        assert_eq!(bake(&probes, &mut batch), 0);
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
        assert_eq!(bake(&probes, &mut batch), 3);
        // A lightmapped batch keeps its coordinates and gets the probe light
        // beside them; outside every volume that is none, not the sky's.
        batch.light = BatchLight::Lightmap {
            coordinates: vec![[1, 2]; 3],
            light: Vec::new(),
        };
        assert_eq!(bake(&probes, &mut batch), 3);
        assert!(
            matches!(&batch.light, BatchLight::Lightmap { coordinates, light }
                if *coordinates == vec![[1, 2]; 3] && *light == vec![[0, 0, 0, 255]; 3]),
            "{:?}",
            batch.light
        );
        // A batch that is not lit is left alone.
        batch.light = BatchLight::None;
        assert_eq!(bake(&probes, &mut batch), 0);
        assert!(matches!(batch.light, BatchLight::None));

        // Without volumes nothing stands in for a lightmap, where a batch
        // without one is lit by the sky.
        let none = Probes::new(None, SKY);
        batch.light = BatchLight::Lightmap {
            coordinates: vec![[1, 2]; 3],
            light: Vec::new(),
        };
        assert_eq!(bake(&none, &mut batch), 3);
        assert!(
            matches!(&batch.light, BatchLight::Lightmap { light, .. } if *light == vec![[0, 0, 0, 255]; 3]),
            "{:?}",
            batch.light
        );
        batch.light = BatchLight::Vertex(Vec::new());
        assert_eq!(bake(&none, &mut batch), 3);
        let sky = encode(Sample {
            irradiance: SKY.at([0.0, 0.0, if face == 2 { 1.0 } else { -1.0 }]),
            sun: 1.0,
        });
        assert!(
            matches!(&batch.light, BatchLight::Vertex(light) if *light == vec![sky; 3]),
            "{:?}",
            batch.light
        );
    }
}

#[test]
fn samples_a_lightmap_bilinearly_and_shadows_by_its_sun_channel() {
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
    let shadowed = Lightmap {
        irradiance: image(
            Encoding::Bc6h,
            [bc6h_block(dim), bc6h_block(bright)].concat(),
        ),
        shadow: image(
            Encoding::Bc4,
            [[255, 255, 0, 0, 0, 0, 0, 0], [0; 8]].concat(),
        ),
        // The second coordinate only covers half of the texture.
        sun_channel: Some(0),
        uv_scale: [1.0, 0.5],
    };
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
        irradiance: image(
            Encoding::Bc6h,
            [bc6h_block(black), bc6h_block(lit)].concat(),
        ),
        shadow: image(
            Encoding::Bc4,
            [[255, 255, 0, 0, 0, 0, 0, 0], [0; 8]].concat(),
        ),
        sun_channel: Some(0),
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
fn bakes_every_shadow_channel_and_the_back_of_a_surface_lit_from_behind() {
    let mut source = source(atlas(1, |_, face| FACES[face]));
    // Channel 2 at 205 everywhere, the others at 1.
    source.files.insert(
        SHADOWS.to_owned(),
        light_texture(20, [4, 4, 1], VOLUME, &bc7_block(2, 205)),
    );
    let probes = load(&mut source, &[volume([0.0; 3], [0; 3], [4, 4, 1])], Some(0));
    let transmissive = SurfaceMaterial {
        transmissive: Some(Transmissive {
            texture: None,
            corrected: false,
            adjust: None,
        }),
        ..surface()
    };
    let two_sided = |keep_back_normals: bool| SurfaceMaterial {
        two_sided: true,
        keep_back_normals,
        ..surface()
    };
    let batch = |light: BatchLight, surface: &SurfaceMaterial| MapRenderBatch {
        material: String::new(),
        surface: surface.clone(),
        overlay: false,
        overlay_order: 0,
        positions: vec![[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        uvs: Vec::new(),
        tints: Vec::new(),
        uvs2: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        light,
        shadows: Vec::new(),
        back_light: Vec::new(),
        triangles: vec![[0, 1, 2]],
    };
    let mut batches = [
        batch(BatchLight::Vertex(Vec::new()), &surface()),
        batch(BatchLight::Vertex(Vec::new()), &transmissive),
        batch(
            BatchLight::Stream(vec![[10, 20, 30, 255]; 3]),
            &transmissive,
        ),
        batch(
            BatchLight::Lightmap {
                coordinates: vec![[0; 2]; 3],
                light: Vec::new(),
            },
            &transmissive,
        ),
        batch(BatchLight::Vertex(Vec::new()), &two_sided(false)),
        batch(BatchLight::Vertex(Vec::new()), &two_sided(true)),
    ];
    assert_eq!(probes.bake(&mut batches, true), 0);
    let [front, both, streamed, lightmapped, back_faces, kept] = &batches;
    let sun = 254;
    let up = encode(Sample {
        irradiance: colour(FACES[2]),
        sun: 1.0,
    });
    assert!(
        matches!(&front.light, BatchLight::Vertex(light) if *light == vec![[up[0], up[1], up[2], sun]; 3])
    );
    assert_eq!(front.shadows, vec![[1, 1, 205, 1]; 3]);
    assert_eq!(front.back_light, [] as [[u8; 4]; 0]);
    // The light from above in front, and from below behind.
    assert!(
        matches!(&both.light, BatchLight::Vertex(light) if *light == vec![[up[0], up[1], up[2], sun]; 3])
    );
    let down = encode(Sample {
        irradiance: colour(FACES[5]),
        sun: 0.0,
    });
    assert_ne!(down, up);
    assert_eq!(both.back_light, vec![down; 3]);
    assert_eq!(both.shadows, vec![[1, 1, 205, 1]; 3]);
    // The back faces of a two-sided surface take the light from below, unless
    // they keep the front's normal.
    assert_eq!(back_faces.back_light, vec![down; 3]);
    assert_eq!(kept.back_light, [] as [[u8; 4]; 0]);
    // A stream keeps its light and the whole sun, without baked shadows.
    assert!(
        matches!(&streamed.light, BatchLight::Stream(light) if *light == vec![[10, 20, 30, 255]; 3])
    );
    assert_eq!(streamed.shadows, [] as [[u8; 4]; 0]);
    // The lightmap holds a lightmapped surface's shadows. Neither takes the
    // probes' light from behind.
    assert_eq!(lightmapped.shadows, [] as [[u8; 4]; 0]);
    for batch in [streamed, lightmapped] {
        assert_eq!(batch.back_light, [] as [[u8; 4]; 0]);
    }
    // Without lights that have them, no shadows are baked.
    let mut batches = [batch(BatchLight::Vertex(Vec::new()), &surface())];
    probes.bake(&mut batches, false);
    assert_eq!(batches[0].shadows, [] as [[u8; 4]; 0]);
}
