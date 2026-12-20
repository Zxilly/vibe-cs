//! CS2 sends the initial state of each impulse. It can remain unchanged for
//! minutes. Its age comes from the controller clock, not the last packet that
//! repeated the property. Bake the resulting curve once in the demo worker.
#![allow(
    clippy::float_cmp,
    reason = "packet transitions and zero sentinels require exact comparisons"
)]
use source2_demo::prelude::Entity;
use vibe_cs_domain::ReplayKickSample;

use super::{precise_angle, scalar, uint, vector};

const STEP: f64 = 1.0 / 128.0;
const MAX_AGE: f64 = 2.0;

#[derive(Default)]
pub(super) struct Impulse {
    aim: [f32; 2],
    velocity: [f32; 2],
    damage: [f32; 2],
    view: [f32; 3],
    // Seconds at the left edge of this packet. Negative ages are legitimate:
    // the game applies the base immediately and starts decay at the sub-tick.
    ages: [f64; 3],
    period: f64,
}

impl Impulse {
    pub(super) fn read(pawn: &Entity, clock: u32, rate: f64) -> Self {
        let age = |name: &str, ratio: Option<&str>| {
            let Some(base) = uint(pawn, name)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v != 0)
            else {
                return MAX_AGE;
            };
            let delta = f64::from(clock) / rate - f64::from(base) * STEP;
            if !(-2.0 / rate..MAX_AGE).contains(&delta) {
                return MAX_AGE;
            }
            let part = ratio
                .and_then(|n| scalar(pawn, n))
                .filter(|v| (0.0..=1.0).contains(v))
                .unwrap_or_default();
            delta - f64::from(part) / rate
        };
        let ages = [
            age(
                "m_pAimPunchServices.m_predictableBaseTick",
                Some("m_pAimPunchServices.m_predictableBaseTickInterpAmount"),
            ),
            age("m_pAimPunchServices.m_unpredictableBaseTick", None),
            age(
                "m_pCameraServices.m_nCsViewPunchAngleTick",
                Some("m_pCameraServices.m_flCsViewPunchAngleTickRatio"),
            ),
        ];
        let get = |idx: usize, name: &str| {
            if ages[idx] >= MAX_AGE {
                return [0.0; 2];
            }
            let [x, y, _] = vector(pawn, name).unwrap_or_default();
            [x, y]
        };
        Self {
            aim: get(0, "m_pAimPunchServices.m_predictableBaseAngle"),
            velocity: get(0, "m_pAimPunchServices.m_predictableBaseAngleVel"),
            damage: get(1, "m_pAimPunchServices.m_unpredictableBaseAngle"),
            view: if ages[2] < MAX_AGE {
                vector(pawn, "m_pCameraServices.m_vecCsViewPunchAngle")
                    .unwrap_or_default()
                    .map(precise_angle)
            } else {
                [0.0; 3]
            },
            ages,
            period: 1.0 / rate,
        }
    }

    pub(super) fn active(&self) -> bool {
        (self.ages[0] < MAX_AGE && (self.aim != [0.0; 2] || self.velocity != [0.0; 2]))
            || (self.ages[1] < MAX_AGE && self.damage != [0.0; 2])
            || (self.ages[2] < MAX_AGE && self.view != [0.0; 3])
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "bounded angular values are stored as f32 in the replay"
    )]
    pub(super) fn at(&self, offset: u16) -> [f32; 5] {
        let elapsed = self.period * f64::from(offset) / 256.0;
        let [aim_age, damage_age, view_age] = self.ages.map(|v| (v + elapsed).max(0.0));
        let [pitch, yaw] = evolve(self.aim, self.velocity, aim_age);
        let [x, y] = evolve(self.damage, [0.0; 2], damage_age);
        let scale = (-18.0 * view_age).exp() as f32;
        let [vx, vy, vz] = self.view.map(|v| v * scale);
        [pitch + x, yaw + y, vx, vy, vz].map(|v| {
            if v.is_finite() && v.abs() >= 0.000_1 {
                v.clamp(-256.0, 255.992_19)
            } else {
                0.0
            }
        })
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "only fractions strictly within one tick are quantized"
    )]
    pub(super) fn sample_segment(&self, time: u16, keys: &mut Vec<ReplayKickSample>) {
        // At most seven extra points per tick. Subdivide at each onset as
        // well as at fixed quarter ticks to avoid smoothing over a shot.
        let mut points = [64, 128, 192, 256, 256, 256, 256];
        for (dst, age) in points[4..].iter_mut().zip(self.ages) {
            if age < 0.0 && -age < self.period {
                *dst = (-age / self.period * 256.0).round() as u16;
            }
        }
        points.sort_unstable();
        let mut previous = 0;
        for offset in points {
            if offset == previous {
                continue;
            }
            previous = offset;
            let key = ReplayKickSample {
                time: time + offset,
                angles: self.at(offset),
            };
            // Thin flat/linear tails, retaining both sides of a discontinuity.
            if let [.., a, b] = keys.as_mut_slice()
                && a.time < b.time
                && b.time < key.time
                && a.time >= time
            {
                let t = f32::from(b.time - a.time) / f32::from(key.time - a.time);
                if (0..5).all(|i| {
                    (a.angles[i] + t * (key.angles[i] - a.angles[i]) - b.angles[i]).abs() < 0.000_8
                }) {
                    *b = key;
                    continue;
                }
            }
            keys.push(key);
        }
    }
}

// Aim punch has both radial drag and an independently decaying velocity.
// Integrate full simulation steps, then the remaining fractional step.
#[allow(
    clippy::cast_possible_truncation,
    reason = "bounded simulation timestep"
)]
fn evolve(mut pos: [f32; 2], mut vel: [f32; 2], mut seconds: f64) -> [f32; 2] {
    if seconds >= MAX_AGE {
        return [0.0; 2];
    }
    while seconds > 0.0 {
        if pos == [0.0; 2] && vel[0].abs().max(vel[1].abs()) < 0.000_1 {
            break;
        }
        let dt = seconds.min(STEP) as f32;
        let length = pos[0].hypot(pos[1]);
        let drag = if length > 0.0 {
            ((-8.0 * dt).exp() - 18.0 * dt / length).max(0.0)
        } else {
            0.0
        };
        let friction = (-4.5 * dt).exp();
        for i in 0..2 {
            let next = vel[i] * friction;
            pos[i] = pos[i] * drag + (vel[i] + next) * (0.5 * dt);
            vel[i] = next;
        }
        seconds -= STEP;
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spectator_recoil_matches_in_game_angle_and_settles() {
        // Recorded burst, between two shots. The view clock is half a tick
        // ahead of the aim impulse. cs2 applies 45% of 2x aim in the camera.
        let kick = Impulse {
            aim: [-0.09786, -0.05058],
            velocity: [-33.33891, 0.03715],
            view: [-1.35098, 0.25165, 0.0],
            ages: [2.646 / 64.0, MAX_AGE, 3.146 / 64.0],
            period: 1.0 / 64.0,
            ..Impulse::default()
        };
        let [x, y, p, q, _] = kick.at(0);
        assert!((0.9 * x + p + 1.05425).abs() < 0.003);
        assert!((0.9 * y + q - 0.10438).abs() < 0.003);
        let stale = Impulse {
            ages: [20.0; 3],
            ..kick
        };
        assert!(!stale.active());
        assert_eq!(stale.at(0), [0.0; 5]);
    }
    #[test]
    fn damage_starts_at_its_own_time_and_recenters_without_velocity() {
        let hit = Impulse {
            damage: [-0.320_674_4, 0.0],
            ages: [MAX_AGE, -0.5 / 64.0, MAX_AGE],
            period: 1.0 / 64.0,
            ..Impulse::default()
        };
        assert_eq!(hit.at(128)[0], hit.damage[0]);
        assert!((hit.at(252)[0] * 0.9 + 0.1498).abs() < 0.001);
        assert_eq!(hit.at(512)[0], 0.0);
    }
}
