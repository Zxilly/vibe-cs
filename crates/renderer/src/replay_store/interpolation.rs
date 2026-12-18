use crate::{RenderPlayerState, RenderPose};

use super::{
    frames::{Frame, Player, ReplayFrames},
    lerp, lerp_angle, lerp_vec,
    supplements::Rounds,
};

/// CS2 spectator playback renders remote pawns two server ticks behind the
/// sampled demo clock. Never subtract this from the camera path or event time.
const REMOTE_PAWN_DELAY_TICKS: f64 = 2.0;

pub(super) struct Remote<'a> {
    sample: Bracket<'a>,
    stride_origin: Option<Bracket<'a>>,
    capture: Option<super::view::CaptureEyes<'a>>,
}

pub(super) struct Bracket<'a> {
    replay: &'a ReplayFrames,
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
            replay,
            a,
            b,
            alpha,
            seconds,
            before,
            after,
            player_seconds: if round_a == round_b { seconds } else { 0.0 },
        })
    }

    pub(super) fn remote(
        replay: &'a ReplayFrames,
        rounds: &Rounds,
        tick: f64,
        clock: Option<super::ReplayShot>,
    ) -> Option<Remote<'a>> {
        // The engine interpolates remote entities on a float-seconds clock.
        // Keep the transport, shot path and event edges on the double clock.
        let rate = replay.fidelity.tick_rate;
        let display_tick = if clock.is_some() {
            f64::from((tick / rate) as f32) * rate
        } else {
            tick
        };
        let visual_tick = display_tick - REMOTE_PAWN_DELAY_TICKS;
        let sample = Self::new(replay, rounds, visual_tick)?;
        if rounds.index(f64::from(sample.a.tick)) != rounds.index(tick) {
            return None;
        }
        let capture = clock.and_then(|clock| {
            super::view::CaptureEyes::new(replay, rounds, clock, tick, visual_tick)
        });
        // A POV take seeks 128 ticks before the cut. The observer command
        // is dispatched after rendering seek+8, so the preceding remote
        // packet is the phase origin. Keep in sync with playerInterpolation.
        let stride_origin = clock.and_then(|shot| {
            Self::new(
                replay,
                rounds,
                shot.observer_setup_tick() - REMOTE_PAWN_DELAY_TICKS,
            )
        });
        Some(Remote {
            sample,
            stride_origin,
            capture,
        })
    }

    fn stride(&self, player: &Player) -> Option<f32> {
        let phase = player.motion.stride_phase?;
        let next = self
            .b
            .player(player.actor)
            .filter(|p| p.motion.pawn_entity == player.motion.pawn_entity && p.alive)
            .and_then(|p| p.motion.stride_phase)
            .unwrap_or(phase);
        let delta = next.wrapping_sub(phase);
        Some(((f32::from(phase) + self.alpha as f32 * f32::from(delta)) / 65536.0).fract())
    }

    pub(super) fn equipment(&self, player: &'a Player, tick: f64) -> &'a Player {
        // Only the active equipment changes at the recorded switch. Health,
        // input, recoil and other world signals must never see the future.
        if self.player_seconds > 0.0
            && self.player_seconds <= 0.25
            && player.alive
            && let Some(next) = self.b.player(player.actor)
            && next.alive
            && next.motion.pawn_entity == player.motion.pawn_entity
            && let Some(switched) = next.motion.weapon_switch_tick
            && switched > self.a.tick
            && f64::from(switched) <= tick
        {
            next
        } else {
            player
        }
    }

    pub(super) fn player(
        &self,
        player: &Player,
        remote: Option<&Remote<'_>>,
        tick: f64,
        tick_rate: f64,
        output: &mut RenderPlayerState,
    ) {
        output.flash_capture_onset_tick = self
            .b
            .player(player.actor)
            .and_then(|next| next.motion.flash_onset)
            .map(f64::from)
            .filter(|&onset| onset > tick);

        self.pawn(player, remote, tick_rate, output, true);
        super::view::apply_kick(player, tick - f64::from(self.a.tick), output);
    }

    /// The viewmodel filter needs the same observer clock and tangents
    /// but can skip materializing the animation clips for earlier frames.
    pub(super) fn pawn(
        &self,
        player: &Player,
        remote: Option<&Remote<'_>>,
        tick_rate: f64,
        output: &mut RenderPlayerState,
        include_pose: bool,
    ) {
        if player.alive && player.pose.as_ref().and_then(|p| p.velocity).is_some()
            && let Some(Remote { sample, capture, stride_origin }) = remote
            && let Some(earlier) = sample.a.player(player.actor)
            && earlier.pose.as_ref().and_then(|p| p.velocity).is_some()
            // A lone velocity packet cannot establish a continuous remote
            // clock. Keep sparse and discontinuous segments on the demo clock.
            && sample.player_seconds <= 0.25
            && let Some(later) = sample.b.player(player.actor)
            && later.pose.as_ref().and_then(|p| p.velocity).is_some()
            && chord(earlier, later, sample.player_seconds).is_some()
            // A weapon switch changes the live item, not the observed pawn's clock.
            && (sample.a.tick == self.a.tick
                || chord(earlier, player, (f64::from(self.a.tick) - f64::from(sample.a.tick)) / tick_rate).is_some())
        {
            sample.player_signals(earlier, output, include_pose);
            if let Some(phase) = output.stride_phase
                && let Some(origin) = stride_origin
                && let Some(first) = origin.a.player(player.actor)
                && first.alive
                && first.motion.pawn_entity == player.motion.pawn_entity
                && let Some(start) = origin.stride(first)
            {
                output.stride_phase = Some((phase - start).rem_euclid(1.0));
            }
            if let Some(eyes) = capture {
                eyes.apply(player.actor, output);
            }
        } else {
            self.player_signals(player, output, include_pose);
        }
    }

    fn player_signals(&self, player: &Player, output: &mut RenderPlayerState, include_pose: bool) {
        let following = self.b.player(player.actor);
        let incoming = self
            .before
            .and_then(|(frame, seconds)| chord(frame.player(player.actor)?, player, seconds));
        let segment = following.and_then(|next| chord(player, next, self.player_seconds));
        let motion = player.motion;
        let alpha = self.alpha;

        let current_pose = player.pose;
        let target_pose = following.filter(|_| segment.is_some()).and_then(|p| p.pose);
        if include_pose {
            let strings = &self.replay.strings;
            let arena = &self.replay.pose_samples;
            output.pose = current_pose.map(|from| RenderPose {
                from: from.materialize(strings, arena),
                to: target_pose
                    .filter(|_| alpha > 0.0)
                    .map(|to| to.materialize(strings, arena)),
                alpha: alpha as f32,
                elapsed: if segment.is_some() {
                    (self.player_seconds * alpha) as f32
                } else {
                    0.0
                },
            });
        }
        output.position = player.position;
        output.stride_phase = self.stride(player);
        output.velocity = current_pose
            .and_then(|p| p.velocity)
            .unwrap_or_else(|| incoming.unwrap_or_default().map(|axis| axis as f32));
        output.yaw = player.yaw;
        output.pitch = player.pitch;
        output.duck = player.duck;
        output.eye_offset_z = motion.eye_offset_z;
        output.on_ground = motion.airborne() != Some(true);

        if let (Some(next), Some(slope)) = (following, segment) {
            let dt = self.player_seconds;
            let linear = lerp_vec(player.position, next.position, alpha);
            let tangents = current_pose
                .and_then(|p| p.velocity)
                .zip(target_pose.and_then(|p| p.velocity))
                .filter(|_| dt <= 0.25);
            if let Some((v0, v1)) = tangents {
                let (left, right) = (v0.map(f64::from), v1.map(f64::from));
                output.position = hermite_position(linear, slope, left, right, dt, alpha);
                output.velocity = hermite_velocity(slope, left, right, alpha);
            } else {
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
                output.position = linear;
            }
            output.yaw = lerp_angle(player.yaw, next.yaw, alpha);
            output.pitch = lerp(player.pitch, next.pitch, alpha);
            output.duck = lerp(player.duck, next.duck, alpha);

            let target = next.motion;
            if let Some((eye, target_eye)) = motion.eye_offset_z.zip(target.eye_offset_z) {
                output.eye_offset_z = Some(lerp(eye, target_eye, alpha));
            }
            super::view::apply_eyes(player, next, self.b.tick - self.a.tick, alpha, output);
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
            ((f64::from(next.position[axis]) - f64::from(cur.position[axis])) / self.seconds) as f32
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
                let next_vz =
                    (f64::from(after.position[2]) - f64::from(next.position[2])) / after_dt;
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
                pos[2] =
                    (f64::from(pos[2]) + 0.5 * GRENADE_GRAVITY_Z * dt * dt * a * (1.0 - a)) as f32;
                vel[2] =
                    (f64::from(vel[2]) + 0.5 * GRENADE_GRAVITY_Z * dt * (1.0 - 2.0 * a)) as f32;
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

/// Correct the chord with measured endpoint velocities. Stable when the
/// player reverses direction and both sampled positions happen to be equal.
fn hermite_position(
    linear: [f32; 3],
    slope: [f64; 3],
    left: [f64; 3],
    right: [f64; 3],
    dt: f64,
    alpha: f64,
) -> [f32; 3] {
    let k = dt * alpha * (1.0 - alpha);
    std::array::from_fn(|i| {
        let adjust = (1.0 - alpha) * (left[i] - slope[i]) - alpha * (right[i] - slope[i]);
        linear[i] + (k * adjust) as f32
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_tangents_reconstruct_a_turnaround_between_packets() {
        let (start, end) = ([96.0, 0.0, 0.0], [-96.0, 0.0, 0.0]);
        let position = hermite_position([50., 16., 3.], [0.; 3], start, end, 0.125, 0.5);
        assert_eq!(position, [53., 16., 3.]);
        assert_eq!(hermite_velocity([0.; 3], start, end, 0.5), [0.; 3]);
    }
}
