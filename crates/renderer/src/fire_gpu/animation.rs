use vibe_cs_source_assets::{NativeSpriteMotion, NativeSpriteSequence};

use crate::fx_gpu::{
    CardSample, motion_rects, motion_sequence, motion_uv, sample_blended_card,
    sample_sequence_frame,
};

/// The color and motion sheets use the same sequence id and playback
/// progress. Their timeline lengths and atlas packing can differ.
pub(super) struct FireSequence {
    base: NativeSpriteSequence,
    motion: Option<(NativeSpriteSequence, [f32; 2])>,
}

#[derive(Debug, Clone)]
pub struct FireFrame {
    pub(super) color: CardSample,
    pub(super) motion: [[f32; 4]; 2],
    pub(super) scale: [f32; 2],
}

impl FireSequence {
    pub(super) fn new(base: NativeSpriteSequence, motion: Option<&NativeSpriteMotion>) -> Self {
        let motion = motion.and_then(|m| {
            let seq = motion_sequence(&m.sheet.sequences, base.id)?;
            Some((seq.clone(), m.uv_scale))
        });
        Self { base, motion }
    }

    pub(super) fn sample(&self, progress: f32) -> FireFrame {
        let color = sample_blended_card(&self.base, progress);
        let mut frame = FireFrame {
            color,
            motion: [[0.; 4]; 2],
            scale: [0.; 2],
        };
        if frame.color.weight > 0.
            && let Some((seq, scale)) = &self.motion
        {
            frame.motion = motion_rects(seq, progress);
            frame.scale = *scale;
        }
        frame
    }

    pub(super) fn single(&self, progress: f32) -> FireFrame {
        FireFrame {
            color: CardSample::still(sample_sequence_frame(&self.base, progress)),
            motion: [[0.; 4]; 2],
            scale: [0.; 2],
        }
    }
}

impl FireFrame {
    /// Map the same point in the uncropped art into each packed tile.
    pub(super) fn coordinates(&self, uv: [f32; 2]) -> ([f32; 2], [f32; 4]) {
        let [left, top, right, bottom] = self.color.frame.uncropped;
        let x = (uv[0] - left) / (right - left);
        let y = (uv[1] - top) / (bottom - top);
        let at = |[u, v, end_u, end_v]: [f32; 4]| [u + (end_u - u) * x, v + (end_v - v) * y];
        (at(self.color.next), motion_uv(self.motion, [x, y]))
    }
}
