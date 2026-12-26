//! Full in-memory CS2 Animgraph2 animation kit builder (`worldmodel.vnmskel`,
//! `viewmodel.vnmskel`, weapon rigs, all 3 pose classes with 8-direction gaits,
//! stances, and actions with planted-foot stride speeds, per-weapon stand/crouch
//! deltas, world and viewmodel action clips, clip events, and the weapon item table).

mod actions;

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;

use super::{
    Source,
    items::{DeltaClips, WORLD, package_deltas, weapon_table},
    kit_invalid, nm,
    types::{
        NativeAnimTransitionDurations, NativeAnimationKit, NativeBoneTransform, NativeClassClip,
        NativeDirection, NativeKitSkeleton, NativeMotion, NativePoseClass, NativePoseTrack,
        NativeWeaponDelta, NativeWeaponEntry,
    },
};
use crate::{
    Result,
    map_render::pose::{Motion, world},
};
pub(super) use actions::ClassClip;
use actions::{class_clips, extend_actions, used_rigs, weapon_actions};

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

fn build_track(clip: nm::Clip, rigs: &BTreeMap<&str, (usize, usize)>) -> Result<NativePoseTrack> {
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

/// What a kit holds, decoded.
pub(super) struct KitInput {
    pub(super) rigs: Vec<(String, nm::Skeleton)>,
    pub(super) clips: Vec<ClassClip>,
    /// Name, then the standing and the crouched frame.
    pub(super) deltas: Vec<(String, [Vec<Motion>; 2])>,
    pub(super) actions: BTreeMap<String, nm::Clip>,
    pub(super) weapons: Vec<NativeWeaponEntry>,
}

/// Loads the complete in-memory animation kit of an installation.
pub(super) fn build(source: &Source) -> Result<NativeAnimationKit> {
    let archive = source.package.archive()?;
    let skeleton = nm::Skeleton::read(&source.read(SKELETON)?)?;
    let bones = skeleton.names.len();
    let delta_clips = package_deltas(archive);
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
        archive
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

    let mut kit = assemble_kit(KitInput {
        rigs,
        clips,
        deltas: deltas?,
        actions,
        weapons,
    })?;
    if let Some(durations) =
        NativeAnimTransitionDurations::from_graph(&nm::read_world_graph(source)?)
    {
        kit.transition_durations = durations;
    }
    Ok(kit)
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
        transition_durations: NativeAnimTransitionDurations::default(),
    })
}
