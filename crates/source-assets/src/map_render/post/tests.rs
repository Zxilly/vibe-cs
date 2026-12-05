//! Synthetic post processing volumes: no game bytes are involved.
use super::{
    super::lighting::tests::{Source, entity, number, vpost},
    *,
};
use crate::test_support::kv3::{floats, int, list, object, string, with};

/// A volume whose exposure keys are `exposure`.
fn volume(master: bool, disabled: bool, file: &str, exposure: &[(&str, Kv3Value)]) -> Entity {
    let mut keys = vec![
        ("master", Kv3Value::Bool(master)),
        ("StartDisabled", Kv3Value::Bool(disabled)),
        ("postprocessing", string(file)),
    ];
    keys.extend_from_slice(exposure);
    entity("post_processing_volume", &keys)
}

/// A resource with a curve or without one, and nothing else.
fn plain(tonemap: bool) -> Kv3Value {
    with(
        vpost(tonemap),
        "m_bHasColorCorrection",
        Kv3Value::Bool(false),
    )
}

fn source() -> Source {
    let mut source = Source::default();
    source.data.insert("post.vpost".to_owned(), plain(true));
    source.data.insert("bare.vpost".to_owned(), plain(false));
    source
}

/// The stored curve, with its bias of one stop.
fn stored() -> Tonemap {
    Tonemap {
        scale: 2.8 * 2.0,
        shoulder: 0.25,
        linear_strength: 0.5,
        linear_angle: 0.125,
        toe_strength: 0.375,
        toe_num: 0.0625,
        toe_den: 0.75,
        white: 4.0,
    }
}

const EXPOSED: [(&str, Kv3Value); 2] = [
    ("enableexposure", Kv3Value::Bool(true)),
    ("minexposure", Kv3Value::Float(0.5)),
];

/// The eye adaptation of `EXPOSED`.
const ADAPTED: Exposure = Exposure {
    min: 0.5,
    max: 8.0,
    compensation: 1.0,
};

/// The post processing of a master volume of `data` that adapts as `ADAPTED`.
fn read(data: Kv3Value) -> (Post<ColorLut>, BTreeMap<LightingFallback, String>) {
    let mut source = Source::default();
    source.data.insert("post.vpost".to_owned(), data);
    let entities = [volume(true, false, "post.vpost", &EXPOSED)];
    let mut fallbacks = BTreeMap::new();
    let post = post(&mut source, &entities, &mut fallbacks).expect("post processing");
    (post, fallbacks)
}

fn bloom_params() -> Kv3Value {
    object([
        ("m_blendMode", string("BLOOM_BLEND_SCREEN")),
        ("m_flBloomStrength", number(0.25)),
        ("m_flScreenBloomStrength", number(0.125)),
        ("m_flBlurBloomStrength", number(0.0)),
        ("m_flBloomThreshold", number(1.5)),
        ("m_flBloomThresholdWidth", number(2.0)),
        ("m_flBlurWeight", floats([0.5, 0.25, 0.125, 0.0625, 1.0])),
        (
            "m_vBlurTint",
            list([
                floats([1.0, 1.0, 1.0]),
                floats([1.0, 0.5, 0.25]),
                floats([1.0, 1.0, 1.0]),
                floats([1.0, 1.0, 1.0]),
                floats([0.5, 1.0, 2.0]),
            ]),
        ),
    ])
}

fn vignette_params(strength: f64) -> Kv3Value {
    object([
        ("m_flVignetteStrength", number(strength)),
        ("m_vCenter", floats([0.25, -0.5])),
        ("m_flRadius", number(0.5)),
        ("m_flRoundness", number(1.0)),
        ("m_flFeather", number(0.25)),
        ("m_vColorTint", floats([1.0, 0.5, 0.25])),
    ])
}

/// `data` with a vignette of `params`.
fn vignetted(data: Kv3Value, params: Kv3Value) -> Kv3Value {
    let data = with(data, "m_bHasVignetteParams", Kv3Value::Bool(true));
    with(data, "m_vignetteParams", params)
}

/// A table two texels a side, each texel its own index.
fn lut_texels() -> Vec<u8> {
    (0..32).collect()
}

/// `vpost(tonemap)` with bloom and a colour correction table.
fn graded(tonemap: bool) -> Kv3Value {
    let data = with(plain(tonemap), "m_bHasBloomParams", Kv3Value::Bool(true));
    let data = with(data, "m_bloomParams", bloom_params());
    let data = with(data, "m_bHasColorCorrection", Kv3Value::Bool(true));
    let data = with(data, "m_nColorCorrectionVolumeDim", int(2));
    with(
        data,
        "m_colorCorrectionVolumeData",
        Kv3Value::Blob(lut_texels()),
    )
}

#[test]
fn takes_the_master_volumes_curve() {
    let exposed = [
        ("enableexposure", Kv3Value::Bool(true)),
        ("minexposure", number(0.5)),
        ("maxexposure", number(2.0)),
    ];
    let entities = [
        volume(false, false, "bare.vpost", &exposed),
        volume(true, true, "bare.vpost", &exposed),
        volume(true, false, "post.vpost", &exposed),
    ];
    let mut fallbacks = BTreeMap::new();
    let post = post(&mut source(), &entities, &mut fallbacks).expect("curve");
    assert_eq!(
        post,
        Post {
            tonemap: stored(),
            exposure: Some(Exposure {
                min: 0.5,
                max: 2.0,
                compensation: 1.0,
            }),
            ..Post::default()
        }
    );
    assert!(fallbacks.is_empty());
}

#[test]
fn adapts_within_the_authored_range_only_where_the_volume_enables_exposure() {
    let enabled = ("enableexposure", string("1"));
    let exposure = |keys: &[(&str, Kv3Value)]| {
        let entities = [volume(true, false, "post.vpost", keys)];
        let post = post(&mut source(), &entities, &mut BTreeMap::new()).expect("curve");
        assert_eq!(post.tonemap, stored());
        post.exposure
            .map(|exposure| (exposure.min, exposure.max, exposure.compensation))
    };
    // Without enableexposure the range is ignored: the exposure is one.
    assert_eq!(
        exposure(&[("minexposure", number(0.5)), ("maxexposure", number(2.0))]),
        None
    );
    // The range stored the wrong way round, as on one shipped map, is kept so:
    // VRF's clamp treats its two ends differently.
    assert_eq!(
        exposure(&[
            enabled.clone(),
            ("minexposure", number(1.0)),
            ("maxexposure", number(0.75)),
        ]),
        Some((1.0, 0.75, 1.0))
    );
    // Log2 bounds where the linear ones are absent or not positive.
    assert_eq!(
        exposure(&[
            enabled.clone(),
            ("minexposure", number(0.0)),
            ("minlogexposure", number(-1.0)),
            ("maxlogexposure", number(2.0)),
        ]),
        Some((0.5, 4.0, 1.0))
    );
    // Absent bounds are VRF's defaults; compensation is in stops.
    assert_eq!(
        exposure(&[enabled.clone(), ("exposurecompensation", number(1.0))]),
        Some((0.25, 8.0, 2.0))
    );
    // Out of single precision once multiplied out: exposure one.
    assert_eq!(
        exposure(&[
            enabled.clone(),
            ("minexposure", number(1e38)),
            ("maxexposure", number(1e38)),
            ("exposurecompensation", number(8.0)),
        ]),
        None
    );
    assert_eq!(
        exposure(&[enabled, ("maxlogexposure", number(200.0))]),
        None
    );
}

#[test]
fn stands_in_the_default_curve_at_the_volumes_exposure() {
    for file in ["bare.vpost", "absent.vpost"] {
        let entities = [volume(true, false, file, &EXPOSED)];
        let mut fallbacks = BTreeMap::new();
        let post = post(&mut source(), &entities, &mut fallbacks).expect("curve");
        assert_eq!(post.tonemap, Tonemap::filmic());
        assert_eq!(post.exposure, Some(ADAPTED), "{file}");
        assert!(fallbacks.contains_key(&LightingFallback::Tonemap), "{file}");
    }
    let mut fallbacks = BTreeMap::new();
    let unset = post(&mut source(), &[], &mut fallbacks).expect("curve");
    assert_eq!(unset, Post::default());
    assert_eq!((unset.tonemap, unset.exposure), (Tonemap::filmic(), None));
    assert!(fallbacks.contains_key(&LightingFallback::Tonemap));

    // A package fault is not stood in for.
    let mut offline = Source {
        offline: Some("post.vpost"),
        ..source()
    };
    let entities = [volume(true, false, "post.vpost", &EXPOSED)];
    assert!(post(&mut offline, &entities, &mut BTreeMap::new()).is_err());
}

#[test]
fn takes_bloom_and_the_colour_correction_table() {
    let (post, fallbacks) = read(graded(true));
    assert!(fallbacks.is_empty(), "{fallbacks:?}");
    assert_eq!((post.tonemap, post.exposure), (stored(), Some(ADAPTED)));
    assert_eq!(
        post.bloom,
        Some(Bloom {
            strengths: [0.25, 0.125, 0.0],
            // As stored: the renderer applies the exposure it meters.
            threshold: 1.5,
            threshold_width: 2.0,
            blur_tints: [
                [0.5; 3],
                [0.25, 0.125, 0.0625],
                [0.125; 3],
                [0.0625; 3],
                [0.5, 1.0, 2.0],
            ],
        })
    );
    assert_eq!(
        post.color_correction,
        Some(ColorLut {
            size: 2,
            texels: lut_texels(),
        })
    );

    // The curve, the bloom and the table each stand alone.
    let (post, fallbacks) = read(graded(false));
    assert_eq!(post.tonemap, Tonemap::filmic());
    assert!(post.bloom.is_some() && post.color_correction.is_some());
    assert_eq!(
        fallbacks.keys().copied().collect::<Vec<_>>(),
        [LightingFallback::Tonemap]
    );
}

#[test]
fn leaves_out_bloom_that_does_not_show_and_a_table_the_volume_turns_off() {
    let weak = with(
        bloom_params(),
        "m_flBloomStrength",
        number(f64::from(Bloom::MIN_STRENGTH) / 2.0),
    );
    let weak = with(weak, "m_flScreenBloomStrength", number(0.0));
    let data = with(graded(true), "m_bloomParams", weak);
    let data = with(data, "m_bHasColorCorrection", Kv3Value::Bool(false));
    let (post, fallbacks) = read(data);
    assert_eq!((post.bloom, post.color_correction), (None, None));
    assert!(fallbacks.is_empty());

    let (post, fallbacks) = read(with(
        graded(true),
        "m_bHasBloomParams",
        Kv3Value::Bool(false),
    ));
    assert_eq!(post.bloom, None);
    assert!(fallbacks.is_empty());

    // A width of zero thresholds as VRF's least width.
    let sharp = with(bloom_params(), "m_flBloomThresholdWidth", number(0.0));
    let (post, _) = read(with(graded(true), "m_bloomParams", sharp));
    assert_eq!(post.bloom.map(|bloom| bloom.threshold_width), Some(1e-4));
}

#[test]
fn reads_a_table_whose_resource_does_not_say_as_present() {
    let Kv3Value::Object(mut fields) = graded(true) else {
        unreachable!()
    };
    fields.remove("m_bHasColorCorrection");
    let (post, _) = read(Kv3Value::Object(fields));
    assert!(post.color_correction.is_some());
}

#[test]
fn notes_bloom_and_tables_that_cannot_be_read_and_keeps_the_rest() {
    let short = with(
        graded(true),
        "m_colorCorrectionVolumeData",
        Kv3Value::Blob(vec![0; 31]),
    );
    let untinted = with(bloom_params(), "m_vBlurTint", list([floats([1.0; 3])]));
    for (data, part) in [
        (short, LightingFallback::ColorCorrection),
        (
            with(graded(true), "m_nColorCorrectionVolumeDim", int(65)),
            LightingFallback::ColorCorrection,
        ),
        (
            with(graded(true), "m_bloomParams", untinted),
            LightingFallback::Bloom,
        ),
    ] {
        let (post, fallbacks) = read(data);
        assert_eq!(post.tonemap, stored());
        assert_eq!(
            post.bloom.is_none(),
            part == LightingFallback::Bloom,
            "{part:?}"
        );
        assert_eq!(
            post.color_correction.is_none(),
            part == LightingFallback::ColorCorrection,
            "{part:?}"
        );
        assert_eq!(fallbacks.keys().copied().collect::<Vec<_>>(), [part]);
    }
}

#[test]
fn stands_in_the_default_curve_for_a_tone_mapping_flag_that_is_not_one() {
    let (post, fallbacks) = read(with(graded(true), "m_bHasTonemapParams", string("yes")));
    assert_eq!(post.tonemap, Tonemap::filmic());
    assert!(post.bloom.is_some() && post.color_correction.is_some());
    assert_eq!(
        fallbacks.keys().copied().collect::<Vec<_>>(),
        [LightingFallback::Tonemap]
    );
}

#[test]
fn takes_a_vignette_that_darkens() {
    let (post, fallbacks) = read(vignetted(graded(true), vignette_params(-0.25)));
    assert!(fallbacks.is_empty(), "{fallbacks:?}");
    assert_eq!(
        post.vignette,
        Some(Vignette {
            center: [0.25, -0.5],
            radius: 0.5,
            // Doubled, and a roundness of one is an ellipse, as VRF draws them.
            feather: 0.5,
            exponent: 2.0,
            scale: 0.75,
            tint: [1.0, 0.5, 0.25],
        })
    );
    let square = with(vignette_params(-0.25), "m_flRoundness", number(0.0));
    let (post, _) = read(vignetted(graded(true), square));
    assert_eq!(post.vignette.map(|vignette| vignette.exponent), Some(8.0));

    // Shipped volumes store a vignette of strength zero, turned off.
    for data in [
        vignetted(graded(true), vignette_params(0.0)),
        with(
            vignetted(graded(true), vignette_params(-0.25)),
            "m_bHasVignetteParams",
            Kv3Value::Bool(false),
        ),
        graded(true),
    ] {
        let (post, fallbacks) = read(data);
        assert_eq!(post.vignette, None);
        assert!(fallbacks.is_empty(), "{fallbacks:?}");
    }
}

#[test]
fn notes_a_vignette_that_cannot_be_drawn_and_keeps_the_rest() {
    for params in [
        with(vignette_params(-0.25), "m_flRadius", number(0.0)),
        with(vignette_params(-0.25), "m_flFeather", number(0.0)),
        with(vignette_params(-0.25), "m_flRoundness", number(-1.0)),
        with(vignette_params(-0.25), "m_vCenter", floats([0.0])),
    ] {
        let (post, fallbacks) = read(vignetted(graded(true), params));
        assert_eq!(post.vignette, None);
        assert!(post.bloom.is_some() && post.color_correction.is_some());
        assert_eq!(
            fallbacks.keys().copied().collect::<Vec<_>>(),
            [LightingFallback::Vignette]
        );
    }
}
