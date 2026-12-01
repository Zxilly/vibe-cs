//! Skins of installed paint kits, baked and measured.
//!
//! `VIBE_CS2_INSTALL=<install root> VIBE_SKIN_OUT=<directory> cargo test
//! --release -p vibe-cs-source-assets player_assets::skins::real_install --
//! --ignored --nocapture --test-threads 1`
//!
//! `bakes_the_kits_seen_in_the_demos` writes `<weapon>_<kit>_<wear>.png`
//! (colour in RGB, metalness in alpha) and `bakes.json`, which names the model,
//! body mesh and game icon of each bake for a renderer to compare them.
//! `bakes_every_weapon_kit` bakes each weapon kit once on a weapon it has an
//! icon for and tabulates the outcomes by the style the kit resolves to.
use std::{collections::BTreeMap, path::PathBuf, sync::Mutex, time::Instant};

use serde_json::json;

use super::*;
use crate::Cs2AssetStore;
use crate::cosmetics::{
    ITEMS_GAME_PATH, KvValue, decode_catalog_text, parse_key_values, resolve_field,
};
use crate::vtex::read_vtex_level;

fn install() -> Cs2AssetStore {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    Cs2AssetStore::open(PathBuf::from(root)).expect("installation")
}

/// `items_game`, the root of the parsed schema.
fn items_game(package: &VpkArchive) -> KvValue {
    let text = decode_catalog_text(&package.read(ITEMS_GAME_PATH).expect("items_game"))
        .expect("items_game text");
    let schema = parse_key_values(&text).expect("items_game");
    schema
        .child("items_game")
        .cloned()
        .expect("items_game root")
}

/// An `items_game` paint kit, owned.
#[derive(Debug, Clone)]
struct Kit {
    id: u32,
    name: String,
    composite: Option<String>,
    min: f32,
    max: f32,
    legacy: bool,
}

impl Kit {
    fn read(id: u32, node: &KvValue) -> Option<Self> {
        let text = |key: &str| node.child(key).and_then(KvValue::text);
        // The schema's defaults when a kit names no range.
        let float = |key: &str, default: f32| {
            text(key)
                .and_then(|value| value.parse().ok())
                .unwrap_or(default)
        };
        Some(Self {
            id,
            name: text("name")?.to_owned(),
            composite: text("composite_material_path").map(str::to_owned),
            min: float("wear_remap_min", 0.06),
            max: float("wear_remap_max", 0.8),
            legacy: text("use_legacy_model") == Some("1"),
        })
    }

    fn paint_kit(&self) -> PaintKit<'_> {
        PaintKit {
            name: &self.name,
            composite_material_path: self.composite.as_deref(),
            wear_remap_min: self.min,
            wear_remap_max: self.max,
        }
    }
}

fn kits(root: &KvValue) -> BTreeMap<u32, Kit> {
    root.child("paint_kits")
        .and_then(KvValue::object)
        .expect("paint_kits")
        .iter()
        .filter_map(|(id, node)| Kit::read(id.parse().ok()?, node))
        .filter(|kit| kit.name != "default" && kit.name != "workshop_default")
        .map(|kit| (kit.id, kit))
        .collect()
}

/// A source that reads each file of the package once.
struct Memory<'a> {
    package: Package<'a>,
    files: Mutex<BTreeMap<String, Option<Vec<u8>>>>,
}

impl Memory<'_> {
    fn bytes(&self, name: &str) -> Result<Option<Vec<u8>>> {
        if let Some(bytes) = self.files.lock().expect("files").get(name) {
            return Ok(bytes.clone());
        }
        let bytes = self.package.compiled(name)?;
        self.files
            .lock()
            .expect("files")
            .insert(name.to_owned(), bytes.clone());
        Ok(bytes)
    }
}

impl Source for Memory<'_> {
    fn data(&self, name: &str) -> Result<Option<Kv3Value>> {
        self.bytes(name)?
            .map(|bytes| decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data))
            .transpose()
    }

    fn texture(&self, name: &str, min_edge: u32) -> Result<Image> {
        let bytes = self
            .bytes(name)?
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))?;
        Image::from_level(read_vtex_level(&bytes, min_edge)?)
    }
}

fn write_png(path: &std::path::Path, edge: u32, rgba: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("png file"));
    let mut encoder = png::Encoder::new(file, edge, edge);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .expect("png header")
        .write_image_data(rgba)
        .expect("png data");
}

/// Weapons of the kits seen in the IEM Cologne demos: item definition, model,
/// and the body materials of its `body_legacy` and `body_hd` meshes (knives
/// have one body).
const WEAPONS: &[(&str, u16, &str, &str, Option<&str>)] = &[
    (
        "ak47",
        7,
        "weapons/models/ak47/weapon_rif_ak47.vmdl",
        "materials/models/weapons/v_models/rif_ak47/ak47.vmat",
        Some("weapons/models/ak47/materials/weapon_rif_ak47.vmat"),
    ),
    (
        "m4a1",
        16,
        "weapons/models/m4a4/weapon_rif_m4a4.vmdl",
        "materials/models/weapons/v_models/rif_m4a1/rif_m4a1.vmat",
        Some("weapons/models/m4a4/materials/weapon_rif_m4a4.vmat"),
    ),
    (
        "m4a1_silencer",
        60,
        "weapons/models/m4a1_silencer/weapon_rif_m4a1_silencer.vmdl",
        "materials/models/weapons/v_models/rif_m4a1_s/rif_m4a1_s.vmat",
        Some("weapons/models/m4a1_silencer/materials/weapon_rif_m4a1_silencer.vmat"),
    ),
    (
        "awp",
        9,
        "weapons/models/awp/weapon_snip_awp.vmdl",
        "materials/models/weapons/v_models/snip_awp/awp.vmat",
        Some("weapons/models/awp/materials/weapon_snip_awp.vmat"),
    ),
    (
        "glock",
        4,
        "weapons/models/glock18/weapon_pist_glock18.vmdl",
        "materials/models/weapons/v_models/pist_glock18/pist_glock18.vmat",
        Some("weapons/models/glock18/materials/weapon_pist_glock.vmat"),
    ),
    (
        "usp_silencer",
        61,
        "weapons/models/usp_silencer/weapon_pist_usp_silencer.vmdl",
        "materials/models/weapons/v_models/pist_223/pist_223.vmat",
        Some("weapons/models/usp_silencer/materials/weapon_pist_usp_silencer.vmat"),
    ),
    (
        "deagle",
        1,
        "weapons/models/deagle/weapon_pist_deagle.vmdl",
        "materials/models/weapons/v_models/pist_deagle/pist_deagle.vmat",
        Some("weapons/models/deagle/materials/weapon_pist_deagle.vmat"),
    ),
    (
        "aug",
        8,
        "weapons/models/aug/weapon_rif_aug.vmdl",
        "materials/models/weapons/v_models/rif_aug/rif_aug.vmat",
        Some("weapons/models/aug/materials/weapon_rif_aug.vmat"),
    ),
    (
        "knife_karambit",
        507,
        "weapons/models/knife/knife_karambit/weapon_knife_karambit.vmdl",
        "weapons/models/knife/knife_karambit/materials/weapon_knife_karambit.vmat",
        None,
    ),
    (
        "knife_butterfly",
        515,
        "weapons/models/knife/knife_butterfly/weapon_knife_butterfly.vmdl",
        "weapons/models/knife/knife_butterfly/materials/weapon_knife_butterfly.vmat",
        None,
    ),
];

/// `(weapon, kit)` pairs seen in the demos, then kits that check a style or
/// rule the demos do not show: the Karambit Fade, patina, case hardening,
/// an anodized AUG, hydrographic finishes, and custom paints that keep the wood.
const DEMO_KITS: &[(&str, u32)] = &[
    ("ak47", 724),
    ("ak47", 180),
    ("ak47", 1171),
    ("m4a1", 309),
    ("m4a1", 167),
    ("m4a1_silencer", 681),
    ("awp", 344),
    ("awp", 756),
    ("glock", 38),
    ("glock", 957),
    ("usp_silencer", 1217),
    ("deagle", 37),
    ("knife_karambit", 415),
    ("knife_karambit", 59),
    ("knife_butterfly", 568),
    ("knife_karambit", 38),
    ("knife_karambit", 1481),
    ("aug", 33),
    ("deagle", 1054),
    ("ak47", 14),
    ("ak47", 795),
    ("m4a1", 16),
    ("awp", 251),
    ("ak47", 316),
    ("ak47", 1018),
    ("ak47", 836),
    ("ak47", 340),
    ("ak47", 341),
    ("ak47", 941),
];

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and VIBE_SKIN_OUT"]
fn bakes_the_kits_seen_in_the_demos() {
    let store = install();
    let package = store.package().expect("package");
    let out = PathBuf::from(std::env::var_os("VIBE_SKIN_OUT").expect("VIBE_SKIN_OUT"));
    std::fs::create_dir_all(&out).expect("output directory");
    let root = items_game(&package);
    let kits = kits(&root);
    let catalog = store.cosmetic_catalog().expect("catalog");
    let edge = 256;
    let mut rows = Vec::new();
    let selected = std::env::var("VIBE_SKIN_KITS").ok().map(|ids| {
        ids.split(',')
            .map(|id| id.parse::<u32>().expect("paint kit id"))
            .collect::<Vec<_>>()
    });
    for &(weapon, kit_id) in DEMO_KITS {
        if selected.as_ref().is_some_and(|ids| !ids.contains(&kit_id)) {
            continue;
        }
        let &(_, item, model, legacy, hd) = WEAPONS
            .iter()
            .find(|entry| entry.0 == weapon)
            .expect("weapon");
        let kit = &kits[&kit_id];
        let (material, mesh) = match hd {
            Some(hd) if !kit.legacy => (hd, "body_hd"),
            _ => (legacy, "body_legacy"),
        };
        let icon = catalog.image_path(item, kit_id).map(str::to_owned);
        for (label, wear) in [("light", kit.min), ("heavy", kit.max)] {
            // Once to warm the file cache, then the best of five through the
            // held package.
            let baked =
                bake_paint(&package, material, &kit.paint_kit(), 0, wear, edge).expect("bake");
            assert!(
                baked.is_some(),
                "{weapon} {kit_id} did not produce a finish"
            );
            let total = (0..5)
                .map(|_| {
                    let start = Instant::now();
                    bake_paint(&package, material, &kit.paint_kit(), 0, wear, edge).expect("bake");
                    start.elapsed()
                })
                .min()
                .unwrap_or_default();
            // The same with every file already in memory: what the bake costs
            // apart from reading the package.
            let memory = Memory {
                package: Package(&package),
                files: Mutex::default(),
            };
            bake(&memory, material, &kit.paint_kit(), 0, wear, edge).expect("bake");
            let in_memory = (0..5)
                .map(|_| {
                    let start = Instant::now();
                    bake(&memory, material, &kit.paint_kit(), 0, wear, edge).expect("bake");
                    start.elapsed()
                })
                .min()
                .unwrap_or_default();
            let params = colour_params(&memory, material, &kit.paint_kit(), 0)
                .expect("params")
                .unwrap_or_default();
            let style = params
                .get("F_PAINT_STYLE")
                .and_then(recipe::Value::numbers)
                .map_or(0.0, |values| values[0]);
            let stages = format!(
                " ({:.1} ms with the files in memory)",
                in_memory.as_secs_f64() * 1000.0
            );
            let png = baked.as_ref().map(|baked| {
                let name = format!("{weapon}_{kit_id}_{label}.png");
                write_png(&out.join(&name), baked.edge, &baked.mips[0]);
                assert_eq!(baked.mips.len(), 9);
                assert_eq!(baked.mips.last().map(Vec::len), Some(4));
                name
            });
            println!(
                "{weapon} {kit_id} {} legacy={} style={style} wear={wear:.2}: {} in {:.1} ms{stages}",
                kit.name,
                kit.legacy,
                if png.is_some() { "baked" } else { "None" },
                total.as_secs_f64() * 1000.0,
            );
            rows.push(json!({
                "weapon": weapon, "kit": kit_id, "name": kit.name, "wear_label": label,
                "wear": wear, "style": style, "model": model, "mesh": mesh,
                "material": material, "png": png, "icon": icon,
                "ms": total.as_secs_f64() * 1000.0,
            }));
        }
    }
    std::fs::write(
        out.join("bakes.json"),
        serde_json::to_string_pretty(&rows).expect("json"),
    )
    .expect("bakes.json");
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn bakes_every_weapon_kit() {
    let store = install();
    let package = store.package().expect("package");
    let root = items_game(&package);
    let kits = kits(&root);
    let catalog = store.cosmetic_catalog().expect("catalog");
    let items = root
        .child("items")
        .and_then(KvValue::object)
        .expect("items");
    let prefabs = root
        .child("prefabs")
        .and_then(KvValue::object)
        .expect("prefabs");

    // Weapon body materials by model, from the materials that name the model
    // they preview.
    let mut bodies = BTreeMap::<String, Vec<String>>::new();
    let source = Package(&package);
    for entry in package.entries() {
        let path = entry.path();
        let Some(material) = path.strip_suffix("_c").filter(|path| {
            std::path::Path::new(path)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("vmat"))
        }) else {
            continue;
        };
        if !(path.starts_with("weapons/models/") || path.starts_with("materials/models/weapons/")) {
            continue;
        }
        let Some(data) = source.data(material).expect("material") else {
            continue;
        };
        if string_attribute(&data, "composite_inputs")
            .expect("attribute")
            .is_none()
        {
            continue;
        }
        if let Some(model) = string_attribute(&data, "PreviewModel").expect("attribute") {
            bodies
                .entry(model.to_owned())
                .or_default()
                .push(material.to_owned());
        }
    }

    println!(
        "{} models with composite bodies, e.g. {:?}",
        bodies.len(),
        bodies.iter().next()
    );
    let mut table = BTreeMap::<String, [usize; 4]>::new();
    let mut errors = Vec::new();
    let mut bare = Vec::new();
    let mut unpaired = 0;
    let start = Instant::now();
    for kit in kits.values() {
        let Some(paint) = catalog.paint_kit(kit.id) else {
            unpaired += 1;
            continue;
        };
        // The first weapon with an icon of this kit whose model has a body.
        let body = paint.image_paths.keys().find_map(|item| {
            let node = items.get(&item.to_string())?;
            let model = resolve_field(node, prefabs, "model_player", 0)?;
            let materials = bodies.get(&model)?;
            let legacy = materials
                .iter()
                .find(|material| material.starts_with("materials/models/weapons/v_models/"));
            let hd = materials
                .iter()
                .find(|material| !material.starts_with("materials/models/weapons/v_models/"));
            if kit.legacy {
                legacy.or(hd)
            } else {
                hd.or(legacy)
            }
            .cloned()
        });
        let Some(body) = body else {
            unpaired += 1;
            continue;
        };
        let style = match colour_params(&source, &body, &kit.paint_kit(), 0) {
            Ok(Some(params)) => {
                let value = |name: &str| {
                    params
                        .get(name)
                        .and_then(recipe::Value::numbers)
                        .map_or(0.0, |values| values[0])
                };
                let mut label = format!("{}", value("F_PAINT_STYLE"));
                if value("F_CASE_HARDENING") != 0.0 {
                    label.push_str(" case hardening");
                }
                if value("F_SPRAYPAINT_HALFTONE") != 0.0 {
                    label.push_str(" halftone");
                }
                label
            }
            Ok(None) => "no weapon paint".to_owned(),
            Err(_) => "unreadable".to_owned(),
        };
        let column = match bake(&source, &body, &kit.paint_kit(), 0, kit.min, 64) {
            // A bake that left the body as it was paints nothing visible.
            Ok(Some(baked)) if unpainted(&source, &body, &kit.paint_kit(), &baked) => {
                bare.push(format!("{} {} on {body}", kit.id, kit.name));
                3
            }
            Ok(Some(_)) => 0,
            Ok(None) => 1,
            Err(error) => {
                errors.push(format!("{} {} on {body}: {error}", kit.id, kit.name));
                2
            }
        };
        table.entry(style).or_default()[column] += 1;
    }
    println!(
        "{} kits, {unpaired} without a weapon icon, baked in {:.1} s",
        kits.len(),
        start.elapsed().as_secs_f64()
    );
    println!("style | Some | of which equal to the body | None | Err");
    for (style, [some, none, error, bare]) in &table {
        println!("{style} | {} | {bare} | {none} | {error}", some + bare);
    }
    for kit in &bare {
        println!("  equal to the body: {kit}");
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    assert!(
        table.values().all(|&[_, none, _, _]| none == 0),
        "paired weapon finishes must produce a bake: {table:?}"
    );
}

/// Whether a bake is the body's own colour to within a few levels on
/// average.
#[allow(clippy::cast_precision_loss, reason = "a mean of bytes")]
fn unpainted(source: &Package<'_>, body: &str, kit: &PaintKit<'_>, baked: &PaintBake) -> bool {
    let params = colour_params(source, body, kit, 0)
        .expect("params")
        .expect("baked kits have parameters");
    let recipe = Recipe::read(&params)
        .expect("recipe")
        .expect("baked kits have a recipe");
    let base = source.texture(&recipe.base, baked.edge).expect("base");
    let size = baked.edge as f32;
    let mut difference = 0.0;
    for (index, texel) in baked.mips[0].as_chunks::<4>().0.iter().enumerate() {
        let x = (index % baked.edge as usize) as f32;
        let y = (index / baked.edge as usize) as f32;
        let expected = base.sample((x + 0.5) / size, (y + 0.5) / size);
        for channel in 0..3 {
            difference += (f32::from(texel[channel]) / 255.0 - expected[channel]).abs();
        }
    }
    difference / ((baked.mips[0].len() / 4 * 3) as f32) < 0.02
}
