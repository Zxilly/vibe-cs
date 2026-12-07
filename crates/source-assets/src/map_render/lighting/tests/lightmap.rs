use super::*;
use crate::map_scene::Encoding;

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
