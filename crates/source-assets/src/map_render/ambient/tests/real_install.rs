use std::collections::{BTreeMap, BTreeSet};

use super::super::{AssetSource, MapParticleKind, effect::load_effect, lump_entities, read, vpcf::string};
use crate::{
    Cs2AssetStore, NativeCableMaterial, SkyPackage, VpkArchive,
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
        let ambient = read(&mut source, map).unwrap();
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
                assert!(
                    playbacks
                        .iter()
                        .any(|p| p["layers"][0]["style"] == "ripple")
                );
                assert!(playbacks.iter().any(|p| p["layers"][0]["style"] == "spark"));
                assert!(rain.iter().all(|emitter| emitter.bounds
                    == Some([[-70.0; 3], [70.0; 3]])
                    && emitter.texture.as_deref().unwrap().starts_with(
                        "materials/particle/glow_square_01_edgeblur.vtex#vpcf1="
                    )));
            }
            "de_overpass" => {
                assert_eq!(effects(MapParticleKind::DustMotes).count(), 8);
                let counts: Vec<_> = playbacks
                    .iter()
                    .filter_map(|p| p["snapshot"].as_array().map(Vec::len))
                    .collect();
                assert_eq!(counts, [11, 11, 10, 7]);
                assert!(playbacks.iter().any(|p| {
                    p["masks"]["materials/particle/water_drop.vtex"]
                        .as_str()
                        .is_some_and(|mask| {
                            mask.len() == 4096
                                && mask.contains('0')
                                && mask.bytes().any(|value| value != b'0')
                        })
                }));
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
