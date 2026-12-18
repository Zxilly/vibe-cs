use super::*;
use crate::map_scene::{Bloom, ColorCorrection};

#[test]
fn installed_mirage_master_uses_its_prefab_curve_and_exposure() {
    use crate::{Cs2AssetStore, VpkArchive, map_render::Packages};

    let Some(installation) = std::env::var_os("VIBE_CS2_INSTALL") else {
        return;
    };
    let store = Cs2AssetStore::open(installation).unwrap();
    let sources = store.map_scene_sources("de_mirage").unwrap();
    let archives = sources
        .packages
        .iter()
        .map(|path| VpkArchive::open(path).unwrap())
        .collect::<Vec<_>>();
    let packages = archives.iter().collect::<Vec<_>>();
    let mut source = Packages(&packages);
    let world = source.data("maps/de_mirage/world.vwrld").unwrap().unwrap();
    let entities = entities::read(&mut source, &world, &mut MapRenderReport::default()).unwrap();
    let (data, exposure) = master_post(&mut source, &entities).unwrap();
    let (_, bias) = tonemap(&data, f64::from(exposure.fixed())).unwrap();
    assert!(exposure.enabled);
    assert_eq!(
        [
            exposure.min,
            exposure.max,
            exposure.speed_up,
            exposure.speed_down
        ],
        [0.8, 1.0, 1.0, 1.0]
    );
    assert_eq!(exposure.compensation.to_bits(), 1.0_f32.to_bits());
    assert_eq!(bias.to_bits(), 1.0_f32.to_bits());
    let bloom = bloom(&data).unwrap().unwrap();
    assert_eq!(bloom.screen_strength.to_bits(), 0.1261_f32.to_bits());
    assert_eq!(bloom.threshold.to_bits(), 1.055_f32.to_bits());
}

#[test]
fn reads_the_enabled_bloom_layer_independently_of_the_tonemap_layer() {
    let weights = [0.15, 0.1, 0.25, 0.1, 0.4];
    let tints = [[1.0, 0.5, 0.75], [0.4; 3], [0.2; 3], [0.6; 3], [1.5; 3]];
    let params = object([
        ("m_flBloomStrength", number(0.125)),
        ("m_flScreenBloomStrength", number(0.375)),
        ("m_flBlurBloomStrength", number(0.25)),
        ("m_flBloomThreshold", number(1.0)),
        ("m_flBloomThresholdWidth", number(1.5)),
        ("m_flSkyboxBloomStrength", number(0.75)),
        ("m_flBloomStartValue", number(1.0)),
        ("m_blendMode", Kv3Value::String("BLOOM_BLEND_SCREEN".into())),
        ("m_flBlurWeight", numbers(weights)),
        (
            "m_vBlurTint",
            Kv3Value::Array(tints.into_iter().map(numbers).collect()),
        ),
    ]);
    let vpost = |enabled, params| {
        object([
            ("m_bHasTonemapParams", Kv3Value::Bool(false)),
            ("m_bHasBloomParams", Kv3Value::Bool(enabled)),
            ("m_bloomParams", params),
        ])
    };
    let active = bloom(&vpost(true, params.clone())).unwrap().unwrap();
    assert_eq!(
        active,
        Bloom {
            add_strength: 0.125,
            screen_strength: 0.375,
            blur_strength: 0.25,
            threshold: 1.0,
            threshold_width: 1.5,
            skybox_strength: Some(0.75),
            start_value: Some(1.0),
            blend_mode: Some(1),
            weights,
            tints,
        }
    );
    assert_eq!(bloom(&vpost(false, Kv3Value::Null)).unwrap(), None);
    assert_eq!(bloom(&object([])).unwrap(), None);
    for (key, value) in [
        ("m_flBlurWeight", numbers([1.0; 4])),
        ("m_vBlurTint", Kv3Value::Array(vec![])),
        ("m_flBloomThreshold", number(1e39)),
    ] {
        assert!(bloom(&vpost(true, with(params.clone(), key, value))).is_err());
    }
}

#[test]
fn reads_compiled_color_correction_without_swizzling_or_dropping_alpha() {
    let lut = |size, bytes| {
        object([
            ("m_nColorCorrectionVolumeDim", Kv3Value::Integer(size)),
            ("m_colorCorrectionVolumeData", bytes),
        ])
    };
    let bytes: Vec<u8> = (0..32).collect();
    let values = Kv3Value::Array(
        bytes
            .iter()
            .map(|&channel| Kv3Value::Integer(channel.into()))
            .collect(),
    );
    for stored in [Kv3Value::Blob(bytes.clone()), values] {
        assert_eq!(
            color_correction(&lut(2, stored)).unwrap(),
            Some(ColorCorrection {
                size: 2,
                data: bytes.clone()
            })
        );
    }
    assert_eq!(
        color_correction(&object([("m_bHasColorCorrection", Kv3Value::Bool(false))])).unwrap(),
        None
    );
    assert_eq!(
        color_correction(&lut(0, Kv3Value::Blob(vec![]))).unwrap(),
        None
    );
    assert!(color_correction(&lut(2, Kv3Value::Blob(vec![0; 31]))).is_err());
    assert!(color_correction(&lut(1, numbers([0., 256., 0., 0.]))).is_err());
}

fn volume(master: bool, disabled: bool, min: f64, max: f64, file: &str) -> Entity {
    entity(
        "post_processing_volume",
        &[
            ("master", Kv3Value::Bool(master)),
            ("StartDisabled", Kv3Value::Bool(disabled)),
            ("minexposure", number(min)),
            ("maxexposure", number(max)),
            ("postprocessing", text(file)),
        ],
    )
}

#[test]
fn exposes_the_master_volumes_curve_at_the_low_end_of_its_range() {
    let mut source = Source::default();
    source.data.insert("post.vpost".to_owned(), vpost(true));
    source.data.insert("bare.vpost".to_owned(), vpost(false));
    let entities = [
        volume(false, false, 0.25, 0.5, "bare.vpost"),
        volume(true, true, 0.25, 0.5, "bare.vpost"),
        // The range is stored the wrong way round, as on one shipped map.
        volume(true, false, 1.0, 0.75, "post.vpost"),
    ];
    let (data, exposure) = master_post(&mut source, &entities).expect("master");
    assert_eq!(
        (exposure.enabled, exposure.min, exposure.max),
        (false, 1.0, 1.0)
    );
    let (curve, bias) = tonemap(&data, f64::from(exposure.min)).expect("curve");
    assert_eq!(bias, 2.0);
    assert_eq!(
        curve,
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
    );
    for unusable in [
        &[] as &[Entity],
        &[volume(true, false, 1.0, 1.0, "bare.vpost")],
        &[volume(true, false, 1.0, 1.0, "absent.vpost")],
    ] {
        assert!(
            master_post(&mut source, unusable)
                .and_then(|(data, exposure)| tonemap(&data, f64::from(exposure.min)))
                .is_err()
        );
    }
}

#[test]
fn the_stock_post_profile_meters_without_the_tonemap_ramps() {
    let data = object([(
        "m_toneMapParams",
        object([
            ("m_flMinShadowLum", number(0.0)),
            ("m_flMaxShadowLum", number(0.5)),
            ("m_flMinHighlightLum", number(2.0)),
            ("m_flMaxHighlightLum", number(8.0)),
        ]),
    )]);
    let custom = "lighting/postprocessing/map.vpost";
    let mut source = Source::default();
    source
        .data
        .insert(BASE_POSTPROCESS.to_owned(), data.clone());
    source.data.insert(custom.to_owned(), data);
    for (path, bounded) in [(BASE_POSTPROCESS, false), (custom, true)] {
        let (_, exposure) =
            master_post(&mut source, &[volume(true, false, 0.8, 1.2, path)]).unwrap();
        assert_eq!((exposure.min, exposure.max), (0.8, 1.2));
        assert_eq!(exposure.metering.is_some(), bounded);
    }
}

#[test]
fn reads_enabled_exposure_and_asymmetric_rates_from_the_volume() {
    let volume = entity(
        "post_processing_volume",
        &[
            ("enableexposure", Kv3Value::Bool(true)),
            ("minlogexposure", number(-1.0)),
            ("maxexposure", number(1.75)),
            ("exposurespeedup", number(1.25)),
            ("exposurespeeddown", number(0.5)),
            ("exposurecompensation", number(-1.0)),
        ],
    );
    assert_eq!(
        exposure(&volume),
        Exposure {
            enabled: true,
            min: 0.5,
            max: 1.75,
            speed_up: 1.25,
            speed_down: 0.5,
            bias_scale: 1.0,
            compensation: 0.5,
            metering: None,
        }
    );
    let uncompensated = entity("post_processing_volume", &[]);
    assert!((exposure(&uncompensated).compensation - 1.0).abs() < f32::EPSILON);
}

#[test]
fn missing_speed_fields_use_the_native_auto_exposure_defaults() {
    let volume = entity(
        "post_processing_volume",
        &[("enableexposure", Kv3Value::Bool(true))],
    );
    let exposure = exposure(&volume);
    assert_eq!((exposure.min, exposure.max), (0.25, 8.0));
    assert_eq!((exposure.speed_up, exposure.speed_down), (0.0, 2.0));
}

#[test]
fn compensates_the_fixed_exposure_only_of_an_enabled_volume() {
    let mut source = Source::default();
    source.data.insert("post.vpost".to_owned(), vpost(true));
    let mut scale = |enabled: bool, max: f64| {
        let volume = entity(
            "post_processing_volume",
            &[
                ("master", Kv3Value::Bool(true)),
                ("enableexposure", Kv3Value::Bool(enabled)),
                ("minexposure", number(0.5)),
                ("maxexposure", number(max)),
                ("exposurecompensation", number(-1.0)),
                ("postprocessing", text("post.vpost")),
            ],
        );
        let mut report = LightingReport::default();
        load(&mut source, &object([]), &[volume], &mut report)
            .expect("lighting")
            .lighting
            .tonemap
            .scale
    };
    // A locked range never meters, so only the fixed exposure can carry it.
    assert_close(&[scale(true, 0.5)], &[2.8 * 2.0 * 0.5 * 0.5]);
    assert_close(&[scale(true, 2.0)], &[2.8 * 2.0 * 0.5 * 0.5]);
    assert_close(&[scale(false, 0.5)], &[2.8 * 2.0 * 0.5]);
}
