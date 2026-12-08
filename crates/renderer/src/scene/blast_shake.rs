//! HE grenade blast camera screen-shake.
//!
//! The shake is a pure function of the current eye position and the snapshot's recent HE
//! detonation events, so backward seeks and round changes reset it with no stored state.

use glam::Vec3;

use super::world_types::RenderCombatEvent;
use crate::{camera::source_to_world, fx_gpu::GrenadeKind};

/// Distance (u) beyond which an HE detonation no longer shakes the camera.
pub const HE_SHAKE_RADIUS: f32 = 550.0;
/// Seconds an HE shake impulse lasts.
pub const HE_SHAKE_DURATION_SEC: f32 = 1.1;
/// Peak angular shake (radians, ~2.6 deg) at point-blank range.
const HE_SHAKE_PEAK_RAD: f32 = 0.045;
/// Exponential decay rate (1/s) of the shake impulse.
const HE_SHAKE_DECAY: f32 = 4.2;
/// Dominant shake frequency (Hz).
const HE_SHAKE_FREQ_HZ: f32 = 19.0;

/// Proximity-attenuated, exponentially decaying shake envelope in `0..=1`.
#[must_use]
pub fn he_shake_envelope(distance: f32, age_sec: f32) -> f32 {
    if !(0.0..HE_SHAKE_DURATION_SEC).contains(&age_sec) || distance >= HE_SHAKE_RADIUS {
        return 0.0;
    }
    let proximity = 1.0 - distance.max(0.0) / HE_SHAKE_RADIUS;
    let tail = 1.0 - (age_sec / HE_SHAKE_DURATION_SEC).powi(4);
    proximity * proximity * (-HE_SHAKE_DECAY * age_sec).exp() * tail
}

/// Summed `(pitch, yaw, roll)` shake angles (radians) for every HE detonation still shaking
/// the camera at `tick`. Events in the future (backward seek) contribute nothing.
#[must_use]
pub fn he_blast_shake_angles(
    eye_world: Vec3,
    events: &[RenderCombatEvent],
    tick: f64,
    tick_rate: f64,
) -> Vec3 {
    let rate = tick_rate.max(1.0);
    let mut angles = Vec3::ZERO;
    for ev in events {
        let RenderCombatEvent::GrenadeDetonate {
            tick: ev_tick,
            grenade,
            position,
            ..
        } = ev
        else {
            continue;
        };
        if GrenadeKind::from_name(grenade) != GrenadeKind::HeGrenade {
            continue;
        }
        let age = ((tick - *ev_tick) / rate) as f32;
        let dist = (source_to_world(*position) - eye_world).length();
        let env = he_shake_envelope(dist, age);
        if env <= 0.0 {
            continue;
        }
        let phase = (*ev_tick as f32 * 0.618).fract() * std::f32::consts::TAU;
        let w = age * HE_SHAKE_FREQ_HZ * std::f32::consts::TAU;
        angles += Vec3::new(
            (w + phase).sin(),
            (w * 1.37 + phase * 1.9).sin() * 0.8,
            (w * 0.71 + phase * 0.5).sin() * 0.5,
        ) * (env * HE_SHAKE_PEAK_RAD);
    }
    angles.clamp(Vec3::splat(-0.12), Vec3::splat(0.12))
}
