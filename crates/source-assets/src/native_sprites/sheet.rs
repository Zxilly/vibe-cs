use std::collections::HashSet;

use crate::Result;

use super::{NativeSpriteFrame, NativeSpriteSequence, loader::invalid_texture};

const MAX_SEQUENCES: usize = 64;
const MAX_SEQUENCE_FRAMES: usize = 1024;
const MAX_FRAMES: usize = 4096;

fn positive(n: f32) -> bool {
    n.is_finite() && n > 0.0
}

/// Parses and validates a compiled Source 2 `SHEET` extra-data block.
///
/// All offsets are relative to their own field, including the three nested tables.
pub(crate) fn read_sequences(
    sheet: &[u8],
    images_per_frame: u32,
) -> Result<Vec<NativeSpriteSequence>> {
    let word = |at: usize| -> Result<u32> {
        let bytes = sheet
            .get(at..)
            .and_then(|b| b.first_chunk())
            .ok_or_else(|| invalid_texture("truncated sprite sheet"))?;
        Ok(u32::from_le_bytes(*bytes))
    };
    let number = |at| word(at).map(f32::from_bits);
    let offset = |field| -> Result<usize> {
        let relative = word(field)?.cast_signed();
        field
            .checked_add_signed(relative as isize)
            .filter(|at| *at < sheet.len())
            .ok_or_else(|| invalid_texture("sprite offset outside sheet"))
    };
    let table = |base: usize, count: usize, stride: usize| -> Result<_> {
        let end = base
            .checked_add(count * stride)
            .filter(|end| *end <= sheet.len())
            .ok_or_else(|| invalid_texture("sprite table outside sheet"))?;
        Ok((base..end).step_by(stride))
    };
    let count = word(4)? as usize;
    if !(1..=MAX_SEQUENCES).contains(&count) {
        return Err(invalid_texture("invalid sequence count"));
    }
    let mut sequences = Vec::with_capacity(count);
    let mut ids = HashSet::with_capacity(count);
    let mut total_frames = 0;
    for seq in table(offset(0)?, count, 32)? {
        let id = word(seq)?;
        let [clamp, _alpha_crop, no_color, no_alpha] = word(seq + 4)?.to_le_bytes();
        if clamp > 1 || no_color != 0 || no_alpha != 0 {
            return Err(invalid_texture("unsupported sprite sequence flags"));
        }
        let frame_count = word(seq + 12)? as usize;
        if !(1..=MAX_SEQUENCE_FRAMES).contains(&frame_count)
            || total_frames + frame_count > MAX_FRAMES
        {
            return Err(invalid_texture("invalid sprite frame count"));
        }
        total_frames += frame_count;
        let total_time = number(seq + 16)?;
        if !ids.insert(id) || !positive(total_time) {
            return Err(invalid_texture("invalid sprite sequence"));
        }
        let mut frames = Vec::with_capacity(frame_count);
        for frame in table(offset(seq + 8)?, frame_count, 12)? {
            if word(frame + 8)? != images_per_frame {
                return Err(invalid_texture(
                    "unexpected number of images in sprite frame",
                ));
            }
            let image = offset(frame + 4)?;
            // Later images are auxiliary texture inputs such as flow or normals.
            let _ = table(image, images_per_frame as usize, 32)?;
            let uv = |start| -> Result<[f32; 4]> {
                Ok([
                    number(start)?,
                    number(start + 4)?,
                    number(start + 8)?,
                    number(start + 12)?,
                ])
            };
            let parsed = NativeSpriteFrame {
                duration: number(frame)?,
                cropped: uv(image)?,
                uncropped: uv(image + 16)?,
            };
            validate_frame(&parsed)?;
            frames.push(parsed);
        }
        if !frames.iter().any(|frame| positive(frame.duration)) {
            return Err(invalid_texture("sprite sequence has no timed frames"));
        }
        sequences.push(NativeSpriteSequence {
            id,
            clamp: clamp != 0,
            total_time,
            frames,
        });
    }
    Ok(sequences)
}

fn validate_frame(frame: &NativeSpriteFrame) -> Result<()> {
    let [x, y, right, bottom] = frame.cropped;
    let [u, v, max_u, max_v] = frame.uncropped;
    // A point crop is a timed, fully transparent sprite frame.
    #[expect(
        clippy::float_cmp,
        reason = "coincident UV corners encode an empty frame"
    )]
    let empty = x == right && y == bottom;
    if !(frame.duration.is_finite()
        && frame.duration >= 0.0
        && frame.cropped.iter().all(|n| (0.0..=1.0).contains(n))
        && frame.uncropped.iter().all(|n| n.is_finite())
        && ((x < right && y < bottom) || empty)
        && u < max_u
        && v < max_v
        && u <= x
        && v <= y
        && max_u >= right
        && max_v >= bottom)
    {
        return Err(invalid_texture("invalid sprite frame"));
    }
    Ok(())
}
