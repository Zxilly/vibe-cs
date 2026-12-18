//! Synthetic lighting data built in code: no game bytes are involved.
use std::collections::HashMap;

use super::{
    super::{MapRenderReport, entities, model::Model, tests::with},
    *,
};
use crate::test_support::light_texture;

mod lightmap;
mod post_process;
mod post_volumes;

const ARRAY: u16 = 1 << 6;

/// Resources by name; `offline` names fail as a disk would.
#[derive(Default)]
pub(in super::super) struct Source {
    pub(in super::super) data: HashMap<String, Kv3Value>,
    pub(in super::super) files: HashMap<String, Vec<u8>>,
    offline: Option<&'static str>,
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
}

pub(in super::super) fn object<const N: usize>(fields: [(&str, Kv3Value); N]) -> Kv3Value {
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

pub(in super::super) fn text(value: &str) -> Kv3Value {
    Kv3Value::String(value.to_owned())
}

pub(in super::super) fn numbers<const N: usize>(values: [f32; N]) -> Kv3Value {
    Kv3Value::Array(
        values
            .into_iter()
            .map(|value| Kv3Value::Float(value.into()))
            .collect(),
    )
}

/// An entity of `class` with these key values.
pub(in super::super) fn entity(class: &str, values: &[(&str, Kv3Value)]) -> Entity {
    let mut members = values
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    members.insert("classname".to_owned(), text(class));
    Entity::new(&members)
}

fn number(value: f64) -> Kv3Value {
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
    load(source, world, &found, report)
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
            ("className", text("sky_camera")),
            ("light_probe_atlas_Y", Kv3Value::Integer(7)),
            ("origin", text("1.5 -2 3")),
            ("scale", text("16")),
            ("StartDisabled", Kv3Value::Bool(true)),
        ])),
    );
    source.data.insert(
        "maps/de_test/entities/b.vents".to_owned(),
        lump(object([
            ("classname", text("light_environment")),
            ("origin", numbers([4.0, 5.0, 6.0])),
            ("master", text("1")),
            ("brightness", text("-nan(ind)")),
        ])),
    );
    let world = object([(
        "m_entityLumps",
        Kv3Value::Array(vec![
            text("maps\\de_test\\entities\\a.vents"),
            text("maps/de_test/entities/b.vents"),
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
    let class = |name: &str| keyed(object([("classname", text(name))]));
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
            Kv3Value::Array(vec![text(unreadable), text("good.vents")]),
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
                ("angles", text("60 0 0")),
                ("color", text("255 255 255")),
                ("brightnessscale", text("1e38")),
                ("brightness", text("1e-38")),
                (key, text(value)),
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
        &[("origin", text("1e39 0 0")), ("scale", text("1e39"))],
    );
    assert_eq!(huge.vector::<3>("origin"), None);
    assert_eq!(huge.number("scale"), None);

    let stored = vpost(true);
    let params = stored.field("m_toneMapParams").expect("parameters");
    assert!(curve(params, 1.0).is_ok());
    for (key, value) in [
        ("m_flExposureBias", 200.0),
        ("m_flWhitePoint", 200.0),
        ("m_flShoulderStrength", 1e39),
    ] {
        assert!(
            curve(&with(params.clone(), key, number(value)), 1.0).is_err(),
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
                ("angles", numbers(angles)),
                ("color", numbers([255.0, 128.0, 0.0])),
                ("brightness", number(3.0)),
                ("brightnessscale", number(2.0)),
                ("bakedshadowindex", text(channel)),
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
    assert_close(&[found.shadow.min_roughness], &[0.04]);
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

fn vpost(has_tonemap: bool) -> Kv3Value {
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

/// The class names a map's entity lumps hold (child lumps included), each with
/// the key values of its entities; entities without `keyValues3Data` count as
/// `<legacy>`.
fn lump_classes(
    source: &mut impl AssetSource,
    lump: &str,
    out: &mut BTreeMap<String, Vec<BTreeMap<String, Kv3Value>>>,
) {
    let Ok(Some(data)) = source.data(&lump.replace(char::from(92), "/")) else {
        out.entry("<unreadable lump>".to_owned()).or_default();
        return;
    };
    for entity in data
        .get("m_entityKeyValues")
        .and_then(|v| v.array().ok())
        .unwrap_or_default()
    {
        let values = entity
            .get("keyValues3Data")
            .and_then(|data| data.get("values"));
        let Some(Ok(values)) = values.map(Kv3Value::object) else {
            out.entry("<legacy>".to_owned())
                .or_default()
                .push(BTreeMap::new());
            continue;
        };
        let class = values
            .get("classname")
            .and_then(|v| v.string().ok())
            .unwrap_or("?");
        out.entry(class.to_owned())
            .or_default()
            .push(values.clone());
    }
    for child in data
        .get("m_childLumps")
        .and_then(|v| v.array().ok())
        .unwrap_or_default()
    {
        if let Ok(child) = child.string() {
            lump_classes(source, child, out);
        }
    }
}

/// Survey of every installed `game/csgo/maps/*.vpk` (54 packages, 2026-12-10): no
/// `env_volumetric_fog_controller`, `env_volumetric_fog_volume`, or `fog_volume`
/// entity in any lump; the only fog classes are `env_cubemap_fog` (41 maps) and
/// `env_gradient_fog` (21 maps), so no volumetric fog is parsed.
#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn audits_volumetric_fog_entities_across_installed_maps() {
    use super::super::Packages;
    use crate::VpkArchive;
    let root =
        std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    let dir = root.join("game/csgo/maps");
    let mut maps = std::fs::read_dir(&dir)
        .expect("maps")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".vpk").map(str::to_owned))
        .collect::<Vec<_>>();
    maps.sort();
    let mut totals = BTreeMap::<String, usize>::new();
    for map in &maps {
        let vpk = VpkArchive::open(dir.join(format!("{map}.vpk"))).expect("package");
        let packages = [&vpk];
        let mut source = Packages(&packages);
        let Ok(Some(world)) = source.data(&format!("maps/{map}/world.vwrld")) else {
            println!("{map}: no world");
            continue;
        };
        let mut classes = BTreeMap::new();
        for lump in world
            .get("m_entityLumps")
            .and_then(|v| v.array().ok())
            .unwrap_or_default()
        {
            lump_classes(&mut source, lump.string().expect("lump name"), &mut classes);
        }
        let all = classes.values().map(Vec::len).sum::<usize>();
        let fog = classes
            .iter()
            .filter(|(class, _)| class.contains("fog") || class.starts_with('<'))
            .map(|(class, list)| format!("{class}={}", list.len()))
            .collect::<Vec<_>>();
        println!("{map}: {all} entities; {}", fog.join(" "));
        for (class, list) in &classes {
            *totals.entry(class.clone()).or_default() += list.len();
            if class.contains("volumetric") || class == "fog_volume" {
                for values in list {
                    println!("  {class}: {values:?}");
                }
            }
        }
    }
    let fog = totals
        .iter()
        .filter(|(class, _)| class.contains("fog") || class.starts_with('<'))
        .collect::<Vec<_>>();
    println!("{} maps; totals {fog:?}", maps.len());
}
