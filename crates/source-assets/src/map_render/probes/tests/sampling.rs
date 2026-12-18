//! Ambient cube sampling, volume selection, shadows, budgets, and encoding tests.
use super::*;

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
    assert_eq!(rgb9e5([0.0; 3]), 0);
    assert_eq!(rgb9e5([2.0_f32.powi(-24), 0.0, 0.0]), 1);
    assert_eq!(
        rgb9e5([1.0, 0.5, 0.25]),
        (16 << 27) | (64 << 18) | (128 << 9) | 256
    );
    assert_eq!(rgb9e5([0.9999, 0.0, 0.0]), (16 << 27) | 256);
    assert_eq!(rgb9e5([65504.0; 3]), u32::MAX);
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
fn stores_vertex_irradiance_as_its_square_root_over_twenty_five() {
    let light = |irradiance: [f32; 3], sun: f32| encode(Sample { irradiance, sun });
    assert_eq!(light([0.0, 1.0, 25.0], 1.0), [0, 51, 255, 255]);
    assert_eq!(light([4.0, 30.0, -1.0], 0.5), [102, 255, 0, 128]);
    // The actor grid keeps its own range of four.
    let grid =
        |irradiance: [f32; 3], sun: f32| super::super::encode_grid(Sample { irradiance, sun });
    assert_eq!(grid([0.0, 1.0, 4.0], 1.0), [0, 128, 255, 255]);
}

#[test]
fn fades_an_inner_volume_into_the_one_around_it_across_its_edge_fade() {
    let colours = [[495, 0, 0], [0, 495, 0]];
    let mut source = source(atlas(2, |x, _| colours[usize::from(x)]));
    let outer = with(
        volume([0.0; 3], [0, 0, 0], [4, 4, 1]),
        "box_maxs",
        numbers([40.0, 8.0, 8.0]),
    );
    // Spans 16 to 32 along x, fading over its outer 4 units there only.
    let mut inner = with(
        volume([24.0, 0.0, 0.0], [4, 0, 0], [4, 4, 1]),
        "indoor_outdoor_level",
        Kv3Value::Integer(2),
    );
    inner.push(("edge_fade_dists", numbers([4.0, 0.0, 0.0])));
    let probes = load(&mut source, &[outer, inner], None);
    let at = |x: f32| {
        let (sample, inside) = probes.sample(&mut Blocks::new(), [x, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert!(inside);
        sample.irradiance
    };
    let (outer, inner) = (colour(colours[0]), colour(colours[1]));
    // At the inner face only the outer volume shows; past the fade only the
    // inner; halfway through the fade an even mix.
    assert_eq!(at(16.0), outer);
    assert_eq!(at(24.0), inner);
    assert_eq!(at(20.0), inner);
    let half = at(18.0);
    for i in 0..3 {
        let expected = f32::midpoint(outer[i], inner[i]);
        assert!((half[i] - expected).abs() < 1e-4, "{half:?}");
    }
}
