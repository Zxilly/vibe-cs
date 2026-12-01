//! The player kit: the animation skeleton, the class clips, the weapon deltas
//! and the weapon table, encoded as [`format::KIT`](super::format::KIT).
use super::{
    Source,
    format::{
        Clip, Delta, Direction, KIT, Kit, Motion as Stance, Pose, PoseClass, Skeleton, Weapon,
    },
    items::{WORLD, package_deltas, weapon_table},
    nm,
};
use crate::{
    Result,
    container::Section,
    map_render::pose::{Motion, world},
};

pub(super) const SKELETON: &str = "animation/skeletons/characters/worldmodel.vnmskel";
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

/// What a kit holds, decoded.
pub(super) struct KitInput {
    pub(super) skeleton: nm::Skeleton,
    pub(super) clips: Vec<ClassClip>,
    /// Name, then the standing and the crouched frame.
    pub(super) deltas: Vec<(String, [Vec<Motion>; 2])>,
    pub(super) weapons: Vec<Weapon>,
}

/// The kit of an installation.
pub(super) fn build(source: &Source) -> Result<Vec<u8>> {
    let skeleton = nm::Skeleton::read(&source.read(SKELETON)?)?;
    let bones = skeleton.names.len();
    let delta_clips = package_deltas(source.package);
    let weapons = weapon_table(&*source.schema()?, &delta_clips);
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
        clips: class_clips(source)?,
        skeleton,
        deltas,
        weapons,
    })
}

pub(super) fn encode(input: KitInput) -> Result<Vec<u8>> {
    let KitInput {
        skeleton,
        clips: class_clips,
        deltas: delta_frames,
        weapons,
    } = input;
    let bones = skeleton.names.len();
    let mut section = Section::new(KIT, 8 << 20, KIT.limit);
    let manifest_skeleton = write_skeleton(
        &mut section,
        &skeleton.names,
        &skeleton.parents,
        &skeleton.bind,
    )?;
    let mut clips = Vec::new();
    for ClassClip {
        class,
        motion,
        direction,
        clip,
    } in class_clips
    {
        let name = clip_name(class, motion, direction);
        if clip.additive || clip.frames.iter().any(|frame| frame.len() != bones) {
            return Err(KIT.invalid(format!("{name} does not pose the skeleton")));
        }
        let frames = clip.frames.len();
        #[allow(clippy::cast_precision_loss, reason = "a frame count")]
        let fps = if frames > 1 && clip.duration > 0.0 {
            (frames - 1) as f32 / clip.duration
        } else {
            0.0
        };
        let speed = match direction {
            Some(_) => Some(
                planted_speed(&skeleton, &clip)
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
    let manifest = Kit {
        skeleton: manifest_skeleton,
        clips,
        deltas,
        weapons,
    };
    KIT.seal(&manifest, section.bytes, KIT.limit)
}
