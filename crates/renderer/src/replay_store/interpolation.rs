use crate::RenderPlayerState;

use super::{
    frames::{Frame, Player, ReplayFrames},
    lerp, lerp_angle, lerp_vec,
    supplements::Rounds,
};

pub(super) struct Bracket<'a> {
    pub(super) a: &'a Frame,
    pub(super) b: &'a Frame,
    pub(super) alpha: f64,
    pub(super) seconds: f64,
    before: Option<(&'a Frame, f64)>,
    after: Option<(&'a Frame, f64)>,
    player_seconds: f64,
}

impl<'a> Bracket<'a> {
    pub(super) fn new(replay: &'a ReplayFrames, rounds: &Rounds, tick: f64) -> Option<Self> {
        let index = replay.frame_index(tick);
        let a = replay.frames.get(index)?;
        let b = replay.frames.get(index + 1).unwrap_or(a);
        let round_a = rounds.index(f64::from(a.tick));
        let round_b = rounds.index(f64::from(b.tick));
        let span = f64::from(b.tick - a.tick);
        let alpha = if span > 0.0 {
            ((tick - f64::from(a.tick)) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let rate = replay.fidelity.tick_rate;
        let seconds = span / rate;
        let before = index
            .checked_sub(1)
            .map(|index| &replay.frames[index])
            .filter(|frame| rounds.index(f64::from(frame.tick)) == round_a)
            .map(|frame| (frame, f64::from(a.tick - frame.tick) / rate));
        let after = replay
            .frames
            .get(index + 2)
            .filter(|frame| rounds.index(f64::from(frame.tick)) == round_b)
            .map(|frame| (frame, f64::from(frame.tick - b.tick) / rate));
        Some(Self {
            a,
            b,
            alpha,
            seconds,
            before,
            after,
            player_seconds: if round_a == round_b { seconds } else { 0.0 },
        })
    }

    pub(super) fn player(&self, player: &Player, tick: f64, output: &mut RenderPlayerState) {
        let following = self.b.player(player.actor);
        let incoming = self
            .before
            .and_then(|(frame, seconds)| chord(frame.player(player.actor)?, player, seconds));
        let segment = following.and_then(|next| chord(player, next, self.player_seconds));
        let motion = player.motion;
        let alpha = self.alpha;

        output.position = player.position;
        output.velocity = incoming.unwrap_or_default().map(|axis| axis as f32);
        output.yaw = player.yaw;
        output.pitch = player.pitch;
        output.duck = player.duck;
        output.eye_offset_z = motion.eye_offset_z;
        output.aim_punch = motion.aim_punch;
        output.view_punch = motion.view_punch.unwrap_or_default();
        output.on_ground = motion.airborne() != Some(true);
        output.flash_capture_onset_tick = following
            .and_then(|next| next.motion.flash_onset)
            .map(f64::from)
            .filter(|&onset| onset > tick);

        if let (Some(next), Some(slope)) = (following, segment) {
            let dt = self.player_seconds;
            let left = incoming
                .zip(self.before)
                .map_or(slope, |(incoming, (_, before))| {
                    tangent(incoming, slope, dt / (before + dt))
                });
            let right = self
                .after
                .and_then(|(frame, after)| {
                    chord(next, frame.player(player.actor)?, after)
                        .map(|outgoing| tangent(slope, outgoing, after / (dt + after)))
                })
                .unwrap_or(slope);
            output.velocity = hermite_velocity(slope, left, right, alpha);
            output.position = lerp_vec(player.position, next.position, alpha);
            output.yaw = lerp_angle(player.yaw, next.yaw, alpha);
            output.pitch = lerp(player.pitch, next.pitch, alpha);
            output.duck = lerp(player.duck, next.duck, alpha);

            let target = next.motion;
            if let Some((eye, target_eye)) = motion.eye_offset_z.zip(target.eye_offset_z) {
                output.eye_offset_z = Some(lerp(eye, target_eye, alpha));
            }
            if motion.is_present()
                && target.is_present()
                && motion.weapon_entity == target.weapon_entity
            {
                output.aim_punch = std::array::from_fn(|axis| {
                    lerp(motion.aim_punch[axis], target.aim_punch[axis], alpha)
                });
            }
            if let Some((view, target_view)) = motion.view_punch.zip(target.view_punch) {
                output.view_punch = lerp_vec(view, target_view, alpha);
            }
            if alpha >= 0.5
                && let Some(airborne) = target.airborne()
            {
                output.on_ground = !airborne;
            }
        }
    }

    pub(super) fn projectile_ballistic(
        &self,
        cur: &super::frames::Projectile,
        next: &super::frames::Projectile,
    ) -> ([f32; 3], Option<[f32; 3]>) {
        // CS2 grenade gravity is 0.4 * sv_gravity (320 u/s^2 in Source Z-up). Apply exact
        // quadratic midpoint arc only during smooth airborne flight (zero endpoint error,
        // disabled across wall/floor bounce discontinuities).
        const GRENADE_GRAVITY_Z: f64 = 320.0;
        let mut pos = lerp_vec(cur.position, next.position, self.alpha);
        if self.seconds <= 1e-4 {
            return (pos, None);
        }
        let mut vel = std::array::from_fn(|axis| {
            ((f64::from(next.position[axis]) - f64::from(cur.position[axis])) / self.seconds)
                as f32
        });
        if cur.flying && next.flying && self.seconds <= 0.16 {
            let horiz_speed = vel[0].hypot(vel[1]);
            let mut smooth = horiz_speed > 20.0;
            let mut has_vertical_motion = vel[2].abs() > 5.0;
            if smooth
                && let Some((prev_frame, prev_dt)) = self.before
                && prev_dt > 1e-4
                && let Some(prev) = prev_frame.projectiles.iter().find(|p| p.id == cur.id)
            {
                let prev_vz = (f64::from(cur.position[2]) - f64::from(prev.position[2])) / prev_dt;
                if prev_vz.abs() > 5.0 {
                    has_vertical_motion = true;
                }
                if (f64::from(vel[2]) - prev_vz).abs() > 140.0 {
                    smooth = false;
                }
            }
            if smooth
                && let Some((after_frame, after_dt)) = self.after
                && after_dt > 1e-4
                && let Some(after) = after_frame.projectiles.iter().find(|p| p.id == cur.id)
            {
                let next_vz = (f64::from(after.position[2]) - f64::from(next.position[2])) / after_dt;
                if next_vz.abs() > 5.0 {
                    has_vertical_motion = true;
                }
                if (next_vz - f64::from(vel[2])).abs() > 140.0 {
                    smooth = false;
                }
            }
            if smooth && has_vertical_motion {
                let dt = self.seconds;
                let a = self.alpha;
                pos[2] = (f64::from(pos[2]) + 0.5 * GRENADE_GRAVITY_Z * dt * dt * a * (1.0 - a)) as f32;
                vel[2] = (f64::from(vel[2]) + 0.5 * GRENADE_GRAVITY_Z * dt * (1.0 - 2.0 * a)) as f32;
            }
        }
        (pos, Some(vel))
    }
}

fn chord(a: &Player, b: &Player, seconds: f64) -> Option<[f64; 3]> {
    if !a.alive
        || !b.alive
        || seconds <= 0.0
        || seconds > 1.0
        || a.motion
            .pawn_entity
            .zip(b.motion.pawn_entity)
            .is_some_and(|(a, b)| a != b)
    {
        return None;
    }
    let delta: [f64; 3] =
        std::array::from_fn(|axis| f64::from(b.position[axis]) - f64::from(a.position[axis]));
    (delta.iter().map(|axis| axis * axis).sum::<f64>() <= 512.0 * 512.0)
        .then(|| delta.map(|axis| axis / seconds))
}

fn tangent(a: [f64; 3], b: [f64; 3], alpha: f64) -> [f64; 3] {
    std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * alpha)
}

/// Derivative of the time-weighted Hermite segment, in Source units per second.
fn hermite_velocity(slope: [f64; 3], left: [f64; 3], right: [f64; 3], alpha: f64) -> [f32; 3] {
    let square = alpha * alpha;
    let segment_weight = 6.0 * alpha * (1.0 - alpha);
    let left_weight = 3.0 * square - 4.0 * alpha + 1.0;
    let right_weight = 3.0 * square - 2.0 * alpha;
    std::array::from_fn(|axis| {
        (segment_weight * slope[axis] + left_weight * left[axis] + right_weight * right[axis])
            as f32
    })
}
