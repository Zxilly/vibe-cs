//! Skies built in code: no game bytes are involved.
use std::collections::BTreeMap;

use super::{
    super::{
        assemble,
        tests::{Assets, IDENTITY, draw_call, model, node, scene_object, surface},
    },
    *,
};
use crate::{
    Kv3Value, SkipReason, SourceAssetError,
    map_scene::Encoding,
    test_support::{
        kv3::{floats, int, list, object, string, with},
        light_texture,
    },
};

const SKY: &str = "prefabs/x/sky";

fn values(class: &str, extra: &[(&str, Kv3Value)]) -> Kv3Value {
    let mut values = BTreeMap::from([("classname".to_owned(), string(class))]);
    for (key, value) in extra {
        values.insert((*key).to_owned(), value.clone());
    }
    Kv3Value::Object(values)
}

fn entity(class: &str, extra: &[(&str, Kv3Value)]) -> Entity {
    Entity::new(values(class, extra).object().unwrap())
}

fn pointing(target: &str) -> Kv3Value {
    values(
        "skybox_reference",
        &[
            ("targetmapname", string(target)),
            ("origin", floats([1.0, 2.0, 3.0])),
        ],
    )
}

#[test]
fn takes_the_sky_world_from_the_reference_and_refuses_unsafe_names() {
    let found = |target: &str| {
        let entities = [entity(
            "skybox_reference",
            &[("targetmapname", string(target))],
        )];
        reference(&entities).and_then(|reference| reference.map_name)
    };
    assert_eq!(
        found("maps/prefabs/de_x/3dskybox.vmap").as_deref(),
        Some("prefabs/de_x/3dskybox")
    );
    assert_eq!(
        found("maps\\de_x_skybox.vmap").as_deref(),
        Some("de_x_skybox")
    );
    for target in [
        "maps/../secret.vmap",
        "maps/a/./b.vmap",
        "maps//b.vmap",
        "maps/c:/b.vmap",
        "maps/.vmap",
        "other/b.vmap",
        "maps/b.vpk",
    ] {
        assert_eq!(found(target), None, "{target}");
    }
    assert_eq!(reference(&[entity("skybox_reference", &[])]), None);
}

#[test]
fn views_the_sky_from_its_camera_or_its_origin_at_one_to_one() {
    let seen = |extra: &[(&str, Kv3Value)]| {
        let camera = camera(&[entity("sky_camera", extra)]);
        (camera.origin, camera.scale)
    };
    assert_eq!(
        seen(&[("origin", string("5 6 7")), ("scale", string("16"))]),
        ([5.0, 6.0, 7.0], 16.0)
    );
    for scale in [int(0), int(-4)] {
        assert_eq!(seen(&[("scale", scale)]), ([0.0; 3], 1.0));
    }
    let huge = [("origin", string("1e39 0 0")), ("scale", string("1e39"))];
    assert_eq!(seen(&huge), ([0.0; 3], 1.0));
    let absent = camera(&[]);
    assert_eq!((absent.origin, absent.scale), ([0.0; 3], 1.0));
}

/// A sky cube of one level, 4 texels a face.
fn cube() -> Vec<u8> {
    light_texture(19, [4, 4, 1], 1 << 4, &[7; 96])
}

fn sky_material() -> Kv3Value {
    let named = |name: &str, key: &str, value: Kv3Value| {
        list([object([("m_name", string(name)), (key, value)])])
    };
    object([
        ("m_shaderName", string("sky.vfx")),
        (
            "m_textureParams",
            named("g_tSkyTexture", "m_pValue", string("sky/cube.vtex")),
        ),
        (
            "m_floatParams",
            named(
                "g_flBrightnessExposureBias",
                "m_flValue",
                Kv3Value::Float(1.0),
            ),
        ),
    ])
}

/// The files of a sky world: one lightmapped, one probe lit and one effect
/// draw.
fn skybox() -> Assets {
    let mut assets = Assets::default();
    let flagged = with(
        draw_call("a.vmat"),
        "m_bHasBakedLightingFromLightMap",
        Kv3Value::Bool(true),
    );
    let calls = vec![flagged, draw_call("b.vmat"), draw_call("haze.vmat")];
    assets.models.insert("s.vmdl".to_owned(), model(calls));
    for material in ["a.vmat", "b.vmat"] {
        assets.data.insert(material.to_owned(), surface());
    }
    assets.data.insert(
        "haze.vmat".to_owned(),
        with(surface(), "m_shaderName", string("csgo_effects.vfx")),
    );
    let names = ["maps/s/irradiance.vtex", "maps/s/direct_light_shadows.vtex"];
    let info = object([
        ("m_nLightmapVersionNumber", int(8)),
        ("m_nLightmapGameVersionNumber", int(2)),
        ("m_vLightmapUvScale", floats([1.0, 1.0])),
        ("m_lightMaps", list(names.map(string))),
    ]);
    assets.data.insert(
        format!("maps/{SKY}/world.vwrld"),
        object([
            (
                "m_worldNodes",
                list([object([("m_worldNodePrefix", string("maps/s/n"))])]),
            ),
            ("m_worldLightingInfo", info),
        ]),
    );
    assets.data.insert(
        "maps/s/n.vwnod".to_owned(),
        node(vec![scene_object("s.vmdl", IDENTITY)], Vec::new()),
    );
    for (name, format, length) in [(names[0], 19, 16), (names[1], 27, 8)] {
        let texture = light_texture(format, [4, 4, 1], 0, &vec![0; length]);
        assets.files.insert(name.to_owned(), texture);
    }
    assets.place_entities(
        SKY,
        vec![
            values("sky_camera", &[("scale", int(16))]),
            values(
                "light_environment",
                &[
                    ("angles", floats([90.0, 0.0, 0.0])),
                    ("color", floats([255.0; 3])),
                    ("bakedshadowindex", int(0)),
                ],
            ),
            values(
                "env_sky",
                &[
                    ("skyname", string("sky.vmat")),
                    ("brightnessscale", Kv3Value::Float(0.5)),
                    ("tint_color", floats([255.0, 255.0, 0.0])),
                    ("angles", floats([0.0, 90.0, 0.0])),
                ],
            ),
        ],
    );
    assets.data.insert("sky.vmat".to_owned(), sky_material());
    assets.files.insert("sky/cube.vtex".to_owned(), cube());
    assets
}

fn map() -> Assets {
    let mut map = Assets::new(node(Vec::new(), Vec::new()));
    map.place_entities("de_test", vec![pointing(&format!("maps/{SKY}.vmap"))]);
    map
}

#[test]
fn assembles_the_skybox_with_its_own_light_and_the_sky_behind_it() {
    let render = assemble(&mut map(), &mut skybox(), "de_test").unwrap();
    assert_eq!(render.report.sky_fallback, None);
    let sky = render.sky.as_ref().expect("a 3D skybox");
    assert_eq!(sky.reference, [1.0, 2.0, 3.0]);
    assert_eq!(sky.camera.scale, 16.0);
    // Its own sun, from straight above.
    assert!((sky.render.lighting.sun_direction[2] - 1.0).abs() < 1e-5);
    assert_eq!(sky.render.lighting.sun_color, [1.0; 3]);
    assert!(sky.render.lighting.lightmap.is_none());

    // The lightmapped draw now carries its light per vertex: what its lightmap
    // held, black and unshadowed. The probes would stand in for the black,
    // but this world has no probe volume, so nothing does.
    let [lightmapped, probed] = ["a.vmat", "b.vmat"].map(|material| {
        sky.render
            .batches
            .iter()
            .find(|batch| batch.material == material)
            .expect("a batch")
    });
    assert!(
        matches!(&lightmapped.light, BatchLight::Vertex(light) if *light == [[0, 0, 0, 255]; 3]),
        "{:?}",
        lightmapped.light
    );
    // Without probes, the sky's light: from a white sky one above, the sun
    // overhead bouncing none onto an upward face, sqrt(1 / 4) of a byte.
    assert!(
        matches!(&probed.light, BatchLight::Vertex(light) if *light == [[128, 128, 128, 255]; 3]),
        "{:?}",
        probed.light
    );
    // The haze card is left out, which is no hole.
    assert_eq!(sky.render.batches.len(), 2);
    assert_eq!(
        sky.render.report.skipped_materials["haze.vmat"].reason,
        SkipReason::SkyHaze
    );
    assert!(!SkipReason::SkyHaze.is_missing());
    assert!(
        !sky.render
            .report
            .lighting
            .fallbacks
            .contains_key(&LightingFallback::Tonemap)
    );

    let backdrop = render.backdrop.expect("a 2D sky");
    assert_eq!(
        (backdrop.cube.name.as_str(), backdrop.cube.encoding),
        ("sky/cube.vtex", Encoding::Bc6h)
    );
    assert_eq!((backdrop.cube.source_size, backdrop.cube.size), (4, 4));
    assert_eq!(backdrop.cube.levels, [vec![7; 96]]);
    // Twice by the exposure bias, half by the entity; no blue.
    assert_eq!(backdrop.intensity, [1.0, 1.0, 0.0]);
    assert_eq!(backdrop.yaw, 90.0);
}

#[test]
fn lends_the_maps_sun_to_a_skybox_without_one() {
    let mut sky = skybox();
    sky.place_entities(SKY, vec![values("sky_camera", &[("scale", int(16))])]);
    let mut map = map();
    map.place_entities(
        "de_test",
        vec![
            pointing(&format!("maps/{SKY}.vmap")),
            values(
                "light_environment",
                &[
                    ("angles", floats([90.0, 0.0, 0.0])),
                    ("color", floats([255.0, 0.0, 0.0])),
                    ("brightness", Kv3Value::Float(2.0)),
                    ("skycolor", floats([0.0, 0.0, 255.0])),
                    ("bakedshadowindex", int(0)),
                ],
            ),
        ],
    );
    let render = assemble(&mut map, &mut sky, "de_test").unwrap();
    let sky = render.sky.as_ref().expect("a 3D skybox");
    assert_eq!(sky.render.lighting.sun_color, render.lighting.sun_color);
    assert_eq!(sky.render.lighting.sun_color, [2.0, 0.0, 0.0]);
    assert_eq!(
        sky.render.lighting.sun_direction,
        render.lighting.sun_direction
    );
    assert!(
        !sky.render
            .report
            .lighting
            .fallbacks
            .contains_key(&LightingFallback::Sun)
    );
    // Its lightmap has no sun baked in, so nothing shadows the borrowed one;
    // what the probes would light, the map's blue sky does.
    for batch in &sky.render.batches {
        let BatchLight::Vertex(light) = &batch.light else {
            panic!("{:?}", batch.light);
        };
        assert!(light.iter().all(|light| light[3] == 255), "{light:?}");
    }
    let probed = sky
        .render
        .batches
        .iter()
        .find(|batch| batch.material == "b.vmat")
        .expect("a batch");
    assert!(
        matches!(&probed.light, BatchLight::Vertex(light) if *light == [[0, 0, 128, 255]; 3]),
        "{:?}",
        probed.light
    );
}

#[test]
fn draws_the_map_without_skies_it_cannot_have() {
    // No package holds the sky world, and the map's own env_sky names a
    // material that is not there.
    let mut assets = map();
    assets.place_entities(
        "de_test",
        vec![
            pointing(&format!("maps/{SKY}.vmap")),
            values("env_sky", &[("skyname", string("gone.vmat"))]),
        ],
    );
    let render = assemble(&mut assets, &mut Assets::default(), "de_test").unwrap();
    assert!(render.sky.is_none() && render.backdrop.is_none());
    let reason = render.report.sky_fallback.expect("a reason");
    assert!(reason.contains("world.vwrld_c"), "{reason}");
    let reason = render.report.backdrop_fallback.expect("a reason");
    assert!(reason.starts_with("gone.vmat"), "{reason}");

    // Without a 3D skybox the 2D sky is still drawn.
    let mut assets = Assets::new(node(Vec::new(), Vec::new()));
    assets.place_entities(
        "de_test",
        vec![values("env_sky", &[("skyname", string("sky.vmat"))])],
    );
    let mut files = Assets::default();
    files.data.insert("sky.vmat".to_owned(), sky_material());
    files.files.insert("sky/cube.vtex".to_owned(), cube());
    let render = assemble(&mut assets, &mut files, "de_test").unwrap();
    assert!(render.sky.is_none());
    assert_eq!(render.report.sky_fallback, None);
    assert_eq!(render.backdrop.expect("a 2D sky").intensity, [2.0; 3]);
}

#[test]
fn fails_the_map_on_a_package_fault_in_its_skybox() {
    let mut sky = skybox();
    // The fixture reads this name as a disk that stopped answering.
    let call = draw_call("offline.vmat");
    sky.models.insert("s.vmdl".to_owned(), model(vec![call]));
    assert!(matches!(
        assemble(&mut map(), &mut sky, "de_test"),
        Err(SourceAssetError::Io { .. })
    ));
}
