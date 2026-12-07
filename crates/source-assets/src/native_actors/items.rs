//! Which pose and which delta a weapon item takes.
//!
//! Every weapon animation folder under `animation/anims/world/` holds an
//! additive `idle_<name>` and `idle_crouch_<name>`, each with a
//! `+non_additive` twin. Adding the delta to the class idle of the folder's
//! class gives the twin: rifles over `idle_rifle`, pistols, the taser and the
//! C4 over `idle_pistol`, knives, grenades and the health shot over
//! `idle_knife`. A weapon's delta is found by its item name, its model's
//! folder or its animation extension, in that order, after the few names
//! [`DELTA_NAMES`] gives.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Source, kit_invalid,
    types::{NativePoseClass, NativeWeaponEntry},
};
use crate::{
    Resource, Result, VpkArchive,
    cosmetics::{ItemSchema, SchemaItem},
    decode_kv3,
};

pub(super) const WORLD: &str = "animation/anims/world/";
const CLIP: &str = ".vnmclip_c";

/// Items whose delta is named unlike the item, its model and its extension.
const DELTA_NAMES: [(&str, &str); 8] = [
    ("weapon_hkp2000", "hkp"),
    ("weapon_m4a1_silencer", "m4a1s"),
    ("weapon_usp_silencer", "usp"),
    ("weapon_flashbang", "grenade"),
    ("weapon_hegrenade", "grenade"),
    ("weapon_smokegrenade", "grenade"),
    ("weapon_decoy", "grenade"),
    ("weapon_incgrenade", "grenade"),
];

/// The two additive clips of one weapon folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DeltaClips {
    pub(super) class: NativePoseClass,
    /// Source names (`_c` not appended).
    pub(super) stand: String,
    pub(super) crouch: String,
}

#[cfg(test)]
impl DeltaClips {
    /// The shipped non-additive versions of the two.
    pub(super) fn twins(&self) -> [String; 2] {
        [&self.stand, &self.crouch].map(|name| format!("{name}+non_additive.vnmclip"))
    }
}

/// What a folder's deltas are added to.
fn class_of(category: &str, folder: &str) -> Option<NativePoseClass> {
    match (category, folder) {
        ("rifle", _) => Some(NativePoseClass::Rifle),
        ("pistol", _) | ("equipment", "c4") => Some(NativePoseClass::Pistol),
        ("knife" | "grenade", _) | ("equipment", "healthshot") => Some(NativePoseClass::Knife),
        _ => None,
    }
}

/// Every weapon delta in the package, by name.
pub(super) fn delta_clips<'a>(
    paths: impl Iterator<Item = &'a str>,
) -> BTreeMap<String, DeltaClips> {
    let mut deltas = BTreeMap::new();
    let paths = paths
        .filter_map(|path| path.strip_prefix(WORLD)?.strip_suffix(CLIP))
        .collect::<BTreeSet<_>>();
    for &path in &paths {
        let mut parts = path.split('/');
        let (Some(category), Some(folder), Some(file), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(name) = file.strip_prefix("idle_").filter(|name| {
            !name.starts_with("crouch_") && !name.contains('.') && !name.contains('+')
        }) else {
            continue;
        };
        // The class folders hold the class idles themselves.
        let Some(class) = class_of(category, folder)
            .filter(|_| folder != format!("_default_{category}") || category == "grenade")
        else {
            continue;
        };
        let crouch = format!("{category}/{folder}/idle_crouch_{name}");
        if paths.contains(crouch.as_str()) {
            deltas.insert(
                name.to_owned(),
                DeltaClips {
                    class,
                    stand: format!("{WORLD}{path}.vnmclip"),
                    crouch: format!("{WORLD}{crouch}.vnmclip"),
                },
            );
        }
    }
    deltas
}

/// The names a weapon's delta may go by, most specific first.
fn candidates(item: &SchemaItem, model: &str) -> Vec<String> {
    let strip = |name: &str| {
        let name = name.strip_prefix("weapon_").unwrap_or(name);
        name.strip_prefix("knife_").unwrap_or(name).to_owned()
    };
    let named = DELTA_NAMES
        .iter()
        .find(|(item_name, _)| *item_name == item.name)
        .map(|(_, delta)| (*delta).to_owned());
    let folder = model.rsplit('/').nth(1).map(strip);
    named
        .into_iter()
        .chain([strip(&item.name)])
        .chain(folder)
        .chain(item.animation_extension.clone())
        .collect()
}

/// Every weapon item whose delta is known, by item.
pub(super) fn weapon_table(
    schema: &ItemSchema,
    deltas: &BTreeMap<String, DeltaClips>,
) -> Vec<NativeWeaponEntry> {
    schema
        .items
        .iter()
        .filter_map(|(&item, entry)| {
            let model = entry
                .model_player
                .as_deref()
                .filter(|model| model.starts_with("weapons/models/"))?;
            let (name, clips) = candidates(entry, model)
                .into_iter()
                .find_map(|name| deltas.get(&name).map(|clips| (name, clips)))?;
            Some(NativeWeaponEntry {
                item,
                name: entry.name.clone(),
                pose_class: clips.class,
                delta: Some(name),
                fire: None,
                reload: None,
                world_actions: BTreeMap::new(),
                viewmodel_actions: BTreeMap::new(),
                model: model.to_owned(),
            })
        })
        .collect()
}

const VIEW_GRAPH: &str = "animation/graphs/viewmodel/viewmodel.vnmgraph";
const VIEW_CLIPS: &str = "animation/anims/viewmodel/";
const VIEW_GRAPH_DIR: &str = "animation/graphs/viewmodel/";

fn graph_resources(source: &Source, path: &str) -> Result<Vec<String>> {
    let bytes = source.read(path)?;
    decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data)?
        .field("m_resources")?
        .array()?
        .iter()
        .map(|value| value.string().map(str::to_owned))
        .collect()
}

fn viewmodel_graph(weapon: &NativeWeaponEntry) -> String {
    let item = weapon.name.strip_prefix("weapon_").unwrap_or(&weapon.name);
    let variation = match item {
        "elite" => return "viewmodel_gun_elites.vnmgraph".into(),
        "cz75a" => return "viewmodel_gun_cz75.vnmgraph".into(),
        "revolver" => return "viewmodel_gun_revolver.vnmgraph".into(),
        "knife_butterfly" => return "viewmodel_knife_butterfly.vnmgraph".into(),
        "knife_karambit" => return "viewmodel_knife_karambit.vnmgraph".into(),
        "knife_widowmaker" => return "viewmodel_knife_talon.vnmgraph".into(),
        "knife" => "default_ct",
        "knife_t" | "knifegg" => "default_t",
        "knife_survival_bowie" => "bowie",
        "knife_cord" => "cord",
        "knife_canis" => "canis",
        "knife_gypsy_jackknife" => "navajo",
        "knife_m9_bayonet" => "m9",
        "knife_ursus" => "ursus",
        "knife_falchion" => "falchion",
        "knife_tactical" => "tactical",
        "m4a1" => "m4a4",
        "m4a1_silencer" => "m4a1s",
        "usp_silencer" => "usp",
        "fiveseven" => "five_seven",
        "galilar" => "galil",
        "hegrenade" => "he",
        "flashbang" => "flash",
        "smokegrenade" => "smoke",
        "incgrenade" => "incendiary",
        item => item.strip_prefix("knife_").unwrap_or(item),
    };
    let family = if item.starts_with("knife") || item == "bayonet" {
        "knife"
    } else if weapon.model.starts_with("weapons/models/grenade/") {
        "grenade"
    } else {
        "gun"
    };
    format!("viewmodel_{family}.vnmgraph+{variation}.vnmgraph")
}

/// Native branch names exposed by the kit. A numbered take keeps its number
/// after the first take. Empty, silencer and staged reloads stay distinct.
fn viewmodel_action(path: &str) -> Option<&str> {
    const ACTIONS: &[&str] = &[
        "idle_slide_back",
        "shoot_empty",
        "shoot_alt",
        "shoot_leftlast",
        "shoot_rightlast",
        "shoot_left",
        "shoot_right",
        "prepare_shoot",
        "reload_empty",
        "reload_silent",
        "reload_start",
        "reload_loop",
        "reload_end",
        "silencer_attach",
        "silencer_detach",
        "throwcharge_high",
        "throwcharge_mid",
        "throwcharge_low",
        "throw_overhand",
        "throw_underhand",
        "heavy_backstab",
        "light_miss",
        "light_hit",
        "heavy_miss",
        "heavy_hit",
        "draw",
        "idle",
        "shoot",
        "reload",
        "pullpin",
        "plant",
        "inject",
    ];
    let file = path
        .strip_prefix(VIEW_CLIPS)?
        .rsplit('/')
        .next()?
        .strip_suffix(".vnmclip")?;
    if file.starts_with("idle_from_activity") {
        return None;
    }
    ACTIONS.iter().find_map(|&action| {
        let rest = file.strip_prefix(action)?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (take, rest) = rest.split_at(digits);
        // A second distinguishing word (e.g. shoot_left or reload_start)
        // is part of the authored branch, not the weapon stem.
        rest.starts_with('_').then(|| {
            if take == "1" {
                action
            } else {
                &file[..action.len() + digits]
            }
        })
    })
}

/// Query only the installed weapon variations used by the root HUD graph.
/// Clip resources are shared by graph variations such as USP-S and P250.
pub(super) fn bind_viewmodel_actions(
    source: &Source,
    weapons: &mut [NativeWeaponEntry],
) -> Result<()> {
    let root = graph_resources(source, VIEW_GRAPH)?;
    let mut graphs = BTreeMap::<String, BTreeMap<String, String>>::new();
    for weapon in weapons {
        let graph = format!("{VIEW_GRAPH_DIR}{}", viewmodel_graph(weapon));
        let equipment = match weapon.name.as_str() {
            "weapon_c4" => Some("animation/anims/viewmodel/equipment/c4/"),
            "weapon_healthshot" => Some("animation/anims/viewmodel/equipment/healthshot/"),
            _ => None,
        };
        let key = equipment.unwrap_or(&graph);
        if !graphs.contains_key(key) {
            let resources = if let Some(prefix) = equipment {
                root.iter()
                    .filter(|path| path.starts_with(prefix))
                    .cloned()
                    .collect()
            } else if root.contains(&graph) {
                graph_resources(source, &graph)
                    .map_err(|err| kit_invalid(format!("{graph}: {err}")))?
            } else {
                continue;
            };
            let mut bindings = BTreeMap::new();
            for path in resources {
                let Some(action) = viewmodel_action(&path) else {
                    continue;
                };
                bindings.entry(action.to_owned()).or_insert(path);
            }
            graphs.insert(key.to_owned(), bindings);
        }
        weapon.viewmodel_actions.clone_from(&graphs[key]);
    }
    Ok(())
}

/// Extra world actions keep their source names and use shared resources only
/// for the knife and grenade templates that actually author those branches.
pub(super) fn world_action_paths(
    weapon: &NativeWeaponEntry,
    deltas: &BTreeMap<String, DeltaClips>,
) -> Vec<(String, String)> {
    let Some(delta) = weapon.delta.as_deref() else {
        return Vec::new();
    };
    let (folder, _) = deltas[delta]
        .stand
        .rsplit_once('/')
        .expect("animation folder");
    let mut paths = [
        ("draw", format!("{folder}/draw_{delta}.vnmclip")),
        (
            "draw_crouch",
            format!("{folder}/draw_crouch_{delta}.vnmclip"),
        ),
    ]
    .map(|(action, path)| (action.to_owned(), path))
    .to_vec();
    let shared = if folder.starts_with("animation/anims/world/grenade/") {
        Some((
            "grenade",
            [
                "pullpin",
                "pullpin_crouch",
                "throw_overhand",
                "throw_underhand",
                "crouch_throw_far",
                "crouch_throw_near",
            ]
            .as_slice(),
        ))
    } else if folder.starts_with("animation/anims/world/knife/") {
        Some((
            "knife",
            [
                "frontstab",
                "frontstab_crouching",
                "backstab",
                "backstab_crouching",
                "frontswing",
                "frontswing_b",
            ]
            .as_slice(),
        ))
    } else {
        None
    };
    if let Some((family, actions)) = shared {
        let default = format!("{WORLD}{family}/_default_{family}");
        for action in actions {
            paths.push((
                (*action).to_owned(),
                format!("{folder}/{action}_{delta}.vnmclip"),
            ));
        }
        for action in ["draw", "draw_crouch"]
            .into_iter()
            .chain(actions.iter().copied())
        {
            paths.push((
                action.to_owned(),
                format!("{default}/{action}_{family}.vnmclip"),
            ));
        }
    }
    paths
}

/// Every weapon delta in an archive.
pub(super) fn package_deltas(package: &VpkArchive) -> BTreeMap<String, DeltaClips> {
    delta_clips(package.entries().map(crate::VpkEntry::path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, model: &str, extension: &str) -> SchemaItem {
        SchemaItem {
            name: name.to_owned(),
            model_player: Some(model.to_owned()),
            animation_extension: Some(extension.to_owned()),
        }
    }

    #[test]
    fn finds_deltas_and_their_classes() {
        let paths = [
            "rifle/_default_rifle/idle_rifle",
            "rifle/_default_rifle/idle_crouch_rifle",
            "rifle/rifle_ak/idle_ak",
            "rifle/rifle_ak/idle_crouch_ak",
            "rifle/rifle_ak/idle_ak.vnmclip+non_additive",
            "rifle/rifle_ak/idle_crouch_ak.vnmclip+non_additive",
            "pistol/pistol_hkp2000/idle_hkp",
            "pistol/pistol_hkp2000/idle_crouch_hkp",
            "grenade/_default_grenade/idle_grenade",
            "grenade/_default_grenade/idle_crouch_grenade",
            "equipment/c4/idle_c4",
            "equipment/c4/idle_crouch_c4",
            "knife/knife_m9/idle_m9",
            "knife/knife_m9/idle_crouch_m9",
            "knife/knife_lonely/idle_lonely",
        ]
        .map(|path| format!("{WORLD}{path}{CLIP}"));
        let deltas = delta_clips(paths.iter().map(String::as_str));
        let classes = deltas
            .iter()
            .map(|(name, clips)| (name.as_str(), clips.class))
            .collect::<Vec<_>>();
        assert_eq!(
            classes,
            [
                ("ak", NativePoseClass::Rifle),
                ("c4", NativePoseClass::Pistol),
                ("grenade", NativePoseClass::Knife),
                ("hkp", NativePoseClass::Pistol),
                ("m9", NativePoseClass::Knife),
            ]
        );
        assert_eq!(
            deltas["ak"].twins()[1],
            format!("{WORLD}rifle/rifle_ak/idle_crouch_ak.vnmclip+non_additive.vnmclip")
        );

        let mut schema = ItemSchema::default();
        for (id, entry) in [
            (
                7,
                item(
                    "weapon_ak47",
                    "weapons/models/ak47/weapon_rif_ak47.vmdl",
                    "ak",
                ),
            ),
            (
                32,
                item(
                    "weapon_hkp2000",
                    "weapons/models/hkp2000/weapon_pist_hkp2000.vmdl",
                    "pistol",
                ),
            ),
            (
                44,
                item(
                    "weapon_hegrenade",
                    "weapons/models/grenade/hegrenade/weapon_hegrenade.vmdl",
                    "gren",
                ),
            ),
            (
                49,
                item("weapon_c4", "weapons/models/c4/weapon_c4.vmdl", "c4"),
            ),
            (
                508,
                item(
                    "weapon_knife_m9_bayonet",
                    "weapons/models/knife/knife_m9/weapon_knife_m9.vmdl",
                    "knife",
                ),
            ),
            (
                55,
                item("item_defuser", "weapons/models/defuser/defuser.vmdl", ""),
            ),
            (
                5036,
                item(
                    "customplayer_t_map_based",
                    "agents/models/tm_phoenix/tm_phoenix.vmdl",
                    "",
                ),
            ),
        ] {
            schema.items.insert(id, entry);
        }
        let table = weapon_table(&schema, &deltas)
            .into_iter()
            .map(|weapon| (weapon.item, weapon.delta.expect("delta"), weapon.pose_class))
            .collect::<Vec<_>>();
        assert_eq!(
            table,
            [
                (7, "ak".to_owned(), NativePoseClass::Rifle),
                (32, "hkp".to_owned(), NativePoseClass::Pistol),
                (44, "grenade".to_owned(), NativePoseClass::Knife),
                (49, "c4".to_owned(), NativePoseClass::Pistol),
                (508, "m9".to_owned(), NativePoseClass::Knife),
            ]
        );
    }
}
