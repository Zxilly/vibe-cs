use super::*;
use crate::{Cs2AssetStore, Resource, VpkArchive, decode_kv3};

#[test]
fn material_effects_default_to_absent() {
    let effects: MapMaterialEffects<String> = serde_json::from_str("{}").unwrap();
    assert_eq!(effects, MapMaterialEffects::default());
    let entry = |name: &str, field: &str, value| {
        Kv3Value::Array(vec![Kv3Value::Object(
            [
                (String::from("m_name"), Kv3Value::String(name.into())),
                (field.into(), value),
            ]
            .into(),
        )])
    };
    let read = |enabled, shader| {
        let data = Kv3Value::Object(
            [
                (
                    "m_intParams".into(),
                    entry("F_SELF_ILLUM", "m_nValue", Kv3Value::Integer(enabled)),
                ),
                (
                    "m_textureParams".into(),
                    entry(
                        "g_tSelfIllumMask",
                        "m_pValue",
                        Kv3Value::String("mask.vtex".into()),
                    ),
                ),
            ]
            .into(),
        );
        MapMaterialEffects::read(&data, shader).unwrap().self_illum
    };
    assert!(read(0, "csgo_complex").is_none());
    assert!(read(1, "tools_nodraw").is_none());
    assert!(read(1, "csgo_static_overlay").is_some());
    let illumination = read(1, "csgo_vertexlitgeneric").unwrap();
    assert_eq!(illumination.mask_texture.as_deref(), Some("mask.vtex"));
    assert_eq!(illumination.tint, [1.0; 3]);
    assert_eq!(illumination.albedo_factor, 1.0);
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn extracts_material_effects_from_installed_vpk() {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let store = Cs2AssetStore::open(root).unwrap();
    let game = store.package().unwrap();
    let mirage = VpkArchive::open(store.map_package_path("de_mirage").unwrap()).unwrap();
    let anubis = VpkArchive::open(store.map_package_path("de_anubis").unwrap()).unwrap();
    let read = |path: &str, packages: &[&VpkArchive]| {
        let name = path.strip_suffix("_c").unwrap();
        let bytes = crate::read_compiled_resource(packages, name).unwrap();
        let data = decode_kv3(
            Resource::parse(&bytes)
                .unwrap()
                .required(*b"DATA")
                .unwrap()
                .data,
        )
        .unwrap();
        let shader = data.field("m_shaderName").unwrap().string().unwrap();
        MapMaterialEffects::read(&data, shader.trim_end_matches(".vfx")).unwrap()
    };
    let has_texture = |path: &Option<String>, packages: &[&VpkArchive]| {
        let compiled = format!("{}_c", path.as_ref().expect("VMAT texture path"));
        assert!(
            packages
                .iter()
                .any(|package| package.entry(&compiled).unwrap().is_some()),
            "{compiled}"
        );
    };
    for path in [
        "materials/models/props_lighting/light_shop.vmat_c",
        "materials/models/props_interiors/tvebstest.vmat_c",
    ] {
        let effects = read(path, &[&mirage, &game]).self_illum.unwrap();
        has_texture(&effects.mask_texture, &[&mirage, &game]);
        assert!(effects.scale > 0.0);
        println!("{path}: {effects:?}");
    }
    let tarp_path = "materials/models/props/de_mirage/bomb_site_tarp/bomb_site_tarp.vmat_c";
    let tarp_effects = read(tarp_path, &[&mirage, &game]);
    let tarp = tarp_effects.transmissive.unwrap();
    assert!(tarp.use_albedo);
    has_texture(&tarp.texture, &[&mirage, &game]);
    println!("{tarp_path}: {tarp:?}");

    let cloth_path = "materials/models/props/de_mirage/hanging_cloth_a/hanging_cloth_a.vmat_c";
    let cloth = read(cloth_path, &[&mirage, &game]).transmissive.unwrap();
    assert!(cloth.use_albedo || cloth.texture.is_some());
    println!("{cloth_path}: {cloth:?}");

    let palm_path = "materials/anubis/models/foliage/palm_frond.vmat_c";
    let palm_effects = read(palm_path, &[&anubis, &game]);
    let palm = palm_effects.foliage.unwrap();
    let palm_transmissive = palm_effects.transmissive.unwrap();
    assert!(!palm_transmissive.use_albedo);
    assert!(matches!(
        palm.wind,
        Some(crate::material::FoliageWind::Sway { .. })
    ));
    has_texture(&palm.noise_map, &[&anubis, &game]);
    has_texture(&palm_transmissive.texture, &[&anubis, &game]);
    println!("{palm_path}: {palm:?}");

    let path = "materials/anubis/anubis_water_canal.vmat_c";
    let water = read(path, &[&anubis, &game]).water_foam_caustics.unwrap();
    assert!(water.caustics_enabled);
    assert_eq!(water.caustics_strength, 7.0);
    assert!(water.foam_scale > 0.0 && water.foam_depth > 0.0);
    has_texture(&water.foam_texture, &[&anubis, &game]);
    has_texture(&water.debris_normal_texture, &[&anubis, &game]);
    println!("{path}: {water:?}");
}

#[test]
fn generic_response_reads_compiled_specular_flags_and_vertexlit_ao_scale() {
    let lane = |name: &str, field: &str, value| {
        Kv3Value::Object(
            [
                (String::from("m_name"), Kv3Value::String(name.into())),
                (field.into(), value),
            ]
            .into(),
        )
    };
    let read = |shader: &str| {
        let data = Kv3Value::Object(
            [
                (
                    "m_shaderName".into(),
                    Kv3Value::String(format!("{shader}.vfx")),
                ),
                (
                    "m_textureParams".into(),
                    Kv3Value::Array(vec![lane(
                        "g_tColor",
                        "m_pValue",
                        Kv3Value::String("materials/fixture.vtex".into()),
                    )]),
                ),
                (
                    "m_intParams".into(),
                    Kv3Value::Array(vec![lane(
                        "F_SPECULAR_INDIRECT",
                        "m_nValue",
                        Kv3Value::Integer(1),
                    )]),
                ),
                (
                    "m_floatParams".into(),
                    Kv3Value::Array(vec![lane(
                        "g_flAmbientOcclusionScale",
                        "m_flValue",
                        Kv3Value::Float(0.5),
                    )]),
                ),
            ]
            .into(),
        );
        let crate::material::ResolvedMaterial::Surface(surface) =
            crate::material::resolve("materials/fixture.vmat", Some(&data)).unwrap()
        else {
            panic!("expected a surface");
        };
        response(&data, &surface)
    };
    let vertexlit = read("csgo_vertexlitgeneric");
    assert_eq!(vertexlit.specular, [false, true]);
    assert!((vertexlit.ambient_occlusion_scale - 0.5).abs() < f32::EPSILON);
    assert!(
        read("csgo_lightmappedgeneric")
            .ambient_occlusion_scale
            .abs()
            < f32::EPSILON
    );
}
