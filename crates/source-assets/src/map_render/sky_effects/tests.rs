use super::*;
use crate::{
    Cs2AssetStore, SkyPackage, VtexEncoding, decode_vtex_mask_chain, decode_vtex_mip_chain,
    map_render::{
        sky_map_name,
        tests::{floats, int, list, object, string},
    },
};

#[test]
fn effect_vertex_color_scales_linear_radiance_and_opacity() {
    let tint = [128, 255, 32, 200];
    assert_eq!(painted_tint(tint, [255; 4]), tint);
    assert_eq!(painted_tint(tint, [128, 128, 255, 64]), [93, 188, 32, 50]);
    assert_eq!(painted_tint(tint, [0; 4]), [0; 4]);
}

#[test]
fn separates_backdrop_gains_from_direction_and_tint() {
    let float = |name, value| {
        object([
            ("m_name", string(name)),
            ("m_flValue", Kv3Value::Float(value)),
        ])
    };
    let material = object([
        (
            "m_floatParams",
            list(vec![
                float("g_flBrightnessExposureBias", -1.0),
                float("g_flRenderOnlyExposureBias", 2.0),
                float("g_flRotation", 0.25),
                float("g_flHorizonOffset", -0.125),
            ]),
        ),
        (
            "m_vectorParams",
            list(vec![object([
                ("m_name", string("g_vTint")),
                ("m_value", floats([0.25, 0.5, 0.75, 1.0])),
            ])]),
        ),
    ]);
    let p = BackdropMaterial::read(&material).unwrap();
    assert_eq!(
        p,
        BackdropMaterial {
            brightness: 0.5,
            render_gain: 4.0,
            rotation: 0.25,
            horizon_offset: -0.125,
            tint: [0.25, 0.5, 0.75],
        }
    );
}

#[test]
fn reads_shader_defaults_and_independent_mask_slots() {
    let param = |name, key, value| object([("m_name", string(name)), (key, value)]);
    let material = object([
        (
            "m_intParams",
            list(vec![
                param("F_ADDITIVE_BLEND", "m_nValue", int(1)),
                param("g_bFogEnabled", "m_nValue", Kv3Value::Bool(false)),
                param("g_nTextureAddressModeU", "m_nValue", int(2)),
            ]),
        ),
        (
            "m_textureParams",
            list(vec![
                param("g_tColor", "m_pValue", string("sun.vtex")),
                param("g_tMask3", "m_pValue", string("noise.vtex")),
            ]),
        ),
        (
            "m_vectorParams",
            list(vec![
                param("g_vMask3Scale", "m_value", floats([5.0, 6.0, 9.0, 0.0])),
                param(
                    "g_vMask3PanSpeed",
                    "m_value",
                    floats([-0.01, 0.04, 0.0, 0.0]),
                ),
            ]),
        ),
    ]);
    let p = SkyEffectParams::read(&material).unwrap();
    assert_eq!(p.blend, SkyEffectBlend::Additive);
    assert_eq!(
        p.address,
        [SkyEffectAddress::Clamp, SkyEffectAddress::Repeat]
    );
    assert!(!p.fog_enabled);
    assert!(p.depth_test);
    assert!(p.depth_feather.is_none());
    assert_eq!(p.masks[0].texture, None);
    assert_eq!(p.masks[0].scale, [1.0, 1.0]);
    assert_eq!(p.masks[0].pan_speed, [0.0, 0.0]);
    assert_eq!(p.masks[1].texture, None);
    assert_eq!(p.masks[2].texture.as_deref(), Some("noise.vtex"));
    assert_eq!(p.masks[2].scale, [5.0, 6.0]);
    assert_eq!(p.masks[2].pan_speed, [-0.01, 0.04]);
    let json = serde_json::to_value(p).unwrap();
    assert_eq!(json["colorTexture"], "sun.vtex");
    assert_eq!(json["blend"], "additive");
    assert_eq!(
        json["fade"],
        serde_json::json!({"min": 0.0, "max": 1.0, "falloff": 1.0})
    );
    assert_eq!(json["colorTint"], serde_json::json!([1.0, 1.0, 1.0]));
}

fn installed(
    store: &Cs2AssetStore,
    map: &str,
    check: impl FnOnce(SkyEffectsBundle, &mut Packages<'_>),
) {
    let sources = store.map_scene_sources(map).expect("map scene sources");
    let archives = sources
        .packages
        .iter()
        .map(VpkArchive::open)
        .collect::<Result<Vec<_>>>()
        .unwrap();
    let map_packages = archives.iter().collect::<Vec<_>>();
    let name = sky_map_name(&map_packages, map)
        .unwrap()
        .expect("actual skybox_reference");
    let sky = match sources.sky.expect("installed prefab") {
        SkyPackage::Loose(path) => VpkArchive::open(path).unwrap(),
        SkyPackage::Nested { package, entry } => {
            archives[package].open_nested(&entry).unwrap().unwrap()
        }
    };
    let packages = std::iter::once(&sky)
        .chain(map_packages)
        .collect::<Vec<_>>();
    let effects = extract(&packages, &name).unwrap();
    println!(
        "{map} ({name}): {} layers, {} triangles",
        effects.layers.len(),
        effects
            .layers
            .iter()
            .map(|layer| layer.triangles.len())
            .sum::<usize>()
    );
    let mut assets = Packages(&packages);
    let mut textures = std::collections::BTreeSet::new();
    for layer in &effects.layers {
        println!(
            "  {}: {} triangles, {:?}, feather {:?}",
            layer.material,
            layer.triangles.len(),
            layer.params.blend,
            layer.params.depth_feather
        );
        let count = layer.positions.len();
        assert_eq!(layer.uvs.len(), count);
        assert_eq!(layer.normals.len(), count);
        assert_eq!(layer.tints.len(), count);
        assert!(
            layer
                .triangles
                .iter()
                .flatten()
                .all(|&index| (index as usize) < count)
        );
        let p = &layer.params;
        if textures.insert((&p.color_texture, true)) {
            let bytes = assets.compiled(&p.color_texture).unwrap().unwrap();
            assert!(
                !decode_vtex_mip_chain(&bytes, 2048).unwrap().mips.is_empty(),
                "{}",
                p.color_texture
            );
        }
        for path in p
            .masks
            .iter()
            .filter_map(|mask| mask.texture.as_ref())
            .chain(p.tint_mask.iter())
        {
            if textures.insert((path, false)) {
                let bytes = assets.compiled(path).unwrap().unwrap();
                assert!(
                    !decode_vtex_mask_chain(&bytes, 2048).unwrap().is_empty(),
                    "{path}"
                );
            }
        }
    }
    check(effects, &mut assets);
}

// World placement may partition one material into batches with different
// normal streams. Count authored triangles independent of this grouping.
fn material_triangles(effects: &SkyEffectsBundle) -> BTreeMap<&str, usize> {
    let mut counts = BTreeMap::new();
    for layer in &effects.layers {
        *counts.entry(layer.material.as_str()).or_default() += layer.triangles.len();
    }
    counts
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn extracts_installed_sky_effects() {
    let store = Cs2AssetStore::open(std::path::PathBuf::from(
        std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"),
    ))
    .unwrap();
    installed(&store, "de_mirage", |effects, assets| {
        let counts = material_triangles(&effects);
        assert_eq!(counts.len(), 4);
        let find = |name: &str| {
            effects
                .layers
                .iter()
                .find(|layer| layer.material == name)
                .unwrap()
        };
        let clouds = find("materials/effects/clouds_001.vmat");
        assert_eq!(counts[clouds.material.as_str()], 270);
        let cloud_tints = effects
            .layers
            .iter()
            .filter(|layer| layer.material == clouds.material)
            .flat_map(|layer| &layer.tints);
        assert!(cloud_tints.clone().any(|rgba| rgba[3] < 255));
        assert!(
            cloud_tints
                .clone()
                .any(|rgba| rgba[..3] != clouds.tints[0][..3])
        );
        let p = &clouds.params;
        assert_eq!(p.blend, SkyEffectBlend::Translucent);
        assert!(!p.fog_enabled);
        assert_eq!(p.color_boost, 1.5);
        assert_eq!(
            p.color_texture,
            "materials/effects/glows/sun_glow_003_trans_psd_716d1bb6.vtex"
        );
        let color =
            decode_vtex_mip_chain(&assets.compiled(&p.color_texture).unwrap().unwrap(), 2048)
                .unwrap();
        assert_eq!(color.encoding, VtexEncoding::Bc7);
        assert_eq!((color.mips[0].width, color.mips[0].height), (512, 512));
        for (mask, (path, size, pan, scale)) in p.masks.iter().zip([
            (
                "materials/effects/clouds_001_mask_psd_a537be2a.vtex",
                2048,
                [-0.002, 0.004],
                [5.0, 6.0],
            ),
            (
                "materials/effects/noise_fractal_001_mask_psd_88aff3b4.vtex",
                256,
                [0.0, 0.001],
                [1.0, 1.5],
            ),
            (
                "materials/effects/noise_fractal_001_mask_psd_88aff3b4.vtex",
                256,
                [-0.01, 0.01],
                [5.0, 5.0],
            ),
        ]) {
            assert_eq!(mask.texture.as_deref(), Some(path));
            assert_eq!(mask.pan_speed, pan);
            assert_eq!(mask.scale, scale);
            let levels =
                decode_vtex_mask_chain(&assets.compiled(path).unwrap().unwrap(), 2048).unwrap();
            assert_eq!((levels[0].width, levels[0].height), (size, size));
            assert_ne!(levels[0].data.iter().min(), levels[0].data.iter().max());
        }
        for name in ["sun_disc_glow_001", "sun_glow_001"] {
            let layer = find(&format!("materials/effects/glows/{name}.vmat"));
            assert_eq!(counts[layer.material.as_str()], 2);
            assert_eq!(layer.params.blend, SkyEffectBlend::Additive);
        }
        let dust = find("materials/effects/smoke/dust_002_skybox.vmat");
        assert_eq!(counts[dust.material.as_str()], 26);
        assert!(dust.params.depth_feather.is_some());
    });
    for (map, count, total, material, expected) in [
        ("de_anubis", 3, 450, "vertigo_clouds_001.vmat", 304),
        ("de_inferno", 2, 18, "cloud_001_b.vmat", 16),
        ("de_nuke", 4, 932, "nuke_clouds_003.vmat", 270),
        ("de_train", 2, 144, "train_clouds_001.vmat", 124),
        ("de_overpass", 1, 124, "nuke_clouds_001.vmat", 124),
        ("de_dust2", 3, 98, "dust_001_skybox.vmat", 36),
    ] {
        installed(&store, map, |effects, _| {
            let counts = material_triangles(&effects);
            assert_eq!(counts.len(), count, "{map}");
            assert_eq!(
                effects
                    .layers
                    .iter()
                    .map(|layer| layer.triangles.len())
                    .sum::<usize>(),
                total,
                "{map}"
            );
            assert!(
                counts
                    .iter()
                    .any(|(name, &triangles)| name.ends_with(material) && triangles == expected),
                "{map}: {material}"
            );
        });
    }
}
