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
use std::collections::BTreeMap;

use super::format::{PoseClass, Weapon};
use crate::{
    VpkArchive,
    cosmetics::{ItemSchema, SchemaItem},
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
    pub(super) class: PoseClass,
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
fn class_of(category: &str, folder: &str) -> Option<PoseClass> {
    match (category, folder) {
        ("rifle", _) => Some(PoseClass::Rifle),
        ("pistol", _) | ("equipment", "c4") => Some(PoseClass::Pistol),
        ("knife" | "grenade", _) | ("equipment", "healthshot") => Some(PoseClass::Knife),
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
        .collect::<std::collections::BTreeSet<_>>();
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
) -> Vec<Weapon> {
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
            Some(Weapon {
                item,
                name: entry.name.clone(),
                pose_class: clips.class,
                delta: Some(name),
                fire: None,
                reload: None,
                model: model.to_owned(),
            })
        })
        .collect()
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
                ("ak", PoseClass::Rifle),
                ("c4", PoseClass::Pistol),
                ("grenade", PoseClass::Knife),
                ("hkp", PoseClass::Pistol),
                ("m9", PoseClass::Knife),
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
                (7, "ak".to_owned(), PoseClass::Rifle),
                (32, "hkp".to_owned(), PoseClass::Pistol),
                (44, "grenade".to_owned(), PoseClass::Knife),
                (49, "c4".to_owned(), PoseClass::Pistol),
                (508, "m9".to_owned(), PoseClass::Knife),
            ]
        );
    }
}
