//! Class clip, weapon action, and shared world/viewmodel clip loaders for the animation kit.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use rayon::prelude::*;

use super::{clip_name, clip_path};
use crate::{
    Result,
    native_actors::{
        Source,
        items::{DeltaClips, WORLD, bind_viewmodel_actions, world_action_paths},
        kit_invalid, nm,
        types::{NativeDirection, NativeMotion, NativePoseClass, NativeWeaponEntry, NativeWeaponReload},
    },
};

/// A decoded class clip and its place in the kit.
pub(in crate::native_actors) struct ClassClip {
    pub(in crate::native_actors) class: NativePoseClass,
    pub(in crate::native_actors) motion: NativeMotion,
    pub(in crate::native_actors) direction: Option<NativeDirection>,
    pub(in crate::native_actors) clip: nm::Clip,
}

/// The shared action clips apply to all weapon classes. Source class action
/// clips take precedence when present.
fn action_path(class: NativePoseClass, motion: NativeMotion, name: &str) -> Option<String> {
    let path = match motion {
        NativeMotion::Plant | NativeMotion::PlantCrouch if class == NativePoseClass::Knife => {
            "equipment/c4"
        }
        NativeMotion::Defuse => "shared/defuse",
        NativeMotion::DefuseCrouch if class == NativePoseClass::Knife => "shared/defuse",
        NativeMotion::Flashed | NativeMotion::FlashedCrouch | NativeMotion::Death
            if class == NativePoseClass::Knife =>
        {
            "shared"
        }
        NativeMotion::Jump
        | NativeMotion::JumpCrouch
        | NativeMotion::TurnLeft
        | NativeMotion::TurnRight => {
            return Some(clip_path(class, name));
        }
        _ => return None,
    };
    Some(format!("{WORLD}{path}/{name}.vnmclip"))
}

/// Every class clip the kit holds, in kit order.
pub(super) fn class_clips(source: &Source) -> Result<Vec<ClassClip>> {
    let mut specs = Vec::new();
    for class in NativePoseClass::ALL {
        let stances = [(NativeMotion::Idle, None), (NativeMotion::IdleCrouch, None)];
        let gaits = NativeMotion::GAITS
            .into_iter()
            .flat_map(|gait| NativeDirection::ALL.map(|direction| (gait, Some(direction))));
        for (motion, direction) in stances.into_iter().chain(gaits) {
            let name = clip_name(class, motion, direction);
            specs.push((class, motion, direction, clip_path(class, &name), false));
        }
        for motion in [
            NativeMotion::Jump,
            NativeMotion::JumpCrouch,
            NativeMotion::TurnLeft,
            NativeMotion::TurnRight,
            NativeMotion::Plant,
            NativeMotion::PlantCrouch,
            NativeMotion::Defuse,
            NativeMotion::DefuseCrouch,
            NativeMotion::Flashed,
            NativeMotion::FlashedCrouch,
            NativeMotion::Death,
        ] {
            let name = clip_name(class, motion, None);
            if let Some(path) = action_path(class, motion, &name) {
                specs.push((class, motion, None, path, true));
            }
        }
    }
    specs
        .into_par_iter()
        .map(|(class, motion, direction, path, allow_non_additive)| {
            let clip = nm::Clip::read(&source.read(&path)?)?;
            let clip = if allow_non_additive && clip.additive {
                nm::Clip::read(&source.read(&format!("{path}+non_additive.vnmclip"))?)?
            } else {
                clip
            };
            Ok(ClassClip {
                class,
                motion,
                direction,
                clip,
            })
        })
        .collect()
}

/// Read the standard character actions from the same folders as weapon grips.
/// The worldmodel graph references the fire names, and its gun variants and
/// CZ75 subgraph reference the stand and crouch reload names.
pub(super) fn weapon_actions(
    source: &Source,
    weapons: &mut [NativeWeaponEntry],
    deltas: &BTreeMap<String, DeltaClips>,
) -> Result<BTreeMap<String, nm::Clip>> {
    let mut pending: BTreeMap<String, (String, bool)> = BTreeMap::new();
    let mut schedule = |folder: &str, name: String, additive: bool| -> Result<Option<String>> {
        let path = format!("{folder}/{name}.vnmclip");
        if source.package.entry(&format!("{path}_c"))?.is_none() {
            return Ok(None);
        }
        pending.entry(name.clone()).or_insert((path, additive));
        Ok(Some(name))
    };

    for weapon in weapons {
        let Some(name) = weapon.delta.as_deref() else {
            continue;
        };
        let Some((folder, _)) = deltas[name].stand.rsplit_once('/') else {
            continue;
        };
        if !folder.starts_with("animation/anims/world/rifle/")
            && !folder.starts_with("animation/anims/world/pistol/")
        {
            continue;
        }
        let fire = match name {
            "cz75a" => "shoot_cz75".to_owned(),
            "elite" => "shoot_right1_elite".to_owned(),
            _ => format!("shoot_{name}"),
        };
        weapon.fire = schedule(folder, fire, true)?;

        let crouch = if name == "mac10" {
            "reload__crouch_mac10".to_owned()
        } else {
            format!("reload_crouch_{name}")
        };
        let stand = schedule(folder, format!("reload_{name}"), false)?;
        weapon.reload = match (stand, schedule(folder, crouch, false)?) {
            (Some(stand), Some(crouch)) => Some(NativeWeaponReload { stand, crouch }),
            (None, None) => None,
            _ => return Err(kit_invalid(format!("{folder}: incomplete reload pair"))),
        };
    }

    let decoded = pending
        .into_par_iter()
        .map(|(name, (path, additive))| {
            let clip = nm::Clip::read(&source.read(&path)?)
                .map_err(|error| kit_invalid(format!("{path}: {error}")))?;
            if clip.additive != additive {
                return Err(kit_invalid(format!("{path}: unexpected animation type")));
            }
            Ok((name, clip))
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(decoded.into_iter().collect())
}

fn read_clip(source: &Source, path: &str) -> Result<nm::Clip> {
    nm::Clip::read(&source.read(path)?).map_err(|error| kit_invalid(format!("{path}: {error}")))
}

pub(super) fn extend_actions(
    source: &Source,
    weapons: &mut [NativeWeaponEntry],
    deltas: &BTreeMap<String, DeltaClips>,
    actions: &mut BTreeMap<String, nm::Clip>,
) -> Result<()> {
    bind_viewmodel_actions(source, weapons)?;
    let mut to_read = BTreeMap::<String, String>::new();
    let mut schedule = |key: String, path: String| {
        if !actions.contains_key(&key) {
            to_read.entry(key).or_insert(path);
        }
    };
    for weapon in weapons {
        for path in weapon.viewmodel_actions.values() {
            schedule(path.clone(), path.clone());
        }
        for (action, path) in world_action_paths(weapon, deltas) {
            if weapon.world_actions.contains_key(&action)
                || source.package.entry(&format!("{path}_c"))?.is_none()
            {
                continue;
            }
            schedule(path.clone(), path.clone());
            weapon.world_actions.insert(action, path);
        }
    }
    for path in source.package.entries().map(crate::VpkEntry::path) {
        let Some((folder, file)) = path
            .strip_prefix(WORLD)
            .and_then(|path| path.strip_suffix(".vnmclip_c"))
            .and_then(|path| path.rsplit_once('/'))
        else {
            continue;
        };
        let ladder = file.starts_with("ladder_facing_") || file.starts_with("ladder_back_");
        let shared = folder == "shared"
            && ([
                "jump_additive_start",
                "jump_additive_land",
                "flinch_head",
                "flinch_chest",
                "flinch_stomach",
            ]
            .iter()
            .any(|prefix| file.starts_with(prefix))
                || [
                    "death_chest_b",
                    "death_gut_a",
                    "death_poses_head",
                    "death_poses_crouch_body",
                ]
                .contains(&file));
        if (ladder || shared) && !file.contains('+') {
            schedule(
                file.to_owned(),
                path.strip_suffix("_c").expect("compiled clip").to_owned(),
            );
        }
    }
    let decoded = to_read
        .into_par_iter()
        .map(|(key, path)| Ok((key, read_clip(source, &path)?)))
        .collect::<Result<Vec<_>>>()?;
    for (key, clip) in decoded {
        if let Entry::Vacant(entry) = actions.entry(key) {
            entry.insert(clip);
        }
    }
    Ok(())
}

pub(super) fn used_rigs<'a>(clip: &'a nm::Clip, paths: &mut BTreeSet<&'a str>) {
    paths.insert(&clip.skeleton);
    for child in &clip.secondary {
        used_rigs(child, paths);
    }
}
