//! Synthetic lighting data built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{
    super::{
        BatchLight, MapRender, MapRenderReport, entities,
        model::Model,
        post::curve,
        tests::{
            Assets, Block, IDENTITY, binding, buffer, draw_call, input, model, node, scene_object,
            surface, with_buffers,
        },
    },
    *,
};
use crate::{
    SourceAssetError,
    map_scene::{Light, MAX_LIGHTS, Tonemap},
    read_vtex_lightmap,
    test_support::{
        bc7_block,
        kv3::{floats, int, list, object, string, with},
        light_texture,
    },
};

/// The values a BC4 block decodes to.
fn decode_bc4(block: &[u8]) -> [u8; 16] {
    let mut words = [0_u32; 16];
    texture2ddecoder::decode_bc4_block(block, &mut words);
    // The words are BGRA, and BC4 is red.
    words.map(|word| word.to_le_bytes()[2])
}

const ARRAY: u16 = 1 << 6;

/// Resources by name; `offline` names fail as a disk would.
#[derive(Default)]
pub(in super::super) struct Source {
    pub(in super::super) data: HashMap<String, Kv3Value>,
    pub(in super::super) files: HashMap<String, Vec<u8>>,
    pub(in super::super) offline: Option<&'static str>,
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

    fn lightmap(&mut self, name: &str, max_edge: u32) -> Result<Option<VtexBlocks>> {
        self.check(name)?;
        self.files
            .get(name)
            .map(|bytes| read_vtex_lightmap(bytes, max_edge))
            .transpose()
    }
}

/// An entity of `class` with these key values.
pub(in super::super) fn entity(class: &str, values: &[(&str, Kv3Value)]) -> Entity {
    let mut members = values
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    members.insert("classname".to_owned(), string(class));
    Entity::new(&members)
}

pub(in super::super) fn number(value: f64) -> Kv3Value {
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
    load(source, world, &found, None, true, report)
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
            ("className", string("sky_camera")),
            ("light_probe_atlas_Y", Kv3Value::Integer(7)),
            ("origin", string("1.5 -2 3")),
            ("scale", string("16")),
            ("StartDisabled", Kv3Value::Bool(true)),
        ])),
    );
    source.data.insert(
        "maps/de_test/entities/b.vents".to_owned(),
        lump(object([
            ("classname", string("light_environment")),
            ("origin", floats([4.0, 5.0, 6.0])),
            ("master", string("1")),
            ("brightness", string("-nan(ind)")),
        ])),
    );
    let world = object([(
        "m_entityLumps",
        Kv3Value::Array(vec![
            string("maps\\de_test\\entities\\a.vents"),
            string("maps/de_test/entities/b.vents"),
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
    let class = |name: &str| keyed(object([("classname", string(name))]));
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
            Kv3Value::Array(vec![string(unreadable), string("good.vents")]),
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
                ("angles", string("60 0 0")),
                ("color", string("255 255 255")),
                ("brightnessscale", string("1e38")),
                ("brightness", string("1e-38")),
                (key, string(value)),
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
        &[("origin", string("1e39 0 0")), ("scale", string("1e39"))],
    );
    assert_eq!(huge.vector::<3>("origin"), None);
    assert_eq!(huge.number("scale"), None);

    let stored = vpost(true);
    let params = stored.field("m_toneMapParams").expect("parameters");
    assert!(curve(params).is_ok());
    for (key, value) in [
        ("m_flExposureBias", 200.0),
        ("m_flWhitePoint", 200.0),
        ("m_flShoulderStrength", 1e39),
    ] {
        assert!(
            curve(&with(params.clone(), key, number(value))).is_err(),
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
                ("angles", floats(angles)),
                ("color", floats([255.0, 128.0, 0.0])),
                ("brightness", number(3.0)),
                ("brightnessscale", number(2.0)),
                ("bakedshadowindex", string(channel)),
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

#[test]
fn keeps_a_disabled_sun_dark_with_its_direction_and_shadows() {
    let light = |enabled: Option<&str>| {
        let mut keys = vec![
            ("angles", floats([60.0, 180.0, 0.0])),
            ("color", floats([255.0, 255.0, 255.0])),
            ("brightness", number(2.0)),
            ("bakedshadowindex", string("1")),
        ];
        if let Some(enabled) = enabled {
            keys.push(("enabled", string(enabled)));
        }
        sun(&[entity("light_environment", &keys)]).expect("sun")
    };
    let lit = light(None);
    assert_eq!(lit.color, [2.0; 3]);
    assert_eq!(light(Some("1")), lit);
    let off = light(Some("0"));
    assert_eq!(off.color, [0.0; 3]);
    assert_eq!((off.direction, off.channel), (lit.direction, lit.channel));
    // The sky still lights; only the sun's bounce goes with it.
    assert!(off.ambient.constant[0] > 0.0);
    assert!(off.ambient.constant[0] < lit.ambient.constant[0]);
}

#[test]
fn builds_the_skys_ambient_light_as_the_game_does() {
    let light = |extra: &[(&'static str, Kv3Value)]| {
        let mut keys = vec![
            // Straight down: the sun is overhead.
            ("angles", floats([90.0, 0.0, 0.0])),
            ("color", floats([255.0, 255.0, 255.0])),
            ("brightness", number(2.0)),
        ];
        keys.extend_from_slice(extra);
        sun(&[entity("light_environment", &keys)])
            .expect("sun")
            .ambient
    };
    let half = srgb_to_linear(128.0 / 255.0);
    let sky = [
        ("skycolor", floats([255.0, 128.0, 0.0])),
        ("skyintensity", number(4.0)),
    ];
    // Without a bounce key its colour is white, alpha one: the sky lights
    // above and the ground bounces it back below; the sun, overhead, bounces
    // its own half from below.
    let ambient = light(&sky);
    let up = ambient.at([0.0, 0.0, 1.0]);
    let down = ambient.at([0.0, 0.0, -1.0]);
    assert_close(&up, &[4.0, 4.0 * half, 0.0]);
    assert_close(&down, &[4.0 + 2.0, 4.0 * half + 2.0, 2.0]);

    // A bounce of grey at half alpha.
    let mut keys = sky.to_vec();
    keys.push(("skyambientbounce", floats([128.0, 128.0, 128.0, 127.5])));
    let ambient = light(&keys);
    // Half bounce 0.25: vertical = sky * 0.25 * (1 - bounce) - sun * bounce * 0.25,
    // constant = sky * (0.75 + 0.25 * bounce) + sun * bounce * 0.25.
    let vertical = |sky: f32| sky * 0.25 * (1.0 - half) - 2.0 * half * 0.25;
    let constant = |sky: f32| sky * (0.75 + 0.25 * half) + 2.0 * half * 0.25;
    assert_close(
        &ambient.vertical,
        &[vertical(4.0), vertical(4.0 * half), vertical(0.0)],
    );
    assert_close(
        &ambient.constant,
        &[constant(4.0), constant(4.0 * half), constant(0.0)],
    );

    // A black lower hemisphere halves the sky and moves it all above, and
    // ignores the alpha.
    keys.push(("lower_hemisphere_is_black", string("1")));
    let ambient = light(&keys);
    let sky_bounce = 2.0 * half * 0.5;
    let sun_bounce = 2.0 * half * 0.5;
    assert_close(
        &[ambient.vertical[0], ambient.constant[0]],
        &[2.0 - sky_bounce - sun_bounce, 2.0 + sky_bounce + sun_bounce],
    );
    // Said not to be black, the sky lights every direction alike.
    keys.pop();
    keys.push(("lower_hemisphere_is_black", string("0")));
    let ambient = light(&keys);
    let sky_bounce = 4.0 * half * 0.5;
    assert_close(
        &[ambient.vertical[0], ambient.constant[0]],
        &[-sky_bounce - sun_bounce, 4.0 + sky_bounce + sun_bounce],
    );
}

#[test]
fn lends_the_maps_sun_to_a_skybox_without_one_unshadowed() {
    let donor = sun(&[entity(
        "light_environment",
        &[
            ("angles", floats([60.0, 180.0, 0.0])),
            ("color", floats([255.0, 255.0, 255.0])),
            ("bakedshadowindex", string("2")),
        ],
    )])
    .expect("sun");
    let mut report = LightingReport::default();
    let light = load(
        &mut Source::default(),
        &object([]),
        &[],
        Some(&donor),
        false,
        &mut report,
    )
    .expect("borrowed");
    assert_eq!(light.lighting.sun_direction, donor.direction);
    assert_eq!(light.lighting.sun_color, donor.color);
    assert!(!report.fallbacks.contains_key(&LightingFallback::Sun));
    // A sky of its own wins.
    let own = entity(
        "light_environment",
        &[
            ("angles", floats([90.0, 0.0, 0.0])),
            ("color", floats([255.0, 0.0, 0.0])),
        ],
    );
    let light = load(
        &mut Source::default(),
        &object([]),
        &[own],
        Some(&donor),
        false,
        &mut LightingReport::default(),
    )
    .expect("own");
    assert_eq!(light.lighting.sun_color, [1.0, 0.0, 0.0]);
}

pub(in super::super) fn vpost(has_tonemap: bool) -> Kv3Value {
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

/// A world with version 8.2 lightmaps of these names.
fn world(version: i64, names: &[&str]) -> Kv3Value {
    object([(
        "m_worldLightingInfo",
        object([
            ("m_nLightmapVersionNumber", Kv3Value::Integer(version)),
            ("m_nLightmapGameVersionNumber", Kv3Value::Integer(2)),
            ("m_vLightmapUvScale", floats([1.25, 0.0])),
            (
                "m_lightMaps",
                Kv3Value::Array(names.iter().map(|name| string(name)).collect()),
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
    let found = lightmap(&mut source, &world(8, &names), Some(0), false).expect("lightmap");
    assert_eq!(found.irradiance.encoding, Encoding::Bc6h);
    assert_eq!(found.irradiance.level.data, [5; 16]);
    assert_eq!(found.shadow.encoding, Encoding::Bc4);
    assert_eq!(found.shadow.level.data, shadow);
    // A component that is not positive stands for one.
    assert_eq!(found.uv_scale, [1.25, 1.0]);

    for unusable in [
        world(7, &names),
        // Only the directional texture, whose name merely ends alike.
        world(8, &[DIRECTIONAL, SHADOWS]),
        world(8, &[IRRADIANCE]),
        object([]),
    ] {
        assert!(lightmap(&mut source, &unusable, Some(0), false).is_err());
    }
    // A sun without baked shadows needs no shadow texture: one block of zeros
    // stands in.
    let found = lightmap(&mut source, &world(8, &[IRRADIANCE]), None, false).expect("lightmap");
    assert_eq!(
        (
            found.shadow.encoding,
            found.shadow.level.width,
            found.shadow.level.height
        ),
        (Encoding::Bc4, 4, 4)
    );
    assert_eq!(found.shadow.level.data, [0; 8]);
}

#[test]
fn ships_only_the_suns_channel_of_the_shadows() {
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
        lightmap(&mut source, &world(8, &names), channel, false)
            .map(|found| (found.shadow.encoding, found.shadow.level.data))
    };

    let halves = |first: u8| [first..first + 8, first + 16..first + 24];
    for (channel, half) in [(0, 0), (1, 8)] {
        let (encoding, data) = read(21, &blocks, Some(channel)).expect("BC5");
        assert_eq!(encoding, Encoding::Bc4);
        assert_eq!(data, halves(half).into_iter().flatten().collect::<Vec<_>>());
    }
    // A four-channel texture ships its sun's channel encoded again.
    let four = [bc7_block(3, 255), bc7_block(3, 65)].concat();
    let (encoding, data) = read(20, &four, Some(3)).expect("BC7");
    assert_eq!(encoding, Encoding::Bc4);
    assert_eq!(data.len(), 16);
    assert_eq!(decode_bc4(&data[..8]), [255; 16]);
    assert_eq!(decode_bc4(&data[8..]), [65; 16]);
    // Without the sun's shadows none of it ships.
    assert_eq!(
        read(20, &four, None).expect("BC7"),
        (Encoding::Bc4, vec![0; 8])
    );
    // A texture without the sun's channel says nothing about its shadows.
    assert!(read(21, &blocks, Some(2)).is_err());
    assert!(read(27, &[0; 8], Some(1)).is_err());
}

#[test]
fn encodes_a_bc4_block_within_a_fourteenth_of_its_range() {
    // Constant, the two ends only, and a ramp with values between the levels.
    let ramp: [u8; 16] = std::array::from_fn(|i| 40 + u8::try_from(i).unwrap() * 13);
    let ends: [u8; 16] = std::array::from_fn(|i| if i % 3 == 0 { 255 } else { 0 });
    for values in [[77; 16], ends, ramp] {
        let decoded = decode_bc4(&encode_bc4_block(values));
        let high = values.into_iter().max().unwrap();
        let low = values.into_iter().min().unwrap();
        let bound = f32::from(high - low) / 14.0 + 1.0;
        for (texel, (value, decoded)) in values.into_iter().zip(decoded).enumerate() {
            let error = (f32::from(value) - f32::from(decoded)).abs();
            assert!(error <= bound, "texel {texel}: {value} became {decoded}");
        }
        if high == low || values == ends {
            assert_eq!(decoded, values);
        }
    }
}

#[test]
fn stands_in_for_lighting_data_that_a_map_lacks() {
    let mut report = LightingReport::default();
    let light = load_world(&mut Source::default(), &object([]), &mut report).expect("fallbacks");
    assert_eq!(light.lighting, Lighting::default());
    assert_eq!(light.lighting.sun_color, [0.0; 3]);
    assert_eq!(light.post.tonemap, Tonemap::filmic());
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
        Kv3Value::Array(vec![string("maps/x/entities/a.vents")]),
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
        Kv3Value::Array(vec![string("maps/x/entities/a.vents")]),
    )]);
    let mut report = LightingReport::default();
    assert!(matches!(
        load_world(&mut lumps, &named, &mut report),
        Err(SourceAssetError::Io { .. })
    ));

    // No sun here, so the shadows are not read; the irradiance is.
    let mut textures = lightmapped_source(27, &[0; 8]);
    textures.offline = Some(IRRADIANCE);
    assert!(matches!(
        load_world(
            &mut textures,
            &world(8, &[IRRADIANCE, SHADOWS]),
            &mut report
        ),
        Err(SourceAssetError::Io { .. })
    ));
    // A sun with baked shadows reads them.
    let shadowed = entity(
        "light_environment",
        &[
            ("angles", floats([60.0, 180.0, 0.0])),
            ("color", floats([255.0, 255.0, 255.0])),
            ("bakedshadowindex", string("0")),
        ],
    );
    let mut textures = lightmapped_source(27, &[0; 8]);
    textures.offline = Some(SHADOWS);
    assert!(matches!(
        load(
            &mut textures,
            &world(8, &[IRRADIANCE, SHADOWS]),
            &[shadowed],
            None,
            true,
            &mut report
        ),
        Err(SourceAssetError::Io { .. })
    ));
}

/// Lightmapped, probe lit and unlit draws of one material path each.
fn lit_scene(with_lightmap: bool) -> MapRender {
    let flagged = |material: &str| {
        with(
            draw_call(material),
            "m_bHasBakedLightingFromLightMap",
            Kv3Value::Bool(true),
        )
    };
    let calls = vec![flagged("a.vmat"), draw_call("a.vmat"), flagged("glow.vmat")];
    let mut assets = Assets::new(node(vec![scene_object("m.vmdl", IDENTITY)], Vec::new()));
    assets.models.insert("m.vmdl".to_owned(), model(calls));
    assets.data.insert(
        "glow.vmat".to_owned(),
        with(surface(), "m_shaderName", string("csgo_unlitgeneric.vfx")),
    );
    if with_lightmap {
        add_lightmap(&mut assets);
    }
    assets.assemble()
}

/// A black lightmap of one block, the sun's shadows in BC4.
fn add_lightmap(assets: &mut Assets) {
    let names = ["maps/x/irradiance.vtex", "maps/x/direct_light_shadows.vtex"];
    let world = assets.data["maps/de_test/world.vwrld"].clone();
    let info = object([
        ("m_nLightmapVersionNumber", int(8)),
        ("m_nLightmapGameVersionNumber", int(2)),
        ("m_vLightmapUvScale", floats([1.0, 1.0])),
        ("m_lightMaps", list(names.map(string))),
    ]);
    assets.data.insert(
        "maps/de_test/world.vwrld".to_owned(),
        with(world, "m_worldLightingInfo", info),
    );
    for (name, format, length) in [(names[0], 19, 16), (names[1], 27, 8)] {
        let texture = light_texture(format, [4, 4, 1], 0, &vec![0; length]);
        assets.files.insert(name.to_owned(), texture);
    }
}

#[test]
fn lights_a_draw_from_its_own_stream_unless_it_is_lightmapped() {
    let streamed = |call: Kv3Value| {
        let call = with(
            call,
            "m_bHasBakedLightingFromVertexStream",
            Kv3Value::Bool(true),
        );
        with(
            call,
            "m_vertexBuffers",
            list([binding(0), binding(1), binding(2)]),
        )
    };
    let calls = vec![
        streamed(with(
            draw_call("a.vmat"),
            "m_bHasBakedLightingFromLightMap",
            Kv3Value::Bool(true),
        )),
        streamed(draw_call("a.vmat")),
        // Flagged, without a stream of its own.
        with(draw_call("a.vmat"), "m_nFlags", int(0x10)),
    ];
    let mut fixture = with_buffers(
        model(calls),
        vec![
            buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
            buffer(
                2,
                5,
                4,
                vec![input("texcoord", 3, 35, 0), input("TEXCOORD", 0, 37, 0)],
            ),
            buffer(4, 5, 4, vec![input("COLOR", 1, 28, 0)]),
        ],
    );
    fixture
        .blocks
        .0
        .push(Block::Raw([40, 80, 0, 170].repeat(5)));
    let lit = |lightmapped: bool| {
        let mut assets = Assets::new(node(vec![scene_object("m.vmdl", IDENTITY)], Vec::new()));
        assets.models.insert("m.vmdl".to_owned(), fixture.clone());
        if lightmapped {
            add_lightmap(&mut assets);
        }
        let render = assets.assemble();
        let streams = render
            .batches
            .iter()
            .filter_map(|batch| match &batch.light {
                BatchLight::Stream(light) => Some(light.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let counts = &render.report.lighting;
        (
            streams,
            counts.lightmapped_vertices,
            counts.vertex_lit_draws,
            counts.flagged_vertex_light_draws,
            counts.unread_vertex_light_draws,
        )
    };
    // (40 / 255 * 6 * 170 / 255)^2 is (80 / 255)^2 * 4, under the whole sun.
    let light = [80, 160, 0, 255];
    assert_eq!(lit(true), (vec![vec![light; 3]], 3, 1, 3, 1));
    assert_eq!(lit(false), (vec![vec![light; 6]], 0, 2, 3, 1));
}

#[test]
fn keeps_lightmap_coordinates_and_lights_every_lit_vertex_from_the_probes() {
    let render = lit_scene(true);
    assert!(render.lighting.lightmap.is_some());
    let [probed, lightmapped, unlit] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    // One material, two kinds of light, two batches.
    assert_eq!(probed.material, lightmapped.material);
    // The third coordinate set of vertices 2, 3 and 4, as stored. Without
    // probe volumes no probe light stands in where the lightmap is unlit: the
    // sky does not fill in for a lightmap.
    assert!(
        matches!(&lightmapped.light, BatchLight::Lightmap { coordinates, light }
            if *coordinates == [[2, 32_769], [3, 32_769], [4, 32_769]]
                && *light == [[0, 0, 0, 255]; 3]),
        "{:?}",
        lightmapped.light
    );
    // Without probe volumes and without a sun: the sky's light, which is
    // none, and the sun unshadowed.
    assert!(
        matches!(&probed.light, BatchLight::Vertex(light) if *light == [[0, 0, 0, 255]; 3]),
        "{:?}",
        probed.light
    );
    assert!(matches!(unlit.light, BatchLight::None));
    let counts = &render.report.lighting;
    assert_eq!(
        (
            counts.lightmapped_vertices,
            counts.probe_lit_vertices,
            counts.unlit_vertices,
            counts.draws_without_lightmap_uv,
            counts.uncovered_probe_vertices,
        ),
        (3, 3, 3, 0, 6)
    );

    // Without a lightmap the coordinates are of no use: one probe lit batch.
    let render = lit_scene(false);
    assert!(render.lighting.lightmap.is_none());
    let [probed, _] = render.batches.as_slice() else {
        panic!("{:?}", render.batches);
    };
    assert!(matches!(&probed.light, BatchLight::Vertex(light) if light.len() == 6));
    assert!(
        render
            .report
            .lighting
            .fallbacks
            .contains_key(&LightingFallback::Lightmap)
    );
}

#[test]
fn lights_a_draw_from_the_probes_when_its_lightmap_coordinates_cannot_be_read() {
    let call = with(
        draw_call("a.vmat"),
        "m_bHasBakedLightingFromLightMap",
        Kv3Value::Bool(true),
    );
    let read = model(vec![call.clone()]).read().unwrap();
    let draw = &read.meshes[0].draws[0];
    assert_eq!(draw.lightmap_uvs.len(), draw.positions.len());
    assert!(!draw.unread_lightmap_uvs);
    // The stream alone does not make a draw lightmapped.
    let plain = model(vec![draw_call("a.vmat")]).read().unwrap();
    assert_eq!(plain.meshes[0].draws[0].lightmap_uvs, [] as [[u16; 2]; 0]);

    // Another format, and no stream at all.
    for inputs in [
        vec![input("texcoord", 3, 16, 0), input("TEXCOORD", 0, 37, 0)],
        vec![input("TEXCOORD", 0, 37, 0)],
    ] {
        let fixture = with_buffers(
            model(vec![call.clone()]),
            vec![
                buffer(1, 5, 12, vec![input("POSITION", 0, 6, 0)]),
                buffer(2, 5, 4, inputs),
            ],
        );
        let mut assets = Assets::new(node(vec![scene_object("m.vmdl", IDENTITY)], Vec::new()));
        assets.models.insert("m.vmdl".to_owned(), fixture);
        let render = assets.assemble();
        assert!(matches!(render.batches[0].light, BatchLight::Vertex(_)));
        assert_eq!(render.report.lighting.draws_without_lightmap_uv, 1);
    }
}

/// Where a light's frustum puts `point`, after the divide.
fn ndc(light: &Light, point: [f32; 3]) -> [f32; 3] {
    let p = [point[0], point[1], point[2], 1.0];
    let clip = light
        .frustum
        .map(|row| (0..4).map(|i| row[i] * p[i]).sum::<f32>());
    [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]]
}

fn inside(light: &Light, point: [f32; 3]) -> bool {
    let [x, y, z] = ndc(light, point);
    let p = [point[0], point[1], point[2], 1.0];
    let boxed = light
        .bounds
        .iter()
        .all(|row| (0..4).map(|i| row[i] * p[i]).sum::<f32>().abs() <= 1.0);
    x > -1.0 && x < 1.0 && y > -1.0 && y < 1.0 && z > 0.0 && z < 1.0 && boxed
}

/// The lights of these entities.
fn lights_of(entities: &[Entity]) -> Vec<Light> {
    let (lights, left_out) = lights::read(entities);
    assert_eq!(left_out, 0);
    lights
}

fn light2(class: &str, keys: &[(&'static str, Kv3Value)]) -> Entity {
    let mut values = vec![
        ("origin", floats([0.0, 0.0, 200.0])),
        // Straight down: forward -Z, the side +Y, up +X.
        ("angles", floats([90.0, 0.0, 0.0])),
        ("range", number(300.0)),
        ("color", floats([255.0, 255.0, 255.0])),
    ];
    values.extend_from_slice(keys);
    entity(class, &values)
}

#[test]
fn reads_the_lights_the_game_shades_at_run_time() {
    let perspective = light2(
        "light_barn",
        &[
            ("size_params", floats([0.5, 0.5, 1.0])),
            ("brightness", number(1.0)),
            ("directlight", number(3.0)),
            ("bakedshadowindex", string("2")),
        ],
    );
    let [light] = lights_of(&[perspective]).try_into().expect("one light");
    // One unit behind the origin, a pyramid twice as deep as wide.
    assert_close(&light.position, &[0.0, 0.0, 201.0, 1.0]);
    assert!(inside(&light, [0.0, 0.0, 0.0]));
    assert!(inside(&light, [90.0, 0.0, 0.0]) && !inside(&light, [110.0, 0.0, 0.0]));
    assert!(!inside(&light, [0.0, 0.0, -110.0]) && !inside(&light, [0.0, 0.0, 201.5]));
    // Two, the exposure value one, a hundred units past the luminaire.
    assert!((light.color[0] / 101.0_f32.powi(2) - 2.0).abs() < 1e-4);
    assert_eq!(light.channel, Some(2));
    assert_eq!(light.edge, [0.75, 0.75, 0.0]);
    assert!((light.reach[0][2] + 100.0).abs() < 1e-3);

    let orthographic = light2(
        "light_barn",
        &[
            ("size_params", floats([100.0, 50.0, 0.0])),
            ("shear", floats([30.0, 0.0])),
            ("shape", number(1.0)),
        ],
    );
    let [light] = lights_of(&[orthographic]).try_into().expect("one light");
    // From up and a little toward -Y, without falloff.
    assert_eq!(light.position[3], 0.0);
    let length = 30.0_f32.hypot(300.0);
    assert_close(&light.position[..3], &[0.0, -30.0 / length, 300.0 / length]);
    assert_eq!(light.color, [1.0; 3]);
    // Sheared: a hundred units down, the box has moved ten toward +Y.
    assert!(inside(&light, [0.0, 105.0, 100.0]) && !inside(&light, [0.0, -95.0, 100.0]));
    assert_eq!(light.edge[2], 1.0);

    let omni = |castshadows: f64| {
        entity(
            "light_omni2",
            &[
                ("origin", floats([0.0; 3])),
                ("range", number(100.0)),
                ("luminaire_size", number(8.0)),
                ("colormode", number(1.0)),
                ("colortemperature", number(2000.0)),
                ("castshadows", number(castshadows)),
                ("bakedshadowindex", string("1")),
                ("precomputedfieldsvalid", string("1")),
                ("precomputedobborigin", floats([0.0, 0.0, 0.0])),
                ("precomputedobbextent", floats([50.0, 50.0, 50.0])),
                ("precomputedobbangles", floats([0.0; 3])),
            ],
        )
    };
    // Split into faces, which the main box does not bound.
    let [light] = lights_of(&[omni(1.0)]).try_into().expect("one light");
    assert!(inside(&light, [-60.0, 0.0, 0.0]));
    assert_eq!(light.bounds, [[0.0; 4]; 3]);
    assert_eq!(light.reach, [[-100.0; 3], [100.0; 3]]);
    let [light] = lights_of(&[omni(0.0)]).try_into().expect("one light");
    // A box all around it, cut down to its precomputed box.
    assert!(inside(&light, [-45.0, 0.0, 0.0]) && !inside(&light, [-60.0, 0.0, 0.0]));
    assert_eq!(light.reach, [[-50.0; 3], [50.0; 3]]);
    assert_close(&light.position, &[0.0, 0.0, 0.0, 1.0]);
    // Full to 90 units, gone at 100.
    assert!((light.distance_fade[0] + light.distance_fade[1] * 95.0 - 0.5).abs() < 1e-3);
    assert_eq!(light.angle_fade, [1.0, 0.0]);
    assert_close(&light.segment, &[0.0, 8.0, 0.0]);
    // 2000 K is orange.
    let green = srgb_to_linear((99.470_8 * 20.0_f32.ln() - 161.119_57) / 255.0);
    assert_close(
        &light.color.map(|value| value / 10_000.0)[..2],
        &[1.0, green],
    );

    let rect = light2("light_rect", &[]);
    let [light] = lights_of(&[rect]).try_into().expect("one light");
    // Only the hemisphere in front.
    let fade = |toward: f32| light.angle_fade[0] + light.angle_fade[1] * toward;
    assert!((fade(-1.0) - 1.0).abs() < 1e-4 && fade(1.0) < 0.0);

    // Baked, switched off, without diffuse light or range, or not a light2.
    for keys in [
        vec![("directlight", number(1.0))],
        vec![("enabled", string("0"))],
        vec![("renderdiffuse", string("0"))],
        vec![("range", number(0.0))],
    ] {
        assert_eq!(lights_of(&[light2("light_omni2", &keys)]), []);
    }
    assert_eq!(lights_of(&[light2("light_spot", &[])]), []);
}

#[test]
fn keeps_the_brightest_lights_and_leaves_out_those_without_finite_constants() {
    let mut entities = (0..=MAX_LIGHTS)
        .map(|index| {
            #[allow(clippy::cast_precision_loss, reason = "a small count")]
            let brightness = index as f64 / 100.0;
            light2("light_omni2", &[("brightness", number(brightness))])
        })
        .collect::<Vec<_>>();
    // Its precomputed box has no extent, and its frustum no width.
    entities.push(light2(
        "light_barn",
        &[
            ("size_params", floats([0.5, 0.5, 1.0])),
            ("precomputedfieldsvalid", string("1")),
            ("precomputedobborigin", floats([0.0; 3])),
            ("precomputedobbextent", floats([0.0; 3])),
            ("precomputedobbangles", floats([0.0; 3])),
        ],
    ));
    entities.push(light2(
        "light_barn",
        &[("size_params", floats([0.0, 0.5, 1.0]))],
    ));
    let (lights, left_out) = lights::read(&entities);
    assert_eq!((lights.len(), left_out), (MAX_LIGHTS, 3));
    // The dimmest is the one past the cap.
    let dimmest = lights::read(&entities[..1]).0[0].color[0];
    assert!(lights.iter().all(|light| light.color[0] > dimmest));
    assert!(lights.is_sorted_by(|a, b| a.color[0] >= b.color[0]));

    // An outer cone under a thousandth of a degree.
    let narrow = light2(
        "light_omni2",
        &[
            ("outer_angle", number(0.0005)),
            ("inner_angle", number(0.0001)),
        ],
    );
    assert_eq!(lights_of(&[narrow]).len(), 1);
}

#[test]
fn ships_the_shadows_as_stored_once_a_light_needs_them() {
    let four = [bc7_block(3, 255), bc7_block(1, 65)].concat();
    let blocks: Vec<u8> = (0..32).collect();
    let names = [IRRADIANCE, SHADOWS];
    let read = |format: u8, data: &[u8], sun: Option<usize>| {
        let mut source = Source::default();
        source.files.insert(
            IRRADIANCE.to_owned(),
            light_texture(19, [4, 4, 1], ARRAY, &[0; 16]),
        );
        source.files.insert(
            SHADOWS.to_owned(),
            light_texture(format, [8, 4, 1], ARRAY, data),
        );
        lightmap(&mut source, &world(8, &names), sun, true).map(|found| {
            (
                found.shadow.encoding,
                found.shadow.level.data,
                found.sun_channel,
            )
        })
    };
    assert_eq!(
        read(20, &four, Some(3)).expect("BC7"),
        (Encoding::Bc7, four.clone(), Some(3))
    );
    // A sun without baked shadows, as Office's: the lights still need them.
    assert_eq!(
        read(20, &four, None).expect("BC7"),
        (Encoding::Bc7, four, None)
    );
    assert_eq!(
        read(21, &blocks, Some(1)).expect("BC5"),
        (Encoding::Bc5, blocks.clone(), Some(1))
    );
    assert!(read(21, &blocks, Some(2)).is_err());

    // A light with baked shadows asks for them.
    let mut source = lightmapped_source(20, &bc7_block(0, 255));
    let sun = entity(
        "light_environment",
        &[
            ("angles", floats([60.0, 0.0, 0.0])),
            ("color", floats([255.0; 3])),
        ],
    );
    let barn = light2(
        "light_barn",
        &[
            ("size_params", floats([0.5, 0.5, 1.0])),
            ("bakedshadowindex", string("0")),
        ],
    );
    let mut report = LightingReport::default();
    let light = load(
        &mut source,
        &world(8, &names),
        &[sun, barn],
        None,
        true,
        &mut report,
    )
    .expect("lighting");
    let lightmap = light.lighting.lightmap.expect("lightmap");
    assert_eq!(
        (lightmap.shadow.encoding, lightmap.sun_channel),
        (Encoding::Bc7, None)
    );
    assert_eq!((report.lights, report.shadowed_lights), (1, 1));
    // The 3D skybox draws none.
    let mut report = LightingReport::default();
    let light = load(
        &mut source,
        &world(8, &names),
        &[light2("light_omni2", &[])],
        None,
        false,
        &mut report,
    )
    .expect("lighting");
    assert_eq!(light.lighting.lights, []);
    assert_eq!(report.lights, 0);
}
