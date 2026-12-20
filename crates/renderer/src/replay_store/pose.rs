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
const LAYERS: u8 = 1 << 7;
const LAYERS_ADDITIVE: u8 = 1 << 5;
const LAYERS_BODY_YAW: u8 = 1 << 6;
const LAYERS_FIRE: u8 = 1 << 7;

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
    pub(super) upper_body_len: u8,
    pub(super) jump_len: u8,
    pub(super) flinch_len: u8,
    pub(super) velocity: Option<[f32; 3]>,
    pub(super) body_yaw: Option<f32>,
    pub(super) aim: Option<RenderAim>,
    pub(super) fire: Option<CompactPoseSample>,
}

impl CompactPose {
    pub(super) fn materialize(
        self,
        strings: &[String],
        arena: &[CompactPoseSample],
    ) -> RenderPoseFrame {
        let mut offset = self.samples_start as usize;
        let mut materialize = |length: u8| {
            let start = offset;
            offset += usize::from(length);
            arena[start..offset]
                .iter()
                .map(|s| s.materialize(strings))
                .collect()
        };
        RenderPoseFrame {
            samples: materialize(self.samples_len),
            upper_body: materialize(self.upper_body_len),
            jump: materialize(self.jump_len),
            flinch: materialize(self.flinch_len),
            velocity: self.velocity,
            body_yaw: self.body_yaw,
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
const FLAG_JUMP: u8 = 4;
const FLAG_FLINCH: u8 = 8;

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
                } else if clip.starts_with("jump_additive_") {
                    FLAG_VALID_CLIP | FLAG_JUMP
                } else if clip.starts_with("flinch_") {
                    FLAG_VALID_CLIP | FLAG_FLINCH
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
    fn matches_layer(&self, sample: CompactPoseSample, flag: u8) -> bool {
        // read_sample has already validated the clip index.
        self.flags[usize::from(sample.clip)] & flag != 0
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

/// Reads locomotion and weapon layers into adjacent slices of one sample arena.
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
            crouch: reader.u8()?,
        })
    } else {
        None
    };
    let layers = if header & LAYERS != 0 {
        let flags = reader.u8()?;
        require(flags != 0, "empty pose layers")?;
        flags
    } else {
        0
    };
    let upper_body_len = layers & COUNT_MASK;
    let mut read_layer = |reader: &mut Reader<'_>, length: u8, flag: u8| -> Result<()> {
        require(
            usize::from(length) <= MAX_POSE_SAMPLES,
            "pose layer sample count",
        )?;
        let mut remaining = u16::MAX;
        for _ in 0..length {
            let sample = read_sample(reader, string_flags)?;
            require(string_flags.matches_layer(sample, flag), "pose layer clip")?;
            require(sample.weight <= remaining, "pose layer weight")?;
            remaining -= sample.weight;
            arena.push(sample);
        }
        Ok(())
    };
    read_layer(reader, upper_body_len, FLAG_VALID_CLIP)?;
    let (jump_len, flinch_len) = if layers & LAYERS_ADDITIVE != 0 {
        let jump = reader.u8()?;
        read_layer(reader, jump, FLAG_JUMP)?;
        let flinch = reader.u8()?;
        read_layer(reader, flinch, FLAG_FLINCH)?;
        require(jump != 0 || flinch != 0, "empty additive layers")?;
        (jump, flinch)
    } else {
        (0, 0)
    };
    let body_yaw = reader.optional(layers & LAYERS_BODY_YAW != 0, |reader| {
        let yaw = reader.angle()?;
        require(yaw.abs() <= 180.0, "pose body yaw")?;
        Ok(yaw)
    })?;
    let fire = if layers & LAYERS_FIRE != 0 {
        let shot = read_sample(reader, string_flags)?;
        require(
            string_flags.matches_layer(shot, FLAG_VALID_FIRE_CLIP),
            "pose fire clip",
        )?;
        Some(shot)
    } else {
        None
    };
    Ok(Some(CompactPose {
        samples_start,
        samples_len: count as u8,
        upper_body_len,
        jump_len,
        flinch_len,
        velocity,
        body_yaw,
        aim,
        fire,
    }))
}
