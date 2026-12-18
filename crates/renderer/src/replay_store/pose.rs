use crate::{RenderAim, RenderPoseFrame, RenderPoseSample};

use super::{
    Result,
    wire::{Reader, require},
};

const MAX_POSE_SAMPLES: usize = 16;
const MAX_POSE_CLIP: usize = 96;
const COUNT_MASK: u8 = 0x1f;
const VELOCITY: u8 = 1 << 5;
const AIM: u8 = 1 << 6;
const FIRE: u8 = 1 << 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CompactPoseSample {
    pub(super) clip: u16,
    pub(super) phase: u16,
    pub(super) weight: u16,
}

impl CompactPoseSample {
    fn materialize(self, strings: &[String]) -> RenderPoseSample {
        RenderPoseSample {
            clip: strings[usize::from(self.clip)].clone(),
            phase: self.phase,
            weight: self.weight,
        }
    }
}

/// Compact pose stored per player frame without per-record heap allocations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CompactPose {
    pub(super) samples_start: u32,
    pub(super) samples_len: u8,
    pub(super) velocity: Option<[f32; 3]>,
    pub(super) aim: Option<RenderAim>,
    pub(super) fire: Option<CompactPoseSample>,
}

impl CompactPose {
    pub(super) fn materialize(
        self,
        strings: &[String],
        arena: &[CompactPoseSample],
    ) -> RenderPoseFrame {
        let start = self.samples_start as usize;
        let end = start + usize::from(self.samples_len);
        let samples = arena[start..end]
            .iter()
            .map(|sample| sample.materialize(strings))
            .collect();
        RenderPoseFrame {
            samples,
            velocity: self.velocity,
            aim: self.aim,
            fire: self.fire.map(|sample| sample.materialize(strings)),
        }
    }
}

/// Precomputed per-string validation flags so pose decode checks each string once instead of
/// scanning every byte across hundreds of thousands of player records.
pub(super) struct PoseStringFlags {
    flags: Vec<u8>,
}

const FLAG_VALID_CLIP: u8 = 1;
const FLAG_VALID_FIRE_CLIP: u8 = 2;

impl PoseStringFlags {
    pub(super) fn build(strings: &[String]) -> Self {
        let flags = strings
            .iter()
            .map(|clip| {
                let valid = (1..=MAX_POSE_CLIP).contains(&clip.len())
                    && clip
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
                if !valid {
                    0
                } else if clip.starts_with("shoot_") {
                    FLAG_VALID_CLIP | FLAG_VALID_FIRE_CLIP
                } else {
                    FLAG_VALID_CLIP
                }
            })
            .collect();
        Self { flags }
    }

    #[inline]
    fn is_valid_clip(&self, index: u16) -> bool {
        self.flags
            .get(usize::from(index))
            .is_some_and(|&f| f & FLAG_VALID_CLIP != 0)
    }

    #[inline]
    fn is_valid_fire_clip(&self, index: u16) -> bool {
        self.flags
            .get(usize::from(index))
            .is_some_and(|&f| f & FLAG_VALID_FIRE_CLIP != 0)
    }
}

#[inline]
fn read_sample(
    reader: &mut Reader<'_>,
    string_flags: &PoseStringFlags,
) -> Result<CompactPoseSample> {
    let clip = reader.u16()?;
    require(usize::from(clip) < string_flags.flags.len(), "string index")?;
    let phase = reader.u16()?;
    let weight = reader.u16()?;
    require(
        weight != 0 && string_flags.is_valid_clip(clip),
        "pose sample",
    )?;
    Ok(CompactPoseSample {
        clip,
        phase,
        weight,
    })
}

/// Reads the pose that ends a player record: a u8 header (low five bits are
/// the sample count, 0 alone means absent; bit 5 velocity, bit 6 AimCS,
/// bit 7 shooting clip), the samples, then each present optional part.
pub(super) fn read_pose(
    reader: &mut Reader<'_>,
    string_flags: &PoseStringFlags,
    arena: &mut Vec<CompactPoseSample>,
) -> Result<Option<CompactPose>> {
    let header = reader.u8()?;
    if header == 0 {
        return Ok(None);
    }
    let count = usize::from(header & COUNT_MASK);
    require((1..=MAX_POSE_SAMPLES).contains(&count), "pose sample count")?;
    let samples_start = u32::try_from(arena.len()).expect("pose sample arena fits u32");
    for _ in 0..count {
        arena.push(read_sample(reader, string_flags)?);
    }
    let velocity = if header & VELOCITY != 0 {
        Some([
            f32::from(reader.i16()?) / 16.0,
            f32::from(reader.i16()?) / 16.0,
            f32::from(reader.i16()?) / 16.0,
        ])
    } else {
        None
    };
    let aim = if header & AIM != 0 {
        Some(RenderAim {
            yaw: reader.u16()?,
            pitch: reader.u16()?,
            weapon_drop: reader.u8()?,
        })
    } else {
        None
    };
    let fire = if header & FIRE != 0 {
        let shot = read_sample(reader, string_flags)?;
        require(string_flags.is_valid_fire_clip(shot.clip), "pose fire clip")?;
        Some(shot)
    } else {
        None
    };
    Ok(Some(CompactPose {
        samples_start,
        samples_len: count as u8,
        velocity,
        aim,
        fire,
    }))
}
