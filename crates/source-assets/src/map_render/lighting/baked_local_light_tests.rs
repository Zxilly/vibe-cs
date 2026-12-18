use super::*;
use crate::{Cs2AssetStore, VpkArchive, VtexBlockFormat, map_render::MapRenderReport};

fn light_with(kind: &str, fields: &[(&str, Kv3Value)]) -> Entity {
    let mut values = BTreeMap::from([
        ("classname".to_owned(), Kv3Value::String(kind.to_owned())),
        ("origin".to_owned(), Kv3Value::String("0 0 0".to_owned())),
        (
            "size_params".to_owned(),
            Kv3Value::String("4 8 0.5".to_owned()),
        ),
    ]);
    values.extend(
        fields
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone())),
    );
    Entity::new(&values)
}

#[test]
fn only_dynamic_and_stationary_lights_add_a_direct_term() {
    use Kv3Value::{Bool, Float, Integer, String as Text};
    let entities = [
        light_with("light_barn", &[("directlight", Integer(1))]),
        light_with(
            "light_barn",
            &[
                ("directlight", Integer(1)),
                ("bakedshadowindex", Integer(1)),
            ],
        ),
        light_with(
            "light_barn",
            &[
                ("directlight", Integer(2)),
                ("bakedshadowindex", Integer(1)),
                ("fademindist", Integer(-250)),
                ("fademaxdist", Integer(1250)),
                ("priority", Integer(-1)),
            ],
        ),
        light_with("light_barn", &[("bakedshadowindex", Float(1.25))]),
        light_with("light_barn", &[("bakedshadowindex", Integer(0))]),
        light_with(
            "light_barn",
            &[
                ("directlight", Integer(0)),
                ("bakedshadowindex", Integer(1)),
            ],
        ),
        light_with(
            "light_barn",
            &[("directlight", Integer(3)), ("enabled", Bool(false))],
        ),
        light_with("light_barn", &[("BakedShadowIndex", Text("2".to_owned()))]),
        light_with(
            "light_omni2",
            &[
                ("directlight", Integer(3)),
                ("bakedshadowindex", Integer(1)),
            ],
        ),
        light_with("light_rect", &[("directlight", Integer(3))]),
        light_with("light_spot", &[("bakelightindex", Integer(3))]),
    ];
    let extracted = baked_local_lights(&entities);
    assert_eq!(
        extracted
            .iter()
            .map(|light| (light.kind, light.baked_shadow_index))
            .collect::<Vec<_>>(),
        [
            (BakedLocalLightKind::Barn, None),
            (BakedLocalLightKind::Barn, Some(2)),
            (BakedLocalLightKind::Omni, Some(1)),
            (BakedLocalLightKind::Rect, None),
            (BakedLocalLightKind::Spot, Some(3)),
        ]
    );
    assert_eq!(extracted[0].distance_fade, Some([1000.0, 1250.0]));
    assert_eq!(extracted[0].priority, Some(-1));
}

#[test]
fn extracts_hdr_exposure_geometry_and_kelvin_mode() {
    use Kv3Value::{Float, Integer, String as Text};
    let entity = light_with(
        "light_barn",
        &[
            ("directlight", Integer(3)),
            ("brightness", Float(-1.0)),
            ("brightnessscale", Float(0.5)),
            ("brightness_lumens", Integer(1875)),
            ("color", Text("255 0 0".to_owned())),
            ("colormode", Integer(1)),
            ("colortemperature", Integer(25000)),
            ("angles", Text("0 90 0".to_owned())),
            ("shear", Text("3 -4".to_owned())),
        ],
    );
    let light = baked_local_light(&entity).unwrap();
    assert!((light.color[2] - 0.25).abs() < 1e-6);
    assert!(light.color[0] < light.color[1] && light.color[1] < light.color[2]);
    assert_eq!(light.lumens, Some(1875.0));
    assert_eq!(light.shape_size.width, 8.0);
    assert_eq!(light.shape_size.height, 16.0);
    assert_eq!(light.shape_size.inverse_near, 0.5);
    assert_eq!(light.shape_size.shear, [3.0, -4.0]);
    assert!((light.direction[1] - 1.0).abs() < 1e-6);
    assert!((light.right[0] + 1.0).abs() < 1e-6);
    assert_eq!(light.up, [0.0, 0.0, 1.0]);
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn installed_baked_local_lights_and_shadow_channels() {
    use VtexBlockFormat::{Bc4, Bc5, Bc7};
    use texture2ddecoder::{decode_bc4_block, decode_bc5_block, decode_bc7_block};

    type DecodeBlock = fn(&[u8], &mut [u32]);
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    for (map, format, expected_barn, expected_omni, expected_unshadowed_barn) in [
        ("de_train", Bc7, [16, 14, 4], [0; 3], 0),
        ("de_nuke", Bc7, [7, 4, 3], [0; 3], 1),
        ("de_overpass", Bc7, [6, 4, 2], [5, 3, 0], 0),
        ("de_inferno", Bc5, [5, 0, 0], [1, 0, 0], 0),
        ("de_ancient", Bc7, [5, 1, 0], [0; 3], 0),
        ("de_anubis", Bc5, [1, 0, 0], [0; 3], 0),
        ("de_mirage", Bc4, [0; 3], [0; 3], 0),
        ("de_dust2", Bc7, [1, 1, 0], [0; 3], 0),
    ] {
        let package = VpkArchive::open(store.map_package_path(map).unwrap()).unwrap();
        let mut source = super::super::Packages(&[&package]);
        let world = source
            .data(&format!("maps/{map}/world.vwrld"))
            .unwrap()
            .unwrap();
        let mut report = MapRenderReport::default();
        let entities = super::super::entities::read(&mut source, &world, &mut report).unwrap();
        let lights = baked_local_lights(&entities);
        let mut barn = [0; 3];
        let mut omni = [0; 3];
        let mut unshadowed_barn = 0;
        for light in &lights {
            match light.baked_shadow_index {
                Some(index) => {
                    let slot = usize::from(index - 1);
                    match light.kind {
                        BakedLocalLightKind::Barn => barn[slot] += 1,
                        BakedLocalLightKind::Omni => omni[slot] += 1,
                        other => panic!("{map}: unexpected {other:?}"),
                    }
                }
                None => match light.kind {
                    BakedLocalLightKind::Barn => unshadowed_barn += 1,
                    other => panic!("{map}: unexpected unshadowed {other:?}"),
                },
            }
            assert!(light.illumination.is_some(), "{map}: missing baked bounds");
        }
        assert_eq!(
            (barn, omni, unshadowed_barn),
            (expected_barn, expected_omni, expected_unshadowed_barn),
            "{map}"
        );
        assert_eq!(probe_sun_channel(&entities), Some(0), "{map}");

        let atlas = read_direct_shadow_atlas(
            source
                .lightmap(
                    &format!("maps/{map}/lightmaps/direct_light_shadows.vtex"),
                    MAX_LIGHTMAP_EDGE,
                )
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(atlas.format, format, "{map}");
        assert_eq!(
            (atlas.width, atlas.height, atlas.depth),
            (8192, 8192, 1),
            "{map}"
        );
        let (channels, stride, decode): (_, _, DecodeBlock) = match format {
            Bc4 => (1, 8, decode_bc4_block),
            Bc5 => (2, 16, decode_bc5_block),
            Bc7 => (4, 16, decode_bc7_block),
            VtexBlockFormat::Bc6h => unreachable!(),
        };
        let mut texels = [0; 16];
        let mut ranges = [(u8::MAX, 0); 4];
        for block in atlas.data.chunks_exact(stride) {
            decode(block, &mut texels);
            for pixel in texels {
                let [b, g, r, a] = pixel.to_le_bytes();
                for ((min, max), value) in ranges[..channels].iter_mut().zip([r, g, b, a]) {
                    *min = (*min).min(value);
                    *max = (*max).max(value);
                }
            }
        }
        for slot in 1..4 {
            if barn[slot - 1] + omni[slot - 1] > 0 {
                assert!(
                    slot < channels && ranges[slot].0 < ranges[slot].1,
                    "{map} slot {slot}"
                );
            }
        }
        if map == "de_train" {
            assert!(ranges[0].0 > 230, "{ranges:?}");
        }
        eprintln!(
            "{map}: {} local lights, G/B/A barn {barn:?}, omni {omni:?}, {format:?} {:?}",
            lights.len(),
            &ranges[..channels]
        );
    }
}

#[test]
fn parses_castshadows_and_shadowmapsize_in_text_and_integer_forms() {
    use Kv3Value::{Integer, String as Text};
    // Shipped lumps store both keys as text in some maps and as integers in others.
    let cases = [
        (Integer(0), Integer(-1), false, None),
        (Integer(1), Integer(1536), true, Some(1536)),
        (Integer(2), Integer(1024), false, Some(1024)),
        (Text("1".to_owned()), Text("-1".to_owned()), true, None),
        (
            Text("2".to_owned()),
            Text("2560".to_owned()),
            false,
            Some(2560),
        ),
    ];
    for (cast, size, dynamic, expected_size) in cases {
        let entity = light_with(
            "light_barn",
            &[
                ("directlight", Integer(3)),
                ("bakedshadowindex", Integer(1)),
                ("castshadows", cast),
                ("shadowmapsize", size),
            ],
        );
        let light = baked_local_light(&entity).unwrap();
        assert_eq!(
            (light.dynamic_shadows, light.shadow_map_size),
            (dynamic, expected_size)
        );
    }
    let absent =
        baked_local_light(&light_with("light_omni2", &[("directlight", Integer(2))])).unwrap();
    assert_eq!(
        (absent.dynamic_shadows, absent.shadow_map_size),
        (false, None)
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn installed_local_light_dynamic_shadow_flags() {
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    // (map, castshadows == 1 lights, castshadows == 2 stationary lights, authored shadowmapsize set)
    for (map, dynamic, baked_only, sizes) in [
        ("de_train", 33, 1, &[1024, 1536, 2048, 2560][..]),
        ("de_nuke", 15, 0, &[1024, 1536][..]),
        ("de_overpass", 5, 15, &[1024][..]),
        ("de_inferno", 6, 0, &[][..]),
        ("de_ancient", 6, 0, &[][..]),
        ("de_dust2", 2, 0, &[1024][..]),
        ("de_anubis", 1, 0, &[1024][..]),
        ("de_mirage", 0, 0, &[][..]),
    ] {
        let package = VpkArchive::open(store.map_package_path(map).unwrap()).unwrap();
        let mut source = super::super::Packages(&[&package]);
        let world = source
            .data(&format!("maps/{map}/world.vwrld"))
            .unwrap()
            .unwrap();
        let mut report = MapRenderReport::default();
        let entities = super::super::entities::read(&mut source, &world, &mut report).unwrap();
        let lights = baked_local_lights(&entities);
        let casters = lights.iter().filter(|light| light.dynamic_shadows).count();
        let mut authored: Vec<u32> = lights
            .iter()
            .filter_map(|light| light.shadow_map_size)
            .collect();
        authored.sort_unstable();
        authored.dedup();
        assert_eq!(
            (casters, lights.len() - casters, authored.as_slice()),
            (dynamic, baked_only, sizes),
            "{map}"
        );
    }
}
