use crate::{RenderAim, RenderPoseFrame, RenderPoseSample};

use super::{
    Result,
    frames::string,
    wire::{Reader, require},
};

const MAX_POSE_SAMPLES: usize = 16;
const MAX_POSE_CLIP: usize = 96;
const COUNT_MASK: u8 = 0x1f;
const VELOCITY: u8 = 1 << 5;
const AIM: u8 = 1 << 6;
const FIRE: u8 = 1 << 7;

fn read_sample(reader: &mut Reader<'_>, strings: &[String]) -> Result<RenderPoseSample> {
    let clip = string(strings, reader.u16()?)?;
    let phase = reader.u16()?;
    let weight = reader.u16()?;
    require(
        weight != 0
            && (1..=MAX_POSE_CLIP).contains(&clip.len())
            && clip
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
        "pose sample",
    )?;
    Ok(RenderPoseSample {
        clip: clip.to_owned(),
        phase,
        weight,
    })
}

/// Reads the pose that ends a player record: a u8 header (low five bits are
/// the sample count, 0 alone means absent; bit 5 velocity, bit 6 AimCS,
/// bit 7 shooting clip), the samples, then each present optional part.
pub(super) fn read_pose(
    reader: &mut Reader<'_>,
    strings: &[String],
) -> Result<Option<RenderPoseFrame>> {
    let header = reader.u8()?;
    if header == 0 {
        return Ok(None);
    }
    let count = usize::from(header & COUNT_MASK);
    require((1..=MAX_POSE_SAMPLES).contains(&count), "pose sample count")?;
    let samples = (0..count)
        .map(|_| read_sample(reader, strings))
        .collect::<Result<Vec<_>>>()?;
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
        let shot = read_sample(reader, strings)?;
        require(shot.clip.starts_with("shoot_"), "pose fire clip")?;
        Some(shot)
    } else {
        None
    };
    Ok(Some(RenderPoseFrame {
        samples,
        velocity,
        aim,
        fire,
    }))
}
