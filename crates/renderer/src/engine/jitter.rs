//! FSR 3 Halton(2, 3) sub-pixel camera jitter, unjittered matrix history, and camera-cut detection.

use glam::{Mat4, Vec3};

use crate::{camera::CameraMatrices, post_gpu::Fsr3Frame};

/// Eye translation (world units) treated as a camera cut.
pub(crate) const CUT_EYE_DELTA: f32 = 256.0;
/// Minimum view-direction dot product before a rotation counts as a cut.
pub(crate) const CUT_MIN_DIR_DOT: f32 = 0.7;

/// Radical inverse of `index` in `base` (Halton low-discrepancy sequence), in `[0, 1)`.
#[must_use]
pub(crate) fn halton(mut index: u32, base: u32) -> f32 {
    let mut f = 1.0_f32;
    let mut r = 0.0_f32;
    while index > 0 {
        f /= base as f32;
        r += f * (index % base) as f32;
        index /= base;
    }
    r
}

/// Adaptive jitter phase count `ceil(8 * ratio^2)` clamped to `[8, 32]`.
#[must_use]
pub(crate) fn jitter_phase_count(ratio: f32) -> u32 {
    ((8.0 * ratio * ratio).ceil() as u32).clamp(8, 32)
}

/// Sub-pixel jitter offset (render pixels, `[-0.5, 0.5]`) for `frame_index`.
#[must_use]
pub(crate) fn jitter_offset(frame_index: u32, phase_count: u32) -> [f32; 2] {
    let i = frame_index % phase_count.max(1) + 1;
    [halton(i, 2) - 0.5, halton(i, 3) - 0.5]
}

/// Applies a jitter of `(jx, jy)` render pixels (+x right, +y down) to a projection matrix.
///
/// Implemented as an NDC pre-translation so it is exact for any (RH/LH, perspective/ortho)
/// projection: `ndc.x += 2 jx / w`, `ndc.y -= 2 jy / h`.
#[must_use]
pub(crate) fn jitter_projection(
    proj: Mat4,
    jitter: [f32; 2],
    render_w: u32,
    render_h: u32,
) -> Mat4 {
    let dx = 2.0 * jitter[0] / render_w.max(1) as f32;
    let dy = -2.0 * jitter[1] / render_h.max(1) as f32;
    Mat4::from_translation(Vec3::new(dx, dy, 0.0)) * proj
}

/// Inputs that define temporal continuity between two frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HistoryKey {
    pub eye: Vec3,
    pub forward: Vec3,
    /// `[render_w, render_h, output_w, output_h]`.
    pub dims: [u32; 4],
    pub map_generation: u64,
    /// Camera mode / POV subject discriminant; any change is a cut.
    pub view_tag: u64,
}

/// True when history must be discarded between `prev` and `cur`.
#[must_use]
pub(crate) fn is_camera_cut(prev: Option<&HistoryKey>, cur: &HistoryKey) -> bool {
    let Some(prev) = prev else { return true };
    prev.dims != cur.dims
        || prev.map_generation != cur.map_generation
        || prev.view_tag != cur.view_tag
        || prev.eye.distance(cur.eye) > CUT_EYE_DELTA
        || prev
            .forward
            .normalize_or_zero()
            .dot(cur.forward.normalize_or_zero())
            < CUT_MIN_DIR_DOT
}

/// Per-viewport FSR 3 temporal state (frame index, previous unjittered view-projection, cut key).
#[derive(Debug, Default)]
pub(crate) struct TemporalHistory {
    pub frame_index: u32,
    prev_key: Option<HistoryKey>,
    prev_unjittered_vp: Option<Mat4>,
    force_reset: bool,
    /// Frame description for the post stack (set by [`TemporalHistory::begin_frame`]).
    pub current: Option<Fsr3Frame>,
}

impl TemporalHistory {
    /// Drops history entirely (FSR 3 disabled).
    pub(crate) fn clear(&mut self) {
        self.prev_key = None;
        self.prev_unjittered_vp = None;
        self.current = None;
    }

    /// Forces the next [`Self::begin_frame`] to discard history.
    pub(crate) fn request_reset(&mut self) {
        self.force_reset = true;
    }

    /// Advances one frame: detects cuts, picks the jitter phase, and jitters `cam` in place.
    pub(crate) fn begin_frame(
        &mut self,
        cam: &mut CameraMatrices,
        key: HistoryKey,
        viewport_px: [u32; 2],
        ratio: f32,
    ) -> Fsr3Frame {
        let reset = self.force_reset || is_camera_cut(self.prev_key.as_ref(), &key);
        self.force_reset = false;
        if reset {
            self.frame_index = 0;
        } else {
            self.frame_index = self.frame_index.wrapping_add(1);
        }
        let unjittered_vp = cam.view_proj;
        let prev_vp = if reset {
            unjittered_vp
        } else {
            self.prev_unjittered_vp.unwrap_or(unjittered_vp)
        };
        let jitter = jitter_offset(self.frame_index, jitter_phase_count(ratio));
        let unjittered_proj = cam.proj;
        cam.proj = jitter_projection(cam.proj, jitter, viewport_px[0], viewport_px[1]);
        cam.view_proj = cam.proj * cam.view;
        self.prev_key = Some(key);
        self.prev_unjittered_vp = Some(unjittered_vp);
        let frame = Fsr3Frame {
            jitter_px: jitter,
            proj: unjittered_proj,
            fov_y_rad: cam.fov_y_rad,
            unjittered_view_proj: unjittered_vp,
            prev_unjittered_view_proj: prev_vp,
            eye: key.eye,
            reset_history: reset,
            frame_index: self.frame_index,
        };
        self.current = Some(frame);
        frame
    }
}
