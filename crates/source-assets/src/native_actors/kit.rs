//! Full in-memory CS2 Animgraph2 animation kit builder (`worldmodel.vnmskel`,
//! `viewmodel.vnmskel`, weapon rigs, all 3 pose classes with 8-direction gaits,
//! stances, and actions with planted-foot stride speeds, per-weapon stand/crouch
//! deltas, world and viewmodel action clips, clip events, and the weapon item table).

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use rayon::prelude::*;

use super::{
    Source,
    items::{
        DeltaClips, WORLD, bind_viewmodel_actions, package_deltas, weapon_table, world_action_paths,
    },
    kit_invalid, nm,
    types::{
        NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeDirection,
        NativeKitSkeleton, NativeMotion, NativePoseClass, NativePoseTrack, NativeWeaponDelta,
        NativeWeaponEntry, NativeWeaponReload,
    },
};
use crate::{
    Result,
    map_render::pose::{Motion, world},
};

pub(super) const SKELETON: &str = "animation/skeletons/characters/worldmodel.vnmskel";
pub(super) const VIEWMODEL: &str = "animation/skeletons/characters/viewmodel.vnmskel";
/// A foot this close to the ground counts as planted.
const PLANTED: f32 = 1.8;
const FEET: [&str; 2] = ["ball_L", "ball_R"];

/// The source name of a class clip, such as `run_ne_rifle`.
pub(super) fn clip_name(
    class: NativePoseClass,
    motion: NativeMotion,
    direction: Option<NativeDirection>,
) -> String {
    let class = class.name();
    match (motion, direction) {
        (NativeMotion::Idle, _) => format!("idle_{class}"),
        (NativeMotion::IdleCrouch, _) => format!("idle_crouch_{class}"),
        (gait, Some(direction)) => {
            let gait = match gait {
                NativeMotion::Run => "run",
                NativeMotion::Walk => "walk",
                NativeMotion::Crouch => "crouch",
                _ => unreachable!("only gaits have directions"),
            };
            format!("{gait}_{}_{class}", direction.name())
        }
        (NativeMotion::Jump, None) => format!("jump_stand_{class}"),
        (NativeMotion::JumpCrouch, None) => format!("jump_crouch_stand_{class}"),
        (NativeMotion::TurnLeft, None) => format!("turn_left_loop_90_{class}"),
        (NativeMotion::TurnRight, None) => format!("turn_right_loop_90_{class}"),
        (NativeMotion::Plant, None) => "planting".to_owned(),
        (NativeMotion::PlantCrouch, None) => "planting_crouch".to_owned(),
        (NativeMotion::Defuse, None) => format!("defuse_loop_{class}"),
        (NativeMotion::DefuseCrouch, None) => "defuse_crouch_loop".to_owned(),
        (NativeMotion::Flashed, None) => "flashed".to_owned(),
        (NativeMotion::FlashedCrouch, None) => "flashed_crouch".to_owned(),
        (NativeMotion::Death, None) => "death_chest_a".to_owned(),
        (_, None) => unreachable!("a gait has a direction"),
    }
}

pub(super) fn clip_path(class: NativePoseClass, name: &str) -> String {
    let class = class.name();
    format!("{WORLD}{class}/_default_{class}/{name}.vnmclip")
}

/// The median speed along the ground of a foot while it is planted.
pub(super) fn planted_speed(skeleton: &nm::Skeleton, clip: &nm::Clip) -> Option<f32> {
    let frames = clip.frames.len();
    if frames < 2 || clip.duration <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, reason = "a frame count")]
    let step = clip.duration / (frames - 1) as f32;
    let worlds = clip
        .frames
        .iter()
        .map(|frame| world(skeleton.parents.iter().copied(), frame))
        .collect::<Vec<_>>();
    let mut speeds = FEET
        .iter()
        .filter_map(|foot| skeleton.bone(foot))
        .flat_map(|foot| {
            worlds.windows(2).filter_map(move |pair| {
                let [from, to] = [pair[0][foot].translation, pair[1][foot].translation];
                (from[2] < PLANTED && to[2] < PLANTED)
                    .then(|| (to[0] - from[0]).hypot(to[1] - from[1]) / step)
            })
        })
        .collect::<Vec<_>>();
    if speeds.is_empty() {
        return None;
    }
    speeds.sort_by(f32::total_cmp);
    Some(speeds[speeds.len() / 2])
}

fn fps(clip: &nm::Clip) -> f32 {
    if clip.frames.len() <= 1 || clip.duration <= 0.0 {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss, reason = "a bounded frame count")]
    let intervals = (clip.frames.len() - 1) as f32;
    intervals / clip.duration
}

fn convert_frames(frames: Vec<Vec<Motion>>) -> Vec<Vec<NativeBoneTransform>> {
    frames
        .into_iter()
        .map(|frame| frame.into_iter().map(NativeBoneTransform::from).collect())
        .collect()
}

fn build_track(
    clip: nm::Clip,
    rigs: &BTreeMap<&str, (usize, usize)>,
) -> Result<NativePoseTrack> {
    let &(skeleton_id, bones) = rigs
        .get(clip.skeleton.as_str())
        .ok_or_else(|| kit_invalid(format!("unknown skeleton {}", clip.skeleton)))?;
    if clip.frames.is_empty() || clip.frames.iter().any(|frame| frame.len() != bones) {
        return Err(kit_invalid(format!("clip does not pose {}", clip.skeleton)));
    }
    let clip_fps = fps(&clip);
    Ok(NativePoseTrack {
        skeleton_id,
        duration: clip.duration,
        fps: clip_fps,
        additive: clip.additive,
        frames: convert_frames(clip.frames),
        events: clip.events,
        secondary: clip
            .secondary
            .into_iter()
            .map(|child| build_track(child, rigs))
            .collect::<Result<_>>()?,
    })
}

/// A decoded class clip and its place in the kit.
pub(super) struct ClassClip {
    pub(super) class: NativePoseClass,
    pub(super) motion: NativeMotion,
    pub(super) direction: Option<NativeDirection>,
    pub(super) clip: nm::Clip,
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
fn weapon_actions(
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

/// What a kit holds, decoded.
pub(super) struct KitInput {
    pub(super) rigs: Vec<(String, nm::Skeleton)>,
    pub(super) clips: Vec<ClassClip>,
    /// Name, then the standing and the crouched frame.
    pub(super) deltas: Vec<(String, [Vec<Motion>; 2])>,
    pub(super) actions: BTreeMap<String, nm::Clip>,
    pub(super) weapons: Vec<NativeWeaponEntry>,
}

fn read_clip(source: &Source, path: &str) -> Result<nm::Clip> {
    nm::Clip::read(&source.read(path)?).map_err(|error| kit_invalid(format!("{path}: {error}")))
}

fn extend_actions(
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

fn used_rigs<'a>(clip: &'a nm::Clip, paths: &mut BTreeSet<&'a str>) {
    paths.insert(&clip.skeleton);
    for child in &clip.secondary {
        used_rigs(child, paths);
    }
}

/// Loads the complete in-memory animation kit of an installation.
pub(super) fn build(source: &Source) -> Result<NativeAnimationKit> {
    let skeleton = nm::Skeleton::read(&source.read(SKELETON)?)?;
    let bones = skeleton.names.len();
    let delta_clips = package_deltas(source.package);
    let mut weapons = weapon_table(&*source.schema()?, &delta_clips);
    let mut actions = weapon_actions(source, &mut weapons, &delta_clips)?;
    extend_actions(source, &mut weapons, &delta_clips, &mut actions)?;
    let (clips, viewmodel) = rayon::join(
        || class_clips(source),
        || nm::Skeleton::read(&source.read(VIEWMODEL)?),
    );
    let clips = clips?;
    let viewmodel = viewmodel?;

    let mut extra_rigs = BTreeSet::new();
    for clip in clips
        .iter()
        .map(|class| &class.clip)
        .chain(actions.values())
    {
        used_rigs(clip, &mut extra_rigs);
    }
    extra_rigs.extend(
        source
            .package
            .entries()
            .map(crate::VpkEntry::path)
            .filter(|path| {
                path.starts_with("animation/skeletons/weapons/") && path.ends_with(".vnmskel_c")
            })
            .map(|path| path.strip_suffix("_c").expect("compiled skeleton")),
    );
    let extra_paths: Vec<String> = extra_rigs
        .into_iter()
        .filter(|&path| path != SKELETON && path != VIEWMODEL)
        .map(str::to_owned)
        .collect();
    let (extra_decoded, deltas) = rayon::join(
        || {
            extra_paths
                .into_par_iter()
                .map(|path| {
                    let rig = nm::Skeleton::read(&source.read(&path)?)?;
                    Ok((path, rig))
                })
                .collect::<Result<Vec<_>>>()
        },
        || {
            let delta_entries: Vec<(&String, &DeltaClips)> = delta_clips.iter().collect();
            delta_entries
                .into_par_iter()
                .map(|(name, clips)| {
                    let [stand, crouch] =
                        [&clips.stand, &clips.crouch].map(|path| -> Result<Vec<Motion>> {
                            let clip = nm::Clip::read(&source.read(path)?)?;
                            match clip.frames.into_iter().next() {
                                Some(frame) if clip.additive && frame.len() == bones => Ok(frame),
                                _ => Err(kit_invalid(format!("{path} is not an additive frame"))),
                            }
                        });
                    Ok((name.clone(), [stand?, crouch?]))
                })
                .collect::<Result<Vec<_>>>()
        },
    );

    let mut rigs = vec![
        (SKELETON.to_owned(), skeleton),
        (VIEWMODEL.to_owned(), viewmodel),
    ];
    rigs.extend(extra_decoded?);

    assemble_kit(KitInput {
        rigs,
        clips,
        deltas: deltas?,
        actions,
        weapons,
    })
}

pub(super) fn assemble_kit(input: KitInput) -> Result<NativeAnimationKit> {
    let KitInput {
        rigs,
        clips: class_clips,
        deltas: delta_frames,
        actions,
        weapons,
    } = input;
    let skeleton = &rigs[0].1;
    let bones = skeleton.names.len();
    let rig_ids = rigs
        .iter()
        .enumerate()
        .map(|(id, (path, skel))| (path.as_str(), (id, skel.names.len())))
        .collect::<BTreeMap<_, _>>();
    let skeletons = rigs
        .iter()
        .map(|(path, skel)| {
            let secondary_mounts = skel
                .secondary_mounts
                .iter()
                .filter_map(|(child, bone)| {
                    let &(id, _) = rig_ids.get(child.as_str())?;
                    if bone.is_empty() {
                        return None;
                    }
                    Some(skel.bone(bone).map(|index| (id, index)).ok_or_else(|| {
                        kit_invalid(format!("{path}: unknown mounting bone {bone}"))
                    }))
                })
                .collect::<Result<_>>()?;
            Ok(NativeKitSkeleton {
                path: path.clone(),
                names: skel.names.clone(),
                parents: skel.parents.clone(),
                bind: skel
                    .bind
                    .iter()
                    .copied()
                    .map(NativeBoneTransform::from)
                    .collect(),
                secondary_mounts,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let mut clips = Vec::with_capacity(class_clips.len());
    for ClassClip {
        class,
        motion,
        direction,
        clip,
    } in class_clips
    {
        let name = clip_name(class, motion, direction);
        if clip.skeleton != SKELETON
            || clip.additive
            || clip.frames.iter().any(|frame| frame.len() != bones)
        {
            return Err(kit_invalid(format!("{name} does not pose the skeleton")));
        }
        let clip_fps = fps(&clip);
        let speed = match direction {
            Some(_) => Some(
                planted_speed(skeleton, &clip)
                    .ok_or_else(|| kit_invalid(format!("{name} never plants a foot")))?,
            ),
            None => None,
        };
        clips.push(NativeClassClip {
            name,
            class,
            motion,
            direction,
            duration: clip.duration,
            fps: clip_fps,
            speed,
            frames: convert_frames(clip.frames),
            events: clip.events,
            secondary: clip
                .secondary
                .into_iter()
                .map(|child| build_track(child, &rig_ids))
                .collect::<Result<_>>()?,
        });
    }

    let deltas = delta_frames
        .into_iter()
        .map(|(name, [stand, crouch])| NativeWeaponDelta {
            name,
            stand: stand.into_iter().map(NativeBoneTransform::from).collect(),
            crouch: crouch.into_iter().map(NativeBoneTransform::from).collect(),
        })
        .collect();

    let action_clips = actions
        .into_iter()
        .map(|(name, clip)| Ok((name, build_track(clip, &rig_ids)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;

    Ok(NativeAnimationKit {
        skeletons,
        class_clips: clips,
        deltas,
        action_clips,
        weapons,
    })
}
