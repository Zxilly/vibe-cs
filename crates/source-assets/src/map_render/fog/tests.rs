//! Fog entities built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{
    super::lighting::tests::{Source, entity, number},
    *,
};
use crate::{
    Kv3Value,
    map_scene::Encoding,
    test_support::{
        kv3::{floats, list, object, string},
        light_texture,
    },
};

fn gradient_entity(extra: &[(&str, Kv3Value)]) -> Entity {
    let mut values = vec![
        ("fogstart", number(100.0)),
        ("fogend", number(4000.0)),
        ("fogfalloffexponent", number(1.5)),
        ("fogstartheight", number(-200.0)),
        ("fogendheight", number(600.0)),
        ("fogverticalexponent", number(2.0)),
        ("fogstrength", number(2.0)),
        ("fogmaxopacity", number(0.4)),
        (
            "fogcolor",
            list([
                Kv3Value::Integer(255),
                Kv3Value::Integer(0),
                Kv3Value::Integer(188),
            ]),
        ),
    ];
    values.extend_from_slice(extra);
    entity("env_gradient_fog", &values)
}

#[test]
fn takes_the_last_gradient_fog_that_is_on() {
    let first = gradient_entity(&[("heightfog", Kv3Value::Bool(true))]);
    let off = gradient_entity(&[
        ("startdisabled", Kv3Value::Bool(true)),
        ("fogstart", number(7.0)),
    ]);
    let fog = gradient(&[first, off]).expect("a fog").expect("usable");
    assert_eq!(
        [fog.start, fog.end, fog.exponent, fog.opacity],
        [100.0, 4000.0, 1.5, 0.4]
    );
    assert_eq!(
        [fog.height_start, fog.height_end, fog.height_exponent],
        [-200.0, 600.0, 2.0]
    );
    // Linear, times the strength.
    assert_eq!(fog.color[0], 2.0);
    assert_eq!(fog.color[1], 0.0);
    assert!((fog.color[2] - 2.0 * srgb_to_linear(188.0 / 255.0)).abs() < 1e-6);

    // CS2 switches the height term off outright: it stays one.
    let flat = gradient_entity(&[("heightfog", Kv3Value::Bool(false))]);
    let fog = gradient(&[flat]).expect("a fog").expect("usable");
    assert_eq!(
        [fog.height_start, fog.height_end, fog.height_exponent],
        [0.0; 3]
    );
    assert!(gradient(&[]).is_none());
    // A fog that ends where it starts is reported.
    let broken = gradient_entity(&[("fogend", number(100.0))]);
    assert!(gradient(&[broken]).expect("a fog").is_err());
}

fn cube() -> Vec<u8> {
    light_texture(19, [4, 4, 1], 1 << 4, &[7; 96])
}

fn sky_material(texture: &str, bias: f32) -> Kv3Value {
    let named = |name: &str, key: &str, value: Kv3Value| {
        list([object([("m_name", string(name)), (key, value)])])
    };
    object([
        ("m_shaderName", string("sky.vfx")),
        (
            "m_textureParams",
            named("g_tSkyTexture", "m_pValue", string(texture)),
        ),
        (
            "m_floatParams",
            named(
                "g_flBrightnessExposureBias",
                "m_flValue",
                Kv3Value::Float(bias.into()),
            ),
        ),
    ])
}

fn source() -> Source {
    let mut source = Source {
        data: HashMap::new(),
        files: HashMap::new(),
        offline: None,
    };
    source
        .data
        .insert("sky.vmat".to_owned(), sky_material("sky/cube.vtex", 1.0));
    source
        .data
        .insert("fog.vmat".to_owned(), sky_material("sky/fog.vtex", -1.0));
    source.files.insert("sky/cube.vtex".to_owned(), cube());
    source.files.insert("sky/fog.vtex".to_owned(), cube());
    source
}

fn cubemap_entity(extra: &[(&str, Kv3Value)]) -> Entity {
    let mut values = vec![
        ("cubemapfogstartdistance", number(200.0)),
        ("cubemapfogenddistance", number(6000.0)),
        ("cubemapfogfalloffexponent", number(1.5)),
        ("cubemapfoglodbiase", number(0.5)),
        ("cubemapfogmaxopacity", number(0.75)),
        ("cubemapfogheightstart", number(-500.0)),
        ("cubemapfogheightend", number(5000.0)),
        ("cubemapfogheightexponent", number(1.0)),
        ("cubemapheightfog", Kv3Value::Bool(true)),
        ("angles", floats([0.0, 30.0, 0.0])),
    ];
    values.extend_from_slice(extra);
    entity("env_cubemap_fog", &values)
}

#[test]
fn colours_the_cubemap_fog_from_a_named_sky_with_its_turn_and_brightness() {
    let sky = entity(
        "env_sky",
        &[
            ("targetname", string("[PR#]sky")),
            ("skyname", string("sky.vmat")),
            ("brightnessscale", number(3.0)),
            ("angles", floats([0.0, 70.0, 0.0])),
        ],
    );
    let fog = cubemap_entity(&[
        ("cubemapfogsource", string("1")),
        ("cubemapfogskyentity", string("[PR#]sky")),
    ]);
    let mut render = MapRender::default();
    add_fog(&mut render, &mut source(), &[], &[fog, sky]).expect("fog");
    assert_eq!(render.report.fog_fallback, None);
    let fog = render.fog.cubemap.expect("a cubemap fog");
    assert_eq!(fog.cube.name, "sky/cube.vtex");
    assert_eq!(fog.cube.encoding, Encoding::Bc6h);
    // Twice by the material's exposure bias, three times by the sky.
    assert_eq!(fog.shape.brightness, 6.0);
    assert_eq!(fog.shape.yaw, 70.0);
    assert_eq!(
        [
            fog.shape.start,
            fog.shape.end,
            fog.shape.lod_bias,
            fog.shape.opacity
        ],
        [200.0, 6000.0, 0.5, 0.75]
    );
    assert_eq!(
        [
            fog.shape.height_start,
            fog.shape.height_end,
            fog.shape.height_exponent
        ],
        [-500.0, 5000.0, 1.0]
    );
}

#[test]
fn colours_the_cubemap_fog_from_a_material_and_keeps_the_last_one_on() {
    let material = cubemap_entity(&[
        ("cubemapfogsource", string("2")),
        ("cubemapfogskymaterial", string("fog.vmat")),
        ("cubemapheightfog", Kv3Value::Bool(false)),
    ]);
    let off = cubemap_entity(&[
        ("cubemapfogsource", string("2")),
        ("cubemapfogskymaterial", string("sky.vmat")),
        ("startdisabled", Kv3Value::Bool(true)),
    ]);
    let mut render = MapRender::default();
    add_fog(&mut render, &mut source(), &[], &[material, off]).expect("fog");
    let fog = render.fog.cubemap.expect("a cubemap fog");
    assert_eq!(
        (fog.cube.name.as_str(), fog.shape.brightness),
        ("sky/fog.vtex", 0.5)
    );
    // Its own turn; without height fog the height term stays one.
    assert_eq!(fog.shape.yaw, 30.0);
    assert_eq!(
        [
            fog.shape.height_start,
            fog.shape.height_end,
            fog.shape.height_exponent
        ],
        [0.0; 3]
    );

    // A sky entity that is not there leaves the map without cubemap fog.
    let missing = cubemap_entity(&[
        ("cubemapfogsource", string("1")),
        ("cubemapfogskyentity", string("nowhere")),
    ]);
    let mut render = MapRender::default();
    add_fog(&mut render, &mut source(), &[], &[missing]).expect("fog");
    assert!(render.fog.cubemap.is_none());

    // A cube that cannot be read is reported.
    let unreadable = cubemap_entity(&[
        ("cubemapfogsource", string("2")),
        ("cubemapfogskymaterial", string("absent.vmat")),
    ]);
    let mut render = MapRender::default();
    add_fog(&mut render, &mut source(), &[], &[unreadable]).expect("fog");
    assert!(render.fog.cubemap.is_none());
    assert!(
        render
            .report
            .fog_fallback
            .expect("reported")
            .contains("cubemap fog")
    );
}

#[test]
fn gives_the_skybox_its_own_gradient_fog() {
    let mut render = MapRender::default();
    let own = gradient_entity(&[("fogstart", number(10.0))]);
    add_fog(&mut render, &mut source(), &[own], &[gradient_entity(&[])]).expect("fog");
    assert_eq!(render.fog.gradient.expect("the map's").start, 100.0);
    assert_eq!(render.sky_gradient.expect("the skybox's").start, 10.0);
    // A skybox fog that starts disabled is not its own.
    let mut render = MapRender::default();
    let off = gradient_entity(&[("startdisabled", Kv3Value::Bool(true))]);
    add_fog(&mut render, &mut source(), &[off], &[]).expect("fog");
    assert!(render.sky_gradient.is_none() && render.fog.gradient.is_none());
}
