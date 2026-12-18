use std::collections::{BTreeMap, BTreeSet};

use super::super::{
    AssetSource, MapParticleKind, effect::load_effect, lump_entities, read, vpcf::string,
};
use crate::{
    Cs2AssetStore, Encoding, NativeCableMaterial, SkyPackage, VpkArchive,
    map_render::{Packages, sky},
    material::srgb_to_linear,
};

#[test]
fn ambient_real_install() {
    let Some(installation) = std::env::var_os("VIBE_CS2_INSTALL") else {
        eprintln!("skipping installed VPK check: set VIBE_CS2_INSTALL");
        return;
    };
    let store = Cs2AssetStore::open(installation).unwrap();
    let mut unique = BTreeSet::new();
    let mut definitions = BTreeSet::new();
    let mut total = 0;
    let mut active_total = 0;
    for (map, rope_entities, rope_spans, emitters) in [
        ("de_mirage", 84, 84, 2),
        ("de_dust2", 117, 117, 0),
        ("de_nuke", 69, 66, 2),
        ("de_train", 16, 46, 97),
        ("de_overpass", 11, 34, 34),
        ("de_anubis", 10, 7, 2),
        ("de_ancient", 0, 0, 3),
        ("de_inferno", 28, 32, 2),
    ] {
        let paths = store.map_scene_sources(map).unwrap();
        let archives = paths
            .packages
            .iter()
            .map(|path| VpkArchive::open(path).unwrap())
            .collect::<Vec<_>>();
        let packages = archives.iter().collect::<Vec<_>>();
        let mut source = Packages(&packages);
        let mut ambient = read(&mut source, map).unwrap();
        ambient.emitters.retain(|emitter| {
            emitter
                .texture
                .as_deref()
                .and_then(|texture| texture.split_once("#vpcf1="))
                .is_none_or(|(_, json)| {
                    serde_json::from_str::<serde_json::Value>(json).unwrap()["glow"].is_null()
                })
        });
        let entities = lump_entities(
            &mut source,
            &format!("maps/{map}/entities/default_ents.vents"),
        )
        .unwrap();
        let rope_count = entities
            .iter()
            .filter(|ent| ent.class() == "path_particle_rope_clientside")
            .count();
        eprintln!(
            "{map}: {rope_count} rope entities, {} spans, {} emitters ({} active), wind={}",
            ambient.ropes.len(),
            ambient.emitters.len(),
            ambient
                .emitters
                .iter()
                .filter(|emitter| emitter.start_active)
                .count(),
            ambient.wind.is_some()
        );
        assert_eq!(rope_count, rope_entities, "{map} rope entities");
        assert_eq!(ambient.ropes.len(), rope_spans, "{map} rope spans");
        assert_eq!(ambient.emitters.len(), emitters, "{map} emitters");
        let cable_materials: BTreeSet<_> = ambient
            .ropes
            .iter()
            .filter_map(|rope| rope.material.as_deref())
            .collect();
        if map == "de_mirage" {
            let cable = ambient
                .ropes
                .iter()
                .find(|rope| {
                    rope.material.as_deref() == Some("materials/cable/csgo_placeholder_cable.vmat")
                })
                .and_then(|rope| rope.cable_material)
                .expect("typed placeholder cable material");
            assert_eq!(
                cable,
                NativeCableMaterial {
                    albedo_tint: [srgb_to_linear(129.0 / 255.0); 3],
                    roughness: 1.0,
                    ..NativeCableMaterial::default()
                }
            );
            eprintln!("{map} placeholder cable: {cable:?}");
        }
        if !cable_materials.is_empty() {
            eprintln!("{map} cable materials: {cable_materials:?}");
        }
        total += ambient.emitters.len();
        let mut decoded = BTreeMap::new();
        for emitter in &ambient.emitters {
            load_effect(
                &mut source,
                &emitter.effect_name,
                &mut decoded,
                &mut BTreeSet::new(),
            )
            .unwrap();
        }
        for name in decoded.into_keys() {
            if definitions.insert(name.clone()) {
                let data = source.data(&name).unwrap().unwrap();
                assert_eq!(
                    string(&data, "_class"),
                    Some("CParticleSystemDefinition"),
                    "{name}"
                );
            }
        }
        let playbacks = ambient
            .emitters
            .iter()
            .map(|emitter| {
                unique.insert(emitter.effect_name.clone());
                active_total += usize::from(emitter.start_active);
                let (_, json) = emitter
                    .texture
                    .as_deref()
                    .unwrap()
                    .split_once("#vpcf1=")
                    .unwrap_or_else(|| {
                        panic!("{map}: missing VPCF layers for {}", emitter.effect_name);
                    });
                let playback: serde_json::Value = serde_json::from_str(json).unwrap();
                let layers = playback["layers"].as_array().unwrap();
                assert!(!layers.is_empty(), "{map}: {}", emitter.effect_name);
                for layer in layers {
                    if layer["trail"].is_object() {
                        let path = layer["texture"].as_str().expect("trail texture");
                        assert!(ambient.spritecards.contains_key(path), "{map}: {path}");
                        assert!(layer["life"].is_array(), "{map}: {}", emitter.effect_name);
                        serde_json::from_value::<crate::NativeTrail>(layer["trail"].clone())
                            .unwrap();
                    }
                    assert!(
                        layer["radius"].is_array(),
                        "{map}: missing radius for {}",
                        emitter.effect_name
                    );
                }
                assert!(
                    layers.iter().any(|layer| layer["life"].is_array()),
                    "{map}: missing literal lifetime for {}",
                    emitter.effect_name
                );
                playback
            })
            .collect::<Vec<_>>();
        assert_eq!(ambient.wind.is_some(), map != "de_ancient", "{map} wind");
        let effects = |kind| {
            ambient
                .emitters
                .iter()
                .filter(move |emitter| emitter.kind == kind)
        };
        match map {
            "de_mirage" => {
                assert_eq!(
                    effects(MapParticleKind::DustFog).next().unwrap().bounds,
                    Some([[-64.0, -64.0, -16.0], [64.0, 64.0, 16.0]])
                );
                assert_eq!(effects(MapParticleKind::PaperDevil).count(), 1);
                assert!(playbacks.iter().any(|p| {
                    p["layers"].as_array().unwrap().iter().any(|layer| {
                        layer["style"] == "sand"
                            && layer["radius"] == serde_json::json!([70.0, 80.0])
                    })
                }));
            }
            "de_train" => {
                let rain = effects(MapParticleKind::Rain)
                    .filter(|emitter| emitter.effect_name.ends_with("/rain_volume.vpcf"))
                    .collect::<Vec<_>>();
                assert_eq!(rain.len(), 15);
                assert!(playbacks.iter().any(|p| {
                    let layer = &p["layers"][0];
                    layer["style"] == "rain"
                        && layer["rate"] == 4000.0
                        && layer["velocity"]
                            == serde_json::json!([[0.0, 0.0, -420.0], [50.0, 50.0, -200.0]])
                }));
                let splash = playbacks
                    .iter()
                    .find_map(|p| {
                        let layer = &p["layers"][0];
                        (layer["style"] == "ripple" && !layer["sheet"].is_null()).then_some(layer)
                    })
                    .expect("ground rain uses the authored animated sheet");
                assert_eq!(
                    splash["sheet"],
                    serde_json::json!({"animationRate": 1.0, "centerY": 1.0})
                );
                assert_eq!(splash["radiusScale"], serde_json::json!([0.0, 4.0]));
                let atlas = &ambient.spritecards[splash["texture"].as_str().unwrap()];
                let [sequence] = atlas.sequences.as_slice() else {
                    panic!("one splash sequence")
                };
                assert!(sequence.clamp);
                assert_eq!(sequence.total_time.to_bits(), 63.0_f32.to_bits());
                assert_eq!(sequence.frames.len(), 64);
                assert!(playbacks.iter().any(|p| p["layers"][0]["style"] == "spark"));
                assert!(rain.iter().all(|emitter| {
                    emitter.bounds == Some([[-70.0; 3], [70.0; 3]])
                        && emitter
                            .texture
                            .as_deref()
                            .unwrap()
                            .starts_with("materials/particle/glow_square_01_edgeblur.vtex#vpcf1=")
                }));
            }
            "de_overpass" => {
                assert_eq!(effects(MapParticleKind::DustMotes).count(), 8);
                let counts: Vec<_> = playbacks
                    .iter()
                    .filter_map(|p| p["snapshot"].as_array().map(Vec::len))
                    .collect();
                assert_eq!(counts, [11, 11, 10, 7]);
                let drop = "materials/particle/water_drop.vtex";
                assert!(playbacks.iter().all(|p| p["masks"].get(drop).is_none()));
                assert!(playbacks.iter().any(|p| {
                    p["layers"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|layer| layer["texture"] == drop && layer["trail"].is_object())
                }));
                let mip = &ambient.spritecards[drop].texture.mips[0];
                assert!(mip.data.iter().any(|&byte| byte != 0));
                assert_eq!(
                    effects(MapParticleKind::Steam)
                        .filter(|emitter| emitter
                            .effect_name
                            .ends_with("/bunker_steam_vertical_path.vpcf")
                            && emitter.snapshot.is_some())
                        .count(),
                    4
                );
            }
            "de_anubis" => {
                assert_eq!(effects(MapParticleKind::Waterfall).count(), 2);
                for playback in &playbacks {
                    let styles = playback["layers"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|layer| layer["style"].as_str().unwrap())
                        .collect::<Vec<_>>();
                    assert_eq!(styles, ["ripple", "foam", "spray", "spray", "spray"]);
                }
            }
            "de_inferno" => {
                assert!(playbacks.iter().all(|p| p["layers"][0]["style"] == "steam"));
            }
            "de_ancient" => assert_eq!(
                effects(MapParticleKind::Waterfall)
                    .filter(|emitter| !emitter.start_active)
                    .count(),
                3
            ),
            "de_nuke" => {
                let name = sky::reference(&entities).unwrap().map_name.unwrap();
                let sky_archive = match paths.sky.unwrap() {
                    SkyPackage::Loose(path) => VpkArchive::open(path).unwrap(),
                    SkyPackage::Nested { package, entry } => {
                        archives[package].open_nested(&entry).unwrap().unwrap()
                    }
                };
                let sky_packages = [&sky_archive]
                    .into_iter()
                    .chain(packages.iter().copied())
                    .collect::<Vec<_>>();
                let mut source = Packages(&sky_packages);
                let sky = read(&mut source, &name).unwrap();
                let sky_entities = lump_entities(
                    &mut source,
                    &format!("maps/{name}/entities/default_ents.vents"),
                )
                .unwrap();
                let sky_rope_count = sky_entities
                    .iter()
                    .filter(|entity| entity.class() == "path_particle_rope_clientside")
                    .count();
                eprintln!(
                    "{map} sky: {sky_rope_count} rope entities, {} spans, {} emitters",
                    sky.ropes.len(),
                    sky.emitters.len()
                );
                assert_eq!(sky_rope_count, 14);
                assert_eq!(sky.ropes.len(), 76);
            }
            _ => {}
        }
    }
    assert_eq!(total, 142);
    assert_eq!(unique.len(), 29);
    assert_eq!(definitions.len(), 53);
    assert_eq!(active_total, 126);
}

#[test]
fn ambient_real_glow_control_points_and_trail_parameters() {
    let Some(installation) = std::env::var_os("VIBE_CS2_INSTALL") else {
        eprintln!("skipping installed VPK check: set VIBE_CS2_INSTALL");
        return;
    };
    let store = Cs2AssetStore::open(installation).unwrap();
    for (map, count, effect, override_texture) in [
        (
            "de_inferno",
            12,
            "particles/environment/env_light_glow_01.vpcf",
            None,
        ),
        (
            "de_overpass",
            2,
            "particles/environment/glow01.vpcf",
            Some("materials/sprites/glow04.vtex"),
        ),
        ("de_train", 0, "", None),
    ] {
        let paths = store.map_scene_sources(map).unwrap();
        let archives = paths
            .packages
            .iter()
            .map(|path| VpkArchive::open(path).unwrap())
            .collect::<Vec<_>>();
        let packages = archives.iter().collect::<Vec<_>>();
        let mut source = Packages(&packages);
        let ambient = read(&mut source, map).unwrap();
        let parsed = ambient
            .emitters
            .iter()
            .filter_map(|emitter| {
                let (_, json) = emitter.texture.as_deref()?.split_once("#vpcf1=")?;
                Some((
                    emitter,
                    serde_json::from_str::<serde_json::Value>(json).unwrap(),
                ))
            })
            .collect::<Vec<_>>();
        let glows = parsed
            .iter()
            .filter(|(_, playback)| playback["glow"].is_object())
            .collect::<Vec<_>>();
        assert_eq!(glows.len(), count, "{map}");
        for (emitter, playback) in glows {
            assert!(emitter.start_active);
            assert_eq!(emitter.effect_name, effect);
            assert!(emitter.snapshot.is_none());
            assert_eq!(
                playback["glow"]["textureOverride"].as_str(),
                override_texture
            );
            let cp = &playback["controlPoints"];
            let expected = if map == "de_overpass" {
                assert_eq!(cp["16"]["value"], serde_json::json!([255.0, 0.0, 0.0]));
                assert!(
                    cp.get("12").is_none(),
                    "glow01 populates CP12 from the player"
                );
                [0.823_529_f32, 0.3, 1.0]
            } else if cp["16"]["value"] == serde_json::json!([255.0, 163.0, 87.0]) {
                [0.6, 0.5, 1.0]
            } else {
                [
                    0.5,
                    0.25,
                    if cp["16"]["value"] == serde_json::json!([255.0, 209.0, 131.0]) {
                        2.0
                    } else {
                        1.5
                    },
                ]
            };
            let cp17 = serde_json::from_value::<[f32; 3]>(cp["17"]["value"].clone()).unwrap();
            assert_eq!(cp17, expected, "{map}");
            let glow = &playback["glow"];
            let renderers = glow["renderers"].as_array().unwrap();
            assert_eq!(renderers.len(), 2);
            assert_eq!(renderers[0]["effectsBloom"], false);
            assert_eq!(renderers[1]["effectsBloom"], true);
            let (path, encoding, radius) = if let Some(path) = override_texture {
                assert_eq!(glow["rotationCurve"]["controlPoint"], 12);
                assert_eq!(glow["rotationCurve"]["knots"].as_array().unwrap().len(), 3);
                (path, Encoding::Bc1, [45.0, 48.0])
            } else {
                (
                    "materials/particle/base_sprite.vtex",
                    Encoding::Bc3,
                    [48.0; 2],
                )
            };
            assert_eq!(glow["radius"], serde_json::json!(radius));
            let sprite = &ambient.spritecards[path];
            assert_eq!(sprite.texture.encoding, encoding);
            let mip = &sprite.texture.mips[0];
            assert_eq!(
                mip.data.len(),
                (mip.width.div_ceil(4) * mip.height.div_ceil(4)) as usize
                    * if encoding == Encoding::Bc1 { 8 } else { 16 },
            );
            for renderer in renderers {
                assert_eq!(renderer["texture"], path);
                let radius_scale =
                    serde_json::from_value::<f32>(renderer["radiusScale"].clone()).unwrap();
                assert_eq!(radius_scale.to_bits(), expected[1].to_bits());
                assert_eq!(renderer["overbright"], serde_json::json!(expected[2] + 1.0));
            }
        }

        if map == "de_overpass" {
            let drop = &ambient.spritecards["materials/particle/water_drop.vtex"];
            assert_eq!(drop.total_frames(), 0);
            for (emitter, playback) in &parsed {
                if emitter.effect_name.contains("water_drip_area_01_") {
                    assert!(emitter.snapshot.is_none());
                    assert!(playback["snapshot"].is_null());
                    let layer = &playback["layers"][0];
                    assert_eq!(layer["gravity"], serde_json::json!([0.0, 0.0, -400.0]));
                    assert_eq!(layer["trail"]["yaw"], serde_json::json!([180.0, 180.0]));
                    assert_eq!(
                        layer["trail"]["varyingRate"],
                        serde_json::json!([-5.0, 3.0])
                    );
                    if emitter.effect_name.ends_with("smaller_area.vpcf") {
                        assert!(layer["trail"]["overbright"].is_null());
                    } else {
                        assert_eq!(layer["trail"]["overbright"], 2.0);
                    }
                }
            }
            assert!(parsed.iter().any(|(_, playback)| {
                playback["layers"].as_array().unwrap().iter().any(|layer| {
                    layer["trail"]["maxLength"] == 16.0
                        && serde_json::from_value::<[f32; 2]>(layer["trail"]["duration"].clone())
                            .ok()
                            == Some([0.1, 0.2])
                        && layer["trail"]["flipUvBasedOnPitchYaw"] == true
                        && layer["trail"]["featheringMode"]
                            == "PARTICLE_DEPTH_FEATHERING_ON_OPTIONAL"
                        && layer["trail"]["featheringMaxDist"] == 1.0
                })
            }));
        }
        if map == "de_train" {
            let smoke = &ambient.spritecards["materials/particle/smoke/static/static_smoke.vtex"];
            let trails = parsed
                .iter()
                .flat_map(|(_, p)| p["layers"].as_array().unwrap())
                .filter(|layer| layer["trail"].is_object())
                .collect::<Vec<_>>();
            assert!(
                trails
                    .iter()
                    .all(|layer| layer["texture"] != "materials/particle/warp1_normal.vtex")
            );
            assert!(
                trails
                    .iter()
                    .any(|layer| layer["trail"]["sequence"] == serde_json::json!([0, 4]))
            );
            assert!(trails.iter().any(|layer| {
                let trail = &layer["trail"];
                trail["effectsBloom"] == true
                    && trail["clampV"] == true
                    && trail["overbright"] == 2.0
                    && trail["bursts"].as_array().unwrap().len() == 3
                    && trail["scaleOffsetV"] == serde_json::json!([-1.0, 1.0])
            }));
            assert!(smoke.total_frames() > 1);
            for path in [
                "materials/particle/glow_square_01_edgeblur.vtex",
                "materials/effects/spark.vtex",
            ] {
                assert_eq!(ambient.spritecards[path].total_frames(), 0, "{path}");
            }
            assert!(parsed.iter().any(|(_, playback)| {
                playback["layers"].as_array().unwrap().iter().any(|layer| {
                    layer["trail"]["minLength"] == 30.0 && layer["trail"]["maxLength"] == 90.0
                })
            }));
        }
    }
}
