use glam::{EulerRot, Quat};

use crate::{RenderPlayerState, RenderPose};

use super::{
    frames::{Frame, Player, Projectile, ReplayFrames},
    lerp, lerp_angle, lerp_vec,
    supplements::Rounds,
};

/// CS2 spectator playback renders remote pawns and flying grenades two server
/// ticks behind the sampled demo clock. Keep the camera and events on demo time.
const REMOTE_DELAY_TICKS: f64 = 2.0;
const MAX_SEGMENT_DISTANCE: f32 = 512.0;

/// A new entity can appear at its first received transform before there
/// are two packets to interpolate. Held and detached weapons share this edge.
#[derive(Clone, Copy)]
pub(crate) struct RemoteTime {
    pub(super) visual_tick: f64,
    pub(crate) received_tick: f64,
}

impl RemoteTime {
    pub(crate) fn new(tick: f64, rate: f64, clock: Option<super::ReplayShot>) -> Self {
        // CS2 evaluates remote transforms on a float-seconds clock.
        let display_tick = if clock.is_some() {
            f64::from((tick / rate) as f32) * rate
        } else {
            tick
        };
        let interval = clock.map_or(1.0, |s| rate / f64::from(s.fps).clamp(1.0, 480.0));
        Self {
            visual_tick: display_tick - REMOTE_DELAY_TICKS,
            received_tick: display_tick - interval.max(1.0),
        }
    }
}

pub(super) struct Remote<'a> {
    pub(super) sample: Bracket<'a>,
    received_tick: f64,
    stride_origin: Option<Bracket<'a>>,
    capture: Option<super::view::CapturePackets<'a>>,
}

pub(super) struct Flight {
    pub(super) tick: f64,
    pub(super) position: [f32; 3],
    pub(super) angles: Option<[f32; 3]>,
    pub(super) velocity: Option<[f32; 3]>,
}

impl Remote<'_> {
    pub(super) fn flight(&self, rounds: &Rounds, live: &Projectile) -> Option<Flight> {
        let packet = |tick| Bracket::new(self.sample.replay, rounds, tick)?.flight(live.id);
        // A newly received entity is visible at its first transform before
        // the delayed observer clock has enough history to interpolate it.
        let start = f64::from(live.start);
        if self.sample.tick < start {
            return if self.received_tick >= start {
                packet(start)
            } else {
                None
            };
        }
        let mut flight = self.sample.flight(live.id)?;
        // A bounce can reverse the velocity between the packets processed
        // by CS2. Blend their transforms, keeping the sampled physical
        // velocity for trails and the live clock for detonation.
        if let Some(capture) = &self.capture {
            let (a, b, alpha) = capture.flight_interval(live.start);
            if let (Some(left), Some(right)) = (packet(a), packet(b)) {
                flight.tick = a + (b - a) * alpha;
                flight.position = lerp_vec(left.position, right.position, alpha);
                if let Some((from, to)) = left.angles.zip(right.angles) {
                    flight.angles = Some(flight_angles(from, to, alpha));
                }
            }
        }
        Some(flight)
    }
}

pub(super) struct Bracket<'a> {
    replay: &'a ReplayFrames,
    pub(super) a: &'a Frame,
    pub(super) b: &'a Frame,
    pub(super) tick: f64,
    pub(super) alpha: f64,
    /// Duration available for interpolation. Never blend across a round edge.
    seconds: f64,
    before: Option<(&'a Frame, f64)>,
    after: Option<(&'a Frame, f64)>,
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
            tick,
            alpha,
            seconds: if round_a == round_b { seconds } else { 0.0 },
            before,
            after,
        })
    }

    pub(super) fn remote(
        replay: &'a ReplayFrames,
        rounds: &Rounds,
        tick: f64,
        clock: Option<super::ReplayShot>,
    ) -> Option<Remote<'a>> {
        let RemoteTime {
            visual_tick,
            received_tick,
        } = RemoteTime::new(tick, replay.fidelity.tick_rate, clock);
        let sample = Self::new(replay, rounds, visual_tick)?;
        if rounds.index(f64::from(sample.a.tick)) != rounds.index(tick) {
            return None;
        }
        let capture = clock.and_then(|clock| {
            super::view::CapturePackets::new(replay, rounds, clock, tick, visual_tick)
        });
        // A POV take seeks 128 ticks before the cut. The observer command
        // is dispatched after rendering seek+8, so the preceding remote
        // packet is the phase origin. Keep in sync with playerInterpolation.
        let stride_origin = clock.and_then(|shot| {
            Self::new(
                replay,
                rounds,
                shot.observer_setup_tick() - REMOTE_DELAY_TICKS,
            )
        });
        Some(Remote {
            sample,
            received_tick,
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
        if self.seconds > 0.0
            && self.seconds <= 0.25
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

    pub(super) fn weapon_inspect(&self, equipment: &Player, tick: f64) -> Option<(f64, u16)> {
        // A start can fall between two world samples. Only borrow the
        // dated inspection from the same live pawn and weapon.
        let started = |(at, step): (u32, u16)| (f64::from(at), step);
        if self.seconds > 0.0
            && self.seconds <= 0.25
            && equipment.alive
            && let Some(next) = self.b.player(equipment.actor)
            && next.alive
            && next.motion.pawn_entity == equipment.motion.pawn_entity
            && next.motion.weapon_entity == equipment.motion.weapon_entity
            && let Some(inspect) = next.motion.weapon_inspect
            && inspect.0 > self.a.tick
            && f64::from(inspect.0) <= tick
        {
            return Some(started(inspect));
        }
        equipment
            .motion
            .weapon_inspect
            .map(started)
            .filter(|(at, _)| *at <= tick)
    }

    pub(super) fn player(
        &self,
        player: &Player,
        remote: Option<&Remote<'_>>,
        tick: f64,
        tick_rate: f64,
        output: &mut RenderPlayerState,
    ) {
        // Only the flash clock can advance at its packet timestamp. Never expose
        // the next sample's health, or a flash belonging to another life.
        let (motion, sample) = if self.seconds > 0.0
            && self.seconds <= 0.25
            && player.alive
            && let Some(next) = self.b.player(player.actor)
            && next.alive
            && next.motion.pawn_entity == player.motion.pawn_entity
            && let Some(onset) = next.motion.flash_onset
            && onset > self.a.tick
            && f64::from(onset) <= tick
        {
            (next.motion, self.b.tick)
        } else {
            (player.motion, self.a.tick)
        };
        motion.apply_flash(output, sample, tick.max(f64::from(self.a.tick)), tick_rate);
        self.pawn(player, remote, tick_rate, output, true);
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
            && let Some(Remote { sample, capture, stride_origin, .. }) = remote
            && let Some(earlier) = sample.a.player(player.actor)
            && earlier.pose.as_ref().and_then(|p| p.velocity).is_some()
            // A lone velocity packet cannot establish a continuous remote
            // clock. Keep sparse and discontinuous segments on the demo clock.
            && sample.seconds <= 0.25
            && let Some(later) = sample.b.player(player.actor)
            && later.pose.as_ref().and_then(|p| p.velocity).is_some()
            && chord(earlier, later, sample.seconds).is_some()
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
            if let Some(packets) = capture {
                packets.apply_eyes(player.actor, output);
            }
        } else {
            self.player_signals(player, output, include_pose);
            // An airborne pawn keeps moving up to the kill. The terminal
            // packet has a hull position but no live animation or velocity.
            // Borrow only that position and stay on the observer clock.
            if player.alive
                && player.pose.is_some_and(|p| p.velocity.is_some())
                && player.motion.airborne() == Some(true)
                && let Some(Remote { sample, .. }) = remote
                && sample.a.tick == self.a.tick
                && sample.seconds > 0.0
                && sample.seconds <= 0.25
                && let Some(next) = sample.b.player(player.actor)
                && !next.alive
                && next.motion.airborne() == Some(true)
                && player.motion.pawn_entity.is_some()
                && player.motion.pawn_entity == next.motion.pawn_entity
                && segment_delta(player, next).is_some()
            {
                output.position = lerp_vec(player.position, next.position, sample.alpha);
            }
        }
        // A historical release pose needs the same recoil as the displayed
        // camera. The kick always follows the packet, even for a delayed pawn.
        super::view::apply_kick(player, self.tick - f64::from(self.a.tick), output);
    }

    fn player_signals(&self, player: &Player, output: &mut RenderPlayerState, include_pose: bool) {
        let following = self.b.player(player.actor);
        let incoming = self
            .before
            .and_then(|(frame, seconds)| chord(frame.player(player.actor)?, player, seconds));
        let segment = following.and_then(|next| chord(player, next, self.seconds));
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
                    (self.seconds * alpha) as f32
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
            let dt = self.seconds;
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

    /// A flight must still exist on the live clock and have started on the
    /// observer clock. In particular it cannot coexist with its detonation.
    pub(super) fn flight(&self, id: u16) -> Option<Flight> {
        if self.tick < f64::from(self.a.tick) {
            return None;
        }
        let flying = |p: &&Projectile| p.id == id && p.active && p.flying;
        let current = self.a.projectiles.iter().find(flying)?;
        let mut flight = Flight {
            tick: self.tick,
            position: current.position,
            angles: current.angles,
            velocity: None,
        };
        if self.seconds > 0.0
            && self.seconds <= 0.25
            && let Some(next) = self.b.projectiles.iter().find(flying)
        {
            (flight.position, flight.velocity) = self.projectile_ballistic(current, next);
            if let Some((from, to)) = current.angles.zip(next.angles) {
                flight.angles = Some(flight_angles(from, to, self.alpha));
            }
        }
        Some(flight)
    }

    fn projectile_ballistic(
        &self,
        cur: &Projectile,
        next: &Projectile,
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
        if self.seconds <= 0.16 {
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

/// Source QAngles can change yaw and roll by 180 degrees at a pitch pole
/// during an ordinary tumble. Interpolating the three axes separately flips
/// the model at that boundary.
pub(super) fn flight_angles(a: [f32; 3], b: [f32; 3], alpha: f64) -> [f32; 3] {
    if alpha == 0.0 {
        return a;
    }
    let orientation = |angles: [f32; 3]| {
        let [pitch, yaw, roll] = angles.map(f32::to_radians);
        Quat::from_euler(EulerRot::ZYX, yaw, pitch, roll)
    };
    let (yaw, pitch, roll) = orientation(a)
        .slerp(orientation(b), alpha as f32)
        .to_euler(EulerRot::ZYX);
    [pitch, yaw, roll].map(f32::to_degrees)
}

pub(super) fn chord(a: &Player, b: &Player, seconds: f64) -> Option<[f64; 3]> {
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
    Some(segment_delta(a, b)?.map(|axis| axis / seconds))
}

fn segment_delta(a: &Player, b: &Player) -> Option<[f64; 3]> {
    let delta: [f64; 3] =
        std::array::from_fn(|axis| f64::from(b.position[axis]) - f64::from(a.position[axis]));
    (delta.iter().map(|axis| axis * axis).sum::<f64>()
        <= f64::from(MAX_SEGMENT_DISTANCE * MAX_SEGMENT_DISTANCE))
    .then_some(delta)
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
    fn a_grenade_passes_the_pitch_pole_without_a_half_turn() {
        let from = [-81.358_57, 46.621_857, -27.208_68];
        let to = [-75.485_344, -148.217_24, 167.915_04];
        let rotation = |angles: [f32; 3]| {
            let [p, y, r] = angles.map(f32::to_radians);
            Quat::from_rotation_z(y) * Quat::from_rotation_y(p) * Quat::from_rotation_x(r)
        };
        let mid = rotation(flight_angles(from, to, 0.5));
        for endpoint in [from, to] {
            let arc = rotation(endpoint).angle_between(mid).to_degrees();
            assert!((11.0..12.0).contains(&arc), "half-step rotated {arc}°");
        }
    }

    #[test]
    fn recorded_tangents_reconstruct_a_turnaround_between_packets() {
        let (start, end) = ([96.0, 0.0, 0.0], [-96.0, 0.0, 0.0]);
        let position = hermite_position([50., 16., 3.], [0.; 3], start, end, 0.125, 0.5);
        assert_eq!(position, [53., 16., 3.]);
        assert_eq!(hermite_velocity([0.; 3], start, end, 0.5), [0.; 3]);
    }
}
