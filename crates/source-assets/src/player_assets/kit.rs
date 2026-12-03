//! The player kit: the animation skeleton, the class clips, the weapon deltas
//! and the weapon table, encoded as [`format::KIT`](super::format::KIT).
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use super::{
    Source,
    format::{
        ActionClip, Clip, Delta, Direction, KIT, Kit, KitSkeleton, Motion as Stance, PackedPose,
        Pose, PoseClass, PoseTrack, Reload, Skeleton, Weapon,
    },
    items::{
        DeltaClips, WORLD, bind_viewmodel_actions, package_deltas, weapon_table, world_action_paths,
    },
    nm,
};
use crate::{
    Result,
    container::Section,
    map_render::pose::{Motion, world},
};

pub(super) const SKELETON: &str = "animation/skeletons/characters/worldmodel.vnmskel";
pub(super) const VIEWMODEL: &str = "animation/skeletons/characters/viewmodel.vnmskel";
/// A foot this close to the ground counts as planted.
const PLANTED: f32 = 1.8;
const FEET: [&str; 2] = ["ball_L", "ball_R"];

/// The source name of a class clip, such as `run_ne_rifle`.
pub(super) fn clip_name(class: PoseClass, motion: Stance, direction: Option<Direction>) -> String {
    let class = class.name();
    match (motion, direction) {
        (Stance::Idle, _) => format!("idle_{class}"),
        (Stance::IdleCrouch, _) => format!("idle_crouch_{class}"),
        (gait, Some(direction)) => {
            let gait = match gait {
                Stance::Run => "run",
                Stance::Walk => "walk",
                Stance::Crouch => "crouch",
                _ => unreachable!("only gaits have directions"),
            };
            format!("{gait}_{}_{class}", direction.name())
        }
        (Stance::Jump, None) => format!("jump_stand_{class}"),
        (Stance::JumpCrouch, None) => format!("jump_crouch_stand_{class}"),
        (Stance::TurnLeft, None) => format!("turn_left_loop_90_{class}"),
        (Stance::TurnRight, None) => format!("turn_right_loop_90_{class}"),
        (Stance::Plant, None) => "planting".to_owned(),
        (Stance::PlantCrouch, None) => "planting_crouch".to_owned(),
        (Stance::Defuse, None) => format!("defuse_loop_{class}"),
        (Stance::DefuseCrouch, None) => "defuse_crouch_loop".to_owned(),
        (Stance::Flashed, None) => "flashed".to_owned(),
        (Stance::FlashedCrouch, None) => "flashed_crouch".to_owned(),
        (Stance::Death, None) => "death_chest_a".to_owned(),
        (_, None) => unreachable!("a gait has a direction"),
    }
}

pub(super) fn clip_path(class: PoseClass, name: &str) -> String {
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

/// A pose's three views.
pub(super) fn write_pose(section: &mut Section, frames: &[Vec<Motion>]) -> Result<Pose> {
    let transforms = || frames.iter().flatten();
    Ok(Pose {
        translations: section.floats(transforms().flat_map(|motion| motion.translation))?,
        rotations: section.floats(transforms().flat_map(|motion| motion.rotation))?,
        scales: section.floats(transforms().map(|motion| motion.scale))?,
    })
}

fn pack_pose(section: &mut Section, frames: &[Vec<Motion>]) -> Result<PackedPose> {
    let mut bytes = Vec::new();
    let mut values = Vec::with_capacity(frames.len());
    for bone in 0..frames[0].len() {
        let flag_offset = bytes.len();
        bytes.push(0);
        for component in 0..8 {
            values.clear();
            values.extend(frames.iter().map(|frame| {
                let pose = frame[bone];
                match component {
                    0..=2 => pose.translation[component],
                    3..=6 => pose.rotation[component - 3],
                    _ => pose.scale,
                }
            }));
            let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
            for &value in &values {
                if !value.is_finite() {
                    return Err(KIT.invalid("non-finite clip component"));
                }
                min = min.min(value);
                max = max.max(value);
            }
            bytes.extend(min.to_le_bytes());
            let range = max - min;
            if range > 0.0 {
                bytes[flag_offset] |= 1 << component;
                bytes.extend(range.to_le_bytes());
                bytes.extend(values.iter().flat_map(|&value| {
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a sample bounded by the track range"
                    )]
                    let quantized = (((value - min) / range) * f32::from(u16::MAX)).round() as u16;
                    quantized.to_le_bytes()
                }));
            }
        }
    }
    Ok(PackedPose {
        length: bytes.len(),
        offset: section.view(bytes)?,
    })
}

fn fps(clip: &nm::Clip) -> f32 {
    if clip.frames.len() == 1 {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss, reason = "a bounded frame count")]
    let intervals = (clip.frames.len() - 1) as f32;
    intervals / clip.duration
}

fn track(
    section: &mut Section,
    clip: nm::Clip,
    rigs: &BTreeMap<&str, (usize, usize)>,
) -> Result<PoseTrack> {
    let &(skeleton_id, bones) = rigs
        .get(clip.skeleton.as_str())
        .ok_or_else(|| KIT.invalid(format!("unknown skeleton {}", clip.skeleton)))?;
    if clip.frames.is_empty() || clip.frames.iter().any(|frame| frame.len() != bones) {
        return Err(KIT.invalid(format!("clip does not pose {}", clip.skeleton)));
    }
    Ok(PoseTrack {
        skeleton_id,
        frames: clip.frames.len(),
        duration: clip.duration,
        fps: fps(&clip),
        additive: clip.additive,
        pose: pack_pose(section, &clip.frames)?,
        events: clip.events,
        secondary: clip
            .secondary
            .into_iter()
            .map(|child| track(section, child, rigs))
            .collect::<Result<_>>()?,
    })
}

pub(super) fn write_skeleton(
    section: &mut Section,
    names: &[String],
    parents: &[Option<usize>],
    bind: &[Motion],
) -> Result<Skeleton> {
    Ok(Skeleton {
        bones: names.to_vec(),
        parents: parents
            .iter()
            .map(|parent| parent.map_or(Ok(-1), i32::try_from))
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| KIT.invalid("bone index"))?,
        bind: write_pose(section, &[bind.to_vec()])?,
    })
}

/// A decoded class clip and its place in the kit.
pub(super) struct ClassClip {
    pub(super) class: PoseClass,
    pub(super) motion: Stance,
    pub(super) direction: Option<Direction>,
    pub(super) clip: nm::Clip,
}

/// The shared action clips apply to all weapon classes. Source class action
/// clips take precedence when present.
fn action_path(class: PoseClass, motion: Stance, name: &str) -> Option<String> {
    let path = match motion {
        Stance::Plant | Stance::PlantCrouch if class == PoseClass::Knife => "equipment/c4",
        Stance::Defuse => "shared/defuse",
        Stance::DefuseCrouch if class == PoseClass::Knife => "shared/defuse",
        Stance::Flashed | Stance::FlashedCrouch | Stance::Death if class == PoseClass::Knife => {
            "shared"
        }
        Stance::Jump | Stance::JumpCrouch | Stance::TurnLeft | Stance::TurnRight => {
            return Some(clip_path(class, name));
        }
        _ => return None,
    };
    Some(format!("{WORLD}{path}/{name}.vnmclip"))
}

/// Every class clip the kit holds, in kit order.
pub(super) fn class_clips(source: &Source) -> Result<Vec<ClassClip>> {
    let mut clips = Vec::new();
    for class in PoseClass::ALL {
        let stances = [(Stance::Idle, None), (Stance::IdleCrouch, None)];
        let gaits = Stance::GAITS
            .into_iter()
            .flat_map(|gait| Direction::ALL.map(|direction| (gait, Some(direction))));
        for (motion, direction) in stances.into_iter().chain(gaits) {
            let name = clip_name(class, motion, direction);
            clips.push(ClassClip {
                class,
                motion,
                direction,
                clip: nm::Clip::read(&source.read(&clip_path(class, &name))?)?,
            });
        }
        for motion in [
            Stance::Jump,
            Stance::JumpCrouch,
            Stance::TurnLeft,
            Stance::TurnRight,
            Stance::Plant,
            Stance::PlantCrouch,
            Stance::Defuse,
            Stance::DefuseCrouch,
            Stance::Flashed,
            Stance::FlashedCrouch,
            Stance::Death,
        ] {
            let name = clip_name(class, motion, None);
            let Some(path) = action_path(class, motion, &name) else {
                continue;
            };
            let clip = nm::Clip::read(&source.read(&path)?)?;
            let clip = if clip.additive {
                nm::Clip::read(&source.read(&format!("{path}+non_additive.vnmclip"))?)?
            } else {
                clip
            };
            clips.push(ClassClip {
                class,
                motion,
                direction: None,
                clip,
            });
        }
    }
    Ok(clips)
}

/// Read the standard character actions from the same folders as weapon grips.
/// The worldmodel graph references the fire names, and its gun variants and
/// CZ75 subgraph reference the stand and crouch reload names.
fn weapon_actions(
    source: &Source,
    weapons: &mut [Weapon],
    deltas: &BTreeMap<String, DeltaClips>,
) -> Result<BTreeMap<String, nm::Clip>> {
    let mut actions = BTreeMap::new();
    let mut read = |folder: &str, name: String, additive: bool| -> Result<Option<String>> {
        let path = format!("{folder}/{name}.vnmclip");
        if source.package.entry(&format!("{path}_c"))?.is_none() {
            return Ok(None);
        }
        if let Entry::Vacant(entry) = actions.entry(name.clone()) {
            let clip = nm::Clip::read(&source.read(&path)?)
                .map_err(|error| KIT.invalid(format!("{path}: {error}")))?;
            if clip.additive != additive {
                return Err(KIT.invalid(format!("{path}: unexpected animation type")));
            }
            entry.insert(clip);
        }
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
        weapon.fire = read(folder, fire, true)?;

        let crouch = if name == "mac10" {
            "reload__crouch_mac10".to_owned()
        } else {
            format!("reload_crouch_{name}")
        };
        let stand = read(folder, format!("reload_{name}"), false)?;
        weapon.reload = match (stand, read(folder, crouch, false)?) {
            (Some(stand), Some(crouch)) => Some(Reload { stand, crouch }),
            (None, None) => None,
            _ => return Err(KIT.invalid(format!("{folder}: incomplete reload pair"))),
        };
    }
    Ok(actions)
}

/// What a kit holds, decoded.
pub(super) struct KitInput {
    pub(super) rigs: Vec<(String, nm::Skeleton)>,
    pub(super) clips: Vec<ClassClip>,
    /// Name, then the standing and the crouched frame.
    pub(super) deltas: Vec<(String, [Vec<Motion>; 2])>,
    pub(super) actions: BTreeMap<String, nm::Clip>,
    pub(super) weapons: Vec<Weapon>,
}

fn read_clip(source: &Source, path: &str) -> Result<nm::Clip> {
    nm::Clip::read(&source.read(path)?).map_err(|error| KIT.invalid(format!("{path}: {error}")))
}

fn extend_actions(
    source: &Source,
    weapons: &mut [Weapon],
    deltas: &BTreeMap<String, DeltaClips>,
    actions: &mut BTreeMap<String, nm::Clip>,
) -> Result<()> {
    bind_viewmodel_actions(source, weapons)?;
    let mut include = |key: String, path: &str| -> Result<()> {
        if let Entry::Vacant(entry) = actions.entry(key) {
            entry.insert(read_clip(source, path)?);
        }
        Ok(())
    };
    for weapon in weapons {
        for path in weapon.viewmodel_actions.values() {
            include(path.clone(), path)?;
        }
        for (action, path) in world_action_paths(weapon, deltas) {
            if weapon.world_actions.contains_key(&action)
                || source.package.entry(&format!("{path}_c"))?.is_none()
            {
                continue;
            }
            include(path.clone(), &path)?;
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
            include(
                file.to_owned(),
                path.strip_suffix("_c").expect("compiled clip"),
            )?;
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

/// The kit of an installation.
pub(super) fn build(source: &Source) -> Result<Vec<u8>> {
    let skeleton = nm::Skeleton::read(&source.read(SKELETON)?)?;
    let bones = skeleton.names.len();
    let delta_clips = package_deltas(source.package);
    let mut weapons = weapon_table(&*source.schema()?, &delta_clips);
    let mut actions = weapon_actions(source, &mut weapons, &delta_clips)?;
    extend_actions(source, &mut weapons, &delta_clips, &mut actions)?;
    let clips = class_clips(source)?;
    let viewmodel = nm::Skeleton::read(&source.read(VIEWMODEL)?)?;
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
            .filter_map(|path| {
                (path.starts_with("animation/skeletons/weapons/") && path.ends_with(".vnmskel_c"))
                    .then(|| path.strip_suffix("_c").expect("compiled skeleton"))
            }),
    );
    let mut rigs = vec![
        (SKELETON.to_owned(), skeleton),
        (VIEWMODEL.to_owned(), viewmodel),
    ];
    for path in extra_rigs
        .into_iter()
        .filter(|&path| path != SKELETON && path != VIEWMODEL)
    {
        rigs.push((path.to_owned(), nm::Skeleton::read(&source.read(path)?)?));
    }
    let deltas = delta_clips
        .iter()
        .map(|(name, clips)| {
            let [stand, crouch] =
                [&clips.stand, &clips.crouch].map(|path| -> Result<Vec<Motion>> {
                    let clip = nm::Clip::read(&source.read(path)?)?;
                    match clip.frames.into_iter().next() {
                        Some(frame) if clip.additive && frame.len() == bones => Ok(frame),
                        _ => Err(KIT.invalid(format!("{path} is not an additive frame"))),
                    }
                });
            Ok((name.clone(), [stand?, crouch?]))
        })
        .collect::<Result<_>>()?;
    encode(KitInput {
        clips,
        rigs,
        deltas,
        actions,
        weapons,
    })
}

pub(super) fn encode(input: KitInput) -> Result<Vec<u8>> {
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
        .map(|(id, (path, skeleton))| (path.as_str(), (id, skeleton.names.len())))
        .collect::<BTreeMap<_, _>>();
    let mut section = Section::new(KIT, 8 << 20, KIT.limit);
    let skeletons = rigs
        .iter()
        .map(|(path, skeleton)| {
            let secondary_mounts = skeleton
                .secondary_mounts
                .iter()
                .filter_map(|(child, bone)| {
                    let &(id, _) = rig_ids.get(child.as_str())?;
                    if bone.is_empty() {
                        return None;
                    }
                    Some(skeleton.bone(bone).map(|index| (id, index)).ok_or_else(|| {
                        KIT.invalid(format!("{path}: unknown mounting bone {bone}"))
                    }))
                })
                .collect::<Result<_>>()?;
            Ok(KitSkeleton {
                path: path.clone(),
                skeleton: write_skeleton(
                    &mut section,
                    &skeleton.names,
                    &skeleton.parents,
                    &skeleton.bind,
                )?,
                secondary_mounts,
            })
        })
        .collect::<Result<_>>()?;
    let mut clips = Vec::new();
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
            return Err(KIT.invalid(format!("{name} does not pose the skeleton")));
        }
        let frames = clip.frames.len();
        let fps = fps(&clip);
        let speed = match direction {
            Some(_) => Some(
                planted_speed(skeleton, &clip)
                    .ok_or_else(|| KIT.invalid(format!("{name} never plants a foot")))?,
            ),
            None => None,
        };
        clips.push(Clip {
            name,
            class,
            motion,
            direction,
            frames,
            duration: clip.duration,
            fps,
            speed,
            pose: write_pose(&mut section, &clip.frames)?,
            events: clip.events,
            secondary: clip
                .secondary
                .into_iter()
                .map(|clip| track(&mut section, clip, &rig_ids))
                .collect::<Result<_>>()?,
        });
    }
    let mut deltas = Vec::new();
    for (name, [stand, crouch]) in delta_frames {
        deltas.push(Delta {
            name,
            stand: write_pose(&mut section, &[stand])?,
            crouch: write_pose(&mut section, &[crouch])?,
        });
    }
    let action_clips = actions
        .into_iter()
        .map(|(name, clip)| {
            Ok(ActionClip {
                name,
                track: track(&mut section, clip, &rig_ids)?,
            })
        })
        .collect::<Result<_>>()?;
    let manifest = Kit {
        skeletons,
        clips,
        deltas,
        action_clips,
        weapons,
    };
    KIT.seal(&manifest, section.bytes, KIT.limit)
}
