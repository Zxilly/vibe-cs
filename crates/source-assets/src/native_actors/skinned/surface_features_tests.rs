//! `F_SELF_ILLUM` / `F_DETAIL_TEXTURE` parsing against synthetic and installed materials.
#![allow(clippy::float_cmp, reason = "authored values round-trip exactly")]

use std::collections::BTreeMap;

use super::surface_features::{detail, self_illum};
use crate::{Kv3Value, native_actors::skins::SurfaceParams, resource::Resource, vpk::VpkArchive};

fn entry(name: &str, field: &str, value: Kv3Value) -> Kv3Value {
    Kv3Value::Object(BTreeMap::from([
        ("m_name".to_owned(), Kv3Value::String(name.to_owned())),
        (field.to_owned(), value),
    ]))
}

fn floats(values: &[f64]) -> Kv3Value {
    Kv3Value::Array(values.iter().copied().map(Kv3Value::Float).collect())
}

fn material(
    ints: &[(&str, i64)],
    scalars: &[(&str, f64)],
    vectors: &[(&str, &[f64])],
) -> SurfaceParams {
    let ints = ints
        .iter()
        .map(|(n, v)| entry(n, "m_nValue", Kv3Value::Integer(*v)));
    let scalars = scalars
        .iter()
        .map(|(n, v)| entry(n, "m_flValue", Kv3Value::Float(*v)));
    let vectors = vectors.iter().map(|(n, v)| entry(n, "m_value", floats(v)));
    let data = Kv3Value::Object(BTreeMap::from([
        ("m_intParams".to_owned(), Kv3Value::Array(ints.collect())),
        (
            "m_floatParams".to_owned(),
            Kv3Value::Array(scalars.collect()),
        ),
        (
            "m_vectorParams".to_owned(),
            Kv3Value::Array(vectors.collect()),
        ),
        ("m_textureParams".to_owned(), Kv3Value::Array(Vec::new())),
    ]));
    SurfaceParams::read(&data).unwrap()
}

#[test]
fn self_illum_reads_authored_stattrak_parameters() {
    // Values authored by weapons/models/shared/stattrak/materials/stattrak_module_display.vmat.
    let params = material(
        &[("F_SELF_ILLUM", 1)],
        &[
            ("g_flSelfIllumAlbedoFactor", 1.0),
            ("g_flSelfIllumBrightness", 1.2),
            ("g_flSelfIllumScale", 1.0),
        ],
        &[
            ("g_vSelfIllumTint", &[1.0, 1.0, 1.0, 0.0]),
            ("g_vSelfIllumScrollSpeed", &[0.3, 0.3, 0.0, 0.0]),
        ],
    );
    let illum = self_illum(&params).unwrap();
    assert_eq!(illum.mask, None);
    assert_eq!(illum.tint, [1.0; 3]);
    assert!((illum.brightness - 1.2).abs() < 1e-6);
    assert_eq!(illum.scale, 1.0);
    assert_eq!(illum.albedo_factor, 1.0);
    assert!((illum.scroll_speed[0] - 0.3).abs() < 1e-6);
}

#[test]
fn features_are_gated_on_their_combo_not_on_parameters() {
    // 81 weapon materials carry g_tDetail/g_fDetailBlendFactor with F_DETAIL_TEXTURE off.
    let params = material(
        &[("F_SELF_ILLUM", 0), ("F_DETAIL_TEXTURE", 0)],
        &[
            ("g_fDetailBlendFactor", 1.0),
            ("g_flSelfIllumBrightness", 10.0),
        ],
        &[("g_vDetailTexCoordScale", &[1.0, 1.0, 0.0, 0.0])],
    );
    assert_eq!(self_illum(&params), None);
    assert_eq!(detail(&params), None);
}

#[test]
fn detail_reads_authored_keychain_parameters() {
    // Values authored by weapons/keychains/drboom/materials/kc_db_8ball.vmat.
    let params = material(
        &[
            ("F_DETAIL_TEXTURE", 1),
            ("g_bMaskDetailTextureByTintMask", 1),
        ],
        &[
            ("g_fDetailBlendFactor", 1.0),
            ("g_flDetailTexCoordRotation", 0.0),
        ],
        &[
            ("g_vDetailTexCoordScale", &[2.0, 2.0, 0.0, 0.0]),
            ("g_vDetailTexCoordOffset", &[-0.676, -0.777, 0.0, 0.0]),
        ],
    );
    let detail = detail(&params).unwrap();
    assert_eq!(detail.mode, 1);
    assert_eq!(detail.texture, None);
    assert_eq!(detail.scale, [2.0, 2.0]);
    assert!((detail.offset[0] + 0.676).abs() < 1e-6);
    assert!(detail.mask_by_tint_mask);
}

fn installed(vpk: &VpkArchive, path: &str) -> SurfaceParams {
    let bytes = vpk.read(path).unwrap();
    let resource = Resource::parse(&bytes).unwrap();
    SurfaceParams::read(&crate::decode_kv3(resource.required(*b"DATA").unwrap().data).unwrap())
        .unwrap()
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn installed_weapon_materials_parse_self_illum_and_detail() {
    let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").unwrap());
    let vpk = VpkArchive::open(root.join("game/csgo/pak01_dir.vpk")).unwrap();
    let stattrak = installed(
        &vpk,
        "weapons/models/shared/stattrak/materials/stattrak_module_display.vmat_c",
    );
    let illum = self_illum(&stattrak).unwrap();
    assert!(
        (illum.brightness - 1.2).abs() < 1e-6 && illum.scale == 1.0 && illum.albedo_factor == 1.0
    );
    let glass = installed(
        &vpk,
        "weapons/models/grenade/molotov/materials/weapon_molotov_broken_glass.vmat_c",
    );
    let glint = self_illum(&glass).unwrap();
    assert!(glint.brightness == 10.0 && glint.albedo_factor == 0.0);
    assert_eq!(detail(&glass), None, "default g_tDetail with the combo off");
    let c4 = installed(&vpk, "weapons/models/c4/materials/weapon_c4.vmat_c");
    let led = self_illum(&c4).unwrap();
    assert!(
        led.brightness == 0.0 && led.scale == 0.0,
        "C4 authors a zero static emission"
    );
    let ball = installed(
        &vpk,
        "weapons/keychains/drboom/materials/kc_db_8ball.vmat_c",
    );
    let detail = detail(&ball).unwrap();
    assert_eq!(
        (detail.mode, detail.scale, detail.mask_by_tint_mask),
        (1, [2.0, 2.0], true)
    );
}
