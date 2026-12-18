//! Timeline time for exposure adaptation. UI redraws must never advance a paused shot.
use super::jitter::{HistoryKey, is_camera_cut};
use glam::Vec3;

#[derive(Clone, Copy)]
pub(super) struct ExposureView {
    pub key: HistoryKey,
    pub up: Vec3,
    pub fov: f32,
    pub tick: f64,
}

impl ExposureView {
    /// A cut or a newly framed paused shot has no usable luminance history.
    pub(super) fn elapsed(self, previous: Option<Self>, tick_rate: f64) -> Option<f32> {
        let prev = previous?;
        let elapsed = (self.tick - prev.tick) / tick_rate.max(1.0);
        if !(0.0..=0.25).contains(&elapsed)
            || is_camera_cut(Some(&prev.key), &self.key)
            || (elapsed == 0.0
                && (self.key != prev.key || self.up != prev.up || self.fov != prev.fov))
        {
            return None;
        }
        Some(elapsed as f32)
    }
}

/// Recording sets host_framerate to the demo tick rate, seeks up to 256
/// ticks early and arms the authored camera eight ticks after the seek.
/// Spectator POV has a shorter lead-in. The histogram uses a 64 Hz clock.
pub(super) fn pre_roll_frames(tick: f64, rate: f64, pov: bool) -> u32 {
    let lead = (tick - 1.0).max(0.0);
    let frames = if pov {
        lead.min(128.0)
    } else {
        (lead.min(256.0) - 8.0).max(0.0)
    };
    (frames * 64.0 / rate.max(1.0)).round().min(256.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_uses_the_shot_clock_and_restarts_at_a_seek_or_cut() {
        let old = ExposureView {
            key: HistoryKey {
                eye: Vec3::ZERO,
                forward: Vec3::X,
                dims: [1920, 1080, 1920, 1080],
                map_generation: 1,
                view_tag: 2,
            },
            up: Vec3::Y,
            fov: 1.2,
            tick: 500.0,
        };
        let elapsed = |view: ExposureView| view.elapsed(Some(old), 64.0);
        assert_eq!(old.elapsed(None, 64.0), None);
        assert_eq!(elapsed(old), Some(0.0));
        assert_eq!(
            elapsed(ExposureView { tick: 501.5, ..old }),
            Some(1.5 / 64.0)
        );
        assert_eq!(elapsed(ExposureView { tick: 620.0, ..old }), None);
        assert_eq!(elapsed(ExposureView { tick: 499.0, ..old }), None);
        assert_eq!(elapsed(ExposureView { fov: 0.9, ..old }), None);
        assert_eq!(pre_roll_frames(500.0, 64.0, false), 248);
        assert_eq!(pre_roll_frames(500.0, 64.0, true), 128);
        assert_eq!(pre_roll_frames(2.0, 64.0, false), 0);
    }
}
