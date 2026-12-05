//! Synthetic lighting data built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{
    super::{MapRenderReport, entities, model::Model, tests::with},
    *,
};
use crate::test_support::light_texture;

const ARRAY: u16 = 1 << 6;

/// Resources by name; `offline` names fail as a disk would.
#[derive(Default)]
pub(in super::super) struct Source {
    pub(in super::super) data: HashMap<String, Kv3Value>,
    pub(in super::super) files: HashMap<String, Vec<u8>>,
    offline: Option<&'static str>,
}

impl Source {
    fn check(&self, name: &str) -> Result<()> {
        if self.offline == Some(name) {
            return Err(SourceAssetError::io(
                name,
                std::io::ErrorKind::TimedOut.into(),
            ));
        }
        Ok(())
    }
}

impl AssetSource for Source {
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        self.check(name)?;
        Ok(self.data.get(name).cloned())
    }

    fn model(&mut self, _: &str) -> Result<Option<Model>> {
        Ok(None)
    }

    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        self.check(name)?;
        Ok(self.files.get(name).cloned())
    }
}

pub(in super::super) fn object<const N: usize>(fields: [(&str, Kv3Value); N]) -> Kv3Value {
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

pub(in super::super) fn text(value: &str) -> Kv3Value {
    Kv3Value::String(value.to_owned())
}

pub(in super::super) fn numbers<const N: usize>(values: [f32; N]) -> Kv3Value {
    Kv3Value::Array(
        values
            .into_iter()
            .map(|value| Kv3Value::Float(value.into()))
            .collect(),
    )
}

/// An entity of `class` with these key values.
pub(in super::super) fn entity(class: &str, values: &[(&str, Kv3Value)]) -> Entity {
    let mut members = values
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    members.insert("classname".to_owned(), text(class));
    Entity::new(&members)
}

fn number(value: f64) -> Kv3Value {
    Kv3Value::Float(value)
}

/// The entities of `world` and the lighting they give.
fn load_world(
    source: &mut Source,
    world: &Kv3Value,
    report: &mut LightingReport,
) -> Result<MapLight> {
    let mut read = MapRenderReport::default();
    let found = entities::read(source, world, &mut read)?;
    report.fallbacks.append(&mut read.lighting.fallbacks);
    load(source, world, &found, report)
}

fn assert_close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    }
}

#[test]
fn reads_entity_keys_in_either_case_and_values_typed_or_written_out() {
    let lump = |values: Kv3Value| {
        object([(
            "m_entityKeyValues",
            Kv3Value::Array(vec![
                object([("keyValues3Data", object([("values", values)]))]),
                // An entity without key values is passed over.
                object([]),
            ]),
        )])
    };
    let mut source = Source::default();
    source.data.insert(
        "maps/de_test/entities/a.vents".to_owned(),
        lump(object([
            ("className", text("sky_camera")),
            ("light_probe_atlas_Y", Kv3Value::Integer(7)),
            ("origin", text("1.5 -2 3")),
            ("scale", text("16")),
            ("StartDisabled", Kv3Value::Bool(true)),
        ])),
    );
    source.data.insert(
        "maps/de_test/entities/b.vents".to_owned(),
        lump(object([
            ("classname", text("light_environment")),
            ("origin", numbers([4.0, 5.0, 6.0])),
            ("master", text("1")),
            ("brightness", text("-nan(ind)")),
        ])),
    );
    let world = object([(
        "m_entityLumps",
        Kv3Value::Array(vec![
            text("maps\\de_test\\entities\\a.vents"),
            text("maps/de_test/entities/b.vents"),
        ]),
    )]);

    let mut report = MapRenderReport::default();
    let found = entities::read(&mut source, &world, &mut report).expect("lumps");
    let [camera, light] = found.as_slice() else {
        panic!("two entities: {found:?}");
    };
    assert_eq!(camera.class(), "sky_camera");
    assert_eq!(camera.number("light_probe_atlas_y"), Some(7.0));
    assert_eq!(camera.vector::<3>("origin"), Some([1.5, -2.0, 3.0]));
    assert_eq!(camera.number("scale"), Some(16.0));
    assert!(camera.flag("startdisabled") && !camera.flag("master"));
    assert_eq!(light.vector::<3>("origin"), Some([4.0, 5.0, 6.0]));
    assert!(light.flag("master"));
    assert_eq!(light.number("brightness"), None);
    assert_eq!(report, MapRenderReport::default());
}

#[test]
fn leaves_out_only_the_lumps_and_entities_it_cannot_read() {
    let keyed = |values: Kv3Value| object([("keyValues3Data", object([("values", values)]))]);
    let class = |name: &str| keyed(object([("classname", text(name))]));
    let mut source = Source::default();
    source.data.insert(
        "good.vents".to_owned(),
        object([(
            "m_entityKeyValues",
            Kv3Value::Array(vec![
                class("first"),
                keyed(Kv3Value::Integer(3)),
                class("second"),
            ]),
        )]),
    );
    source.data.insert(
        "broken.vents".to_owned(),
        object([("m_entityKeyValues", Kv3Value::Integer(1))]),
    );
    for unreadable in ["broken.vents", "none.vents"] {
        let world = object([(
            "m_entityLumps",
            Kv3Value::Array(vec![text(unreadable), text("good.vents")]),
        )]);
        let mut report = MapRenderReport::default();
        let found = entities::read(&mut source, &world, &mut report).expect("the rest");
        let classes = found.iter().map(Entity::class).collect::<Vec<_>>();
        assert_eq!(classes, ["first", "second"], "{unreadable}");
        assert_eq!(report.unreadable_entities, 1);
        assert!(
            report
                .lighting
                .fallbacks
                .contains_key(&LightingFallback::Entities)
        );
    }
    // The list of lumps is part of the world itself, which is then unreadable.
    let world = object([("m_entityLumps", Kv3Value::Integer(1))]);
    assert!(entities::read(&mut source, &world, &mut MapRenderReport::default()).is_err());
}

#[test]
fn takes_no_number_into_the_scene_that_single_precision_cannot_hold() {
    let light = |key: &str, value: &str| {
        sun(&[entity(
            "light_environment",
            &[
                ("angles", text("60 0 0")),
                ("color", text("255 255 255")),
                ("brightnessscale", text("1e38")),
                ("brightness", text("1e-38")),
                (key, text(value)),
            ],
        )])
    };
    assert!(light("color", "255 255 255").is_some());
    // Too large as it is written, and only once it is multiplied out.
    for (key, value) in [
        ("angles", "1e39 0 0"),
        ("color", "1e39 0 0"),
        ("color", "1e30 255 255"),
        ("brightness", "1e38"),
    ] {
        assert_eq!(light(key, value), None, "{key} {value}");
    }
    let huge = entity(
        "x",
        &[("origin", text("1e39 0 0")), ("scale", text("1e39"))],
    );
    assert_eq!(huge.vector::<3>("origin"), None);
    assert_eq!(huge.number("scale"), None);

    let stored = vpost(true);
    let params = stored.field("m_toneMapParams").expect("parameters");
    assert!(curve(params, 1.0).is_ok());
    for (key, value) in [
        ("m_flExposureBias", 200.0),
        ("m_flWhitePoint", 200.0),
        ("m_flShoulderStrength", 1e39),
    ] {
        assert!(
            curve(&with(params.clone(), key, number(value)), 1.0).is_err(),
            "{key}"
        );
    }
}

#[test]
fn takes_the_sun_from_the_light_environment() {
    let light = |angles: [f32; 3], channel: &str| {
        entity(
            "light_environment",
            &[
                ("angles", numbers(angles)),
                ("color", numbers([255.0, 128.0, 0.0])),
                ("brightness", number(3.0)),
                ("brightnessscale", number(2.0)),
                ("bakedshadowindex", text(channel)),
            ],
        )
    };
    // Pitched 60 degrees down, heading west: the sun stands high in the east.
    let found = sun(&[light([60.0, 180.0, 0.0], "2")]).expect("sun");
    assert_close(&found.direction, &[0.5, 0.0, 0.866_025_4]);
    assert_close(
        &found.color,
        &[6.0, 6.0 * srgb_to_linear(128.0 / 255.0), 0.0],
    );
    assert_eq!(found.channel, Some(2));
    // A sun without baked shadows.
    for channel in ["-1", "4"] {
        assert_eq!(
            sun(&[light([60.0, 0.0, 0.0], channel)])
                .expect("sun")
                .channel,
            None
        );
    }
    assert_eq!(sun(&[entity("light_omni2", &[])]), None);
}

fn vpost(has_tonemap: bool) -> Kv3Value {
    object([
        ("m_bHasTonemapParams", Kv3Value::Bool(has_tonemap)),
        (
            "m_toneMapParams",
            object([
                ("m_flExposureBias", number(1.0)),
                ("m_flShoulderStrength", number(0.25)),
                ("m_flLinearStrength", number(0.5)),
                ("m_flLinearAngle", number(0.125)),
                ("m_flToeStrength", number(0.375)),
                ("m_flToeNum", number(0.0625)),
                ("m_flToeDenom", number(0.75)),
                ("m_flWhitePoint", number(2.0)),
            ]),
        ),
    ])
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
        (false, 0.75, 1.0)
    );
    let (curve, bias) = tonemap(&data, f64::from(exposure.min)).expect("curve");
    assert_eq!(bias, 2.0);
    assert_eq!(
        curve,
        Tonemap {
            scale: 2.8 * 2.0 * 0.75,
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

/// A world with version 8.2 lightmaps of these names.
fn world(version: i64, names: &[&str]) -> Kv3Value {
    object([(
        "m_worldLightingInfo",
        object([
            ("m_nLightmapVersionNumber", Kv3Value::Integer(version)),
            ("m_nLightmapGameVersionNumber", Kv3Value::Integer(2)),
            ("m_vLightmapUvScale", numbers([1.25, 0.0])),
            (
                "m_lightMaps",
                Kv3Value::Array(names.iter().map(|name| text(name)).collect()),
            ),
        ]),
    )])
}

const IRRADIANCE: &str = "maps/x/lightmaps/irradiance.vtex";
const DIRECTIONAL: &str = "maps/x/lightmaps/directional_irradiance.vtex";
const SHADOWS: &str = "maps/x/lightmaps/direct_light_shadows.vtex";

fn lightmapped_source(shadow_format: u8, shadow: &[u8]) -> Source {
    let mut source = Source::default();
    source.files.insert(
        IRRADIANCE.to_owned(),
        light_texture(19, [4, 4, 1], ARRAY, &[5; 16]),
    );
    source.files.insert(
        SHADOWS.to_owned(),
        light_texture(shadow_format, [4, 4, 1], ARRAY, shadow),
    );
    source
}

#[test]
fn passes_the_lightmap_blocks_and_scale_through() {
    let shadow = [9; 8];
    let mut source = lightmapped_source(27, &shadow);
    let names = [DIRECTIONAL, SHADOWS, IRRADIANCE];
    let found = lightmap(&mut source, &world(8, &names), Some(0)).expect("lightmap");
    assert_eq!(found.irradiance.encoding, Encoding::Bc6h);
    assert_eq!(found.irradiance.level.data, [5; 16]);
    assert_eq!(found.shadow.encoding, Encoding::Bc4);
    assert_eq!(found.shadow.level.data, shadow);
    assert_eq!(found.shadow_mask, [1.0, 0.0, 0.0, 0.0]);
    // A component that is not positive stands for one.
    assert_eq!(found.uv_scale, [1.25, 1.0]);

    for unusable in [
        world(7, &names),
        // Only the directional texture, whose name merely ends alike.
        world(8, &[DIRECTIONAL, SHADOWS]),
        world(8, &[IRRADIANCE]),
        object([]),
    ] {
        assert!(lightmap(&mut source, &unusable, Some(0)).is_err());
    }
}

#[test]
fn ships_all_shadow_channels_and_selects_the_suns_channel() {
    // Two blocks; each holds a red half and a green half.
    let blocks: Vec<u8> = (0..32).collect();
    let names = [IRRADIANCE, SHADOWS];
    let read = |format: u8, data: &[u8], channel: Option<usize>| {
        let mut source = Source::default();
        source.files.insert(
            IRRADIANCE.to_owned(),
            light_texture(19, [4, 4, 1], ARRAY, &[0; 16]),
        );
        let width = if data.len() == 32 { 8 } else { 4 };
        source.files.insert(
            SHADOWS.to_owned(),
            light_texture(format, [width, 4, 1], ARRAY, data),
        );
        lightmap(&mut source, &world(8, &names), channel).map(|found| {
            (
                found.shadow.encoding,
                found.shadow.level.data,
                found.shadow_mask,
            )
        })
    };

    for (channel, mask) in [
        (Some(0), [1.0, 0.0, 0.0, 0.0]),
        (Some(1), [0.0, 1.0, 0.0, 0.0]),
        (None, [0.0; 4]),
    ] {
        assert_eq!(
            read(21, &blocks, channel).unwrap(),
            (Encoding::Bc5, blocks.clone(), mask)
        );
    }
    assert_eq!(
        read(20, &blocks, Some(3)).expect("BC7"),
        (Encoding::Bc7, blocks.clone(), [0.0, 0.0, 0.0, 1.0])
    );
    assert_eq!(read(20, &blocks, None).expect("BC7").2, [0.0; 4]);
    // A texture without the sun's channel says nothing about its shadows.
    assert!(read(21, &blocks, Some(2)).is_err());
    assert!(read(27, &[0; 8], Some(1)).is_err());
}

#[test]
fn stands_in_for_lighting_data_that_a_map_lacks() {
    let mut report = LightingReport::default();
    let light = load_world(&mut Source::default(), &object([]), &mut report).expect("fallbacks");
    assert_eq!(light.lighting, Lighting::default());
    assert_eq!(light.lighting.sun_color, [0.0; 3]);
    assert_eq!(light.lighting.tonemap, Tonemap::linear(1.0));
    assert_eq!(
        report.fallbacks.keys().copied().collect::<Vec<_>>(),
        [
            LightingFallback::Sun,
            LightingFallback::Tonemap,
            LightingFallback::Lightmap,
            LightingFallback::Probes,
        ]
    );

    // A lump that is named but not installed takes everything it holds with it.
    let lumps = object([(
        "m_entityLumps",
        Kv3Value::Array(vec![text("maps/x/entities/a.vents")]),
    )]);
    let mut report = LightingReport::default();
    load_world(&mut Source::default(), &lumps, &mut report).expect("fallbacks");
    assert!(report.fallbacks.contains_key(&LightingFallback::Entities));
}

#[test]
fn concludes_nothing_from_a_package_fault() {
    let mut lumps = Source {
        offline: Some("maps/x/entities/a.vents"),
        ..Source::default()
    };
    let named = object([(
        "m_entityLumps",
        Kv3Value::Array(vec![text("maps/x/entities/a.vents")]),
    )]);
    let mut report = LightingReport::default();
    assert!(matches!(
        load_world(&mut lumps, &named, &mut report),
        Err(SourceAssetError::Io { .. })
    ));

    let mut textures = lightmapped_source(27, &[0; 8]);
    textures.offline = Some(SHADOWS);
    assert!(matches!(
        load_world(
            &mut textures,
            &world(8, &[IRRADIANCE, SHADOWS]),
            &mut report
        ),
        Err(SourceAssetError::Io { .. })
    ));
}
