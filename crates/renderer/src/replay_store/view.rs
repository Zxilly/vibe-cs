//! Extra camera knots in the interval after a world sample. The observer's
//! eye follows the delayed pawn clock. Recoil follows the current packet.
use super::Result;
use super::frames::Player;
use super::wire::{Reader, require};

#[derive(Debug, Clone, Copy)]
pub(super) struct Eye {
    pub(super) offset: u8,
    pub(super) position: [f32; 3],
    pub(super) eye_z: f32,
    pub(super) pitch: f32,
    pub(super) yaw: f32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Kick {
    pub(super) time: u16,
    pub(super) angles: [f32; 5],
}

#[derive(Debug)]
pub(super) struct View {
    pub(super) eyes: Box<[Eye]>,
    pub(super) kicks: Box<[Kick]>,
}

pub(super) fn read_view(
    reader: &mut Reader<'_>,
    mut position: [i32; 3],
) -> Result<Option<Box<View>>> {
    let flags = reader.u8()?;
    if flags == 0 {
        return Ok(None);
    }
    require(flags <= 31, "spectator flags")?;
    let count = flags & 15;
    let mut eyes = Vec::with_capacity(usize::from(count));
    let mut last = 0;
    for _ in 0..count {
        let offset = reader.u8()?;
        let position = reader.position(&mut position)?;
        let eye_z = f32::from(reader.u16()?) / 256.;
        let pitch = reader.angle()?;
        let yaw = reader.angle()?;
        require(
            offset > last
                && offset < 16
                && position.iter().all(|v| v.abs() <= 16_384.)
                && (1.0..=128.0).contains(&eye_z)
                && pitch.abs() <= 180.
                && yaw.abs() <= 180.,
            "spectator eye",
        )?;
        eyes.push(Eye {
            offset,
            position,
            eye_z,
            pitch,
            yaw,
        });
        last = offset;
    }
    let mut kicks = Vec::new();
    if flags & 16 != 0 {
        let count = reader.u8()?;
        require((1..=128).contains(&count), "recoil count")?;
        kicks.reserve(usize::from(count));
        let mut previous = [0i64; 5];
        let mut last = 0;
        for _ in 0..count {
            let time = reader.u16()?;
            require((last..=4096).contains(&time), "recoil time")?;
            for angle in &mut previous {
                *angle += i64::from(reader.delta()?);
                require(angle.abs() <= 256 * 1024, "recoil bounds")?;
            }
            kicks.push(Kick {
                time,
                angles: previous.map(|v| v as f32 / 1024.),
            });
            last = time;
        }
    }
    Ok(Some(Box::new(View {
        eyes: eyes.into(),
        kicks: kicks.into(),
    })))
}

// The observer sees packet-linear eye angles/positions. Body animation and
// velocity can still use the longer pose interval and its Hermite tangents.
pub(super) fn apply_eyes(
    player: &super::frames::Player,
    next: &super::frames::Player,
    span: u32,
    alpha: f64,
    out: &mut crate::RenderPlayerState,
) {
    let eyes = player.view.as_deref().map_or(&[][..], |v| &v.eyes[..]);
    if eyes.is_empty() || span > 16 || u32::from(eyes.last().unwrap().offset) >= span {
        return;
    }
    let Some((z0, z1)) = player.motion.eye_offset_z.zip(next.motion.eye_offset_z) else {
        return;
    };
    let time = f64::from(span) * alpha;
    let i = eyes.partition_point(|p| f64::from(p.offset) <= time);
    let a = i.checked_sub(1).map_or(
        Eye {
            offset: 0,
            position: player.position,
            eye_z: z0,
            pitch: player.pitch,
            yaw: player.yaw,
        },
        |j| eyes[j],
    );
    let b = eyes.get(i).copied().unwrap_or(Eye {
        offset: span as u8,
        position: next.position,
        eye_z: z1,
        pitch: next.pitch,
        yaw: next.yaw,
    });
    let t = (time - f64::from(a.offset)) / f64::from(b.offset - a.offset);
    blend_eyes(a, b, t, out);
}

fn blend_eyes(a: Eye, b: Eye, t: f64, out: &mut crate::RenderPlayerState) {
    use super::{lerp, lerp_angle, lerp_vec};
    out.position = lerp_vec(a.position, b.position, t);
    out.yaw = lerp_angle(a.yaw, b.yaw, t);
    out.pitch = lerp(a.pitch, b.pitch, t);
    out.eye_offset_z = Some(lerp(a.eye_z, b.eye_z, t));
}

pub(super) fn apply_kick(
    player: &super::frames::Player,
    elapsed: f64,
    out: &mut crate::RenderPlayerState,
) {
    let motion = player.motion;
    out.aim_punch = motion.aim_punch;
    out.view_punch = motion.view_punch.unwrap_or_default();
    let Some(view) = player.view.as_deref() else {
        return;
    };
    let keys = &view.kicks;
    let time = elapsed * 256.;
    // Upper bound selects the new impulse at an exact packet boundary and
    // the old value immediately before it, even if they share a timestamp.
    let i = keys.partition_point(|s| f64::from(s.time) <= time);
    if i == 0 {
        return;
    }
    let key = keys[i - 1];
    let [aim_x, aim_y, pitch, yaw, roll] = keys.get(i).map_or(key.angles, |next| {
        let t = (time - f64::from(key.time)) / f64::from(next.time - key.time);
        std::array::from_fn(|k| super::lerp(key.angles[k], next.angles[k], t))
    });
    out.aim_punch = [aim_x, aim_y];
    out.view_punch = [pitch, yaw, roll];
}

const LANDING_HALF_SEC: f64 = 0.1;

impl super::NativeReplayStore {
    // The observer reacts to the latest received ground flag, not the
    // interpolated body. Reconstruct the pulse from packets even after a seek.
    fn landing_tick(&self, player: &Player, tick: f64) -> Option<f64> {
        let replay = &self.data.replay;
        let rate = replay.fidelity.tick_rate;
        let round = self.rounds.index(tick)?;
        let packet = tick.floor() - 1.0;
        let frames = &replay.frames[..=replay.frame_index(packet)];
        for pair in frames.windows(2).rev() {
            let (a, b) = (&pair[0], &pair[1]);
            let ground = f64::from(b.tick);
            let seconds = f64::from(b.tick - a.tick) / rate;
            if packet - ground > 2.0 * LANDING_HALF_SEC * rate
                || seconds > 0.25
                || self.rounds.index(f64::from(a.tick)) != Some(round)
            {
                break;
            }
            let from = a.player(player.actor)?;
            let to = b.player(player.actor)?;
            if to.motion.pawn_entity != player.motion.pawn_entity || to.motion.airborne()? {
                break;
            }
            super::interpolation::chord(from, to, seconds)?;
            if from.motion.airborne()? {
                // A fully crouched landing still carries view punch but has
                // no additional vertical camera travel.
                return (from.pose?.velocity?[2] < 0.0 && to.duck < 1.0).then_some(ground);
            }
        }
        None
    }

    pub(super) fn apply_pov_landing(
        &self,
        player: &Player,
        tick: f64,
        shot: Option<super::ReplayShot>,
        out: &mut crate::RenderPlayerState,
    ) {
        let Some(height) = out.eye_offset_z.as_mut() else {
            return;
        };
        let Some(ground) = self.landing_tick(player, tick) else {
            return;
        };
        let rate = self.tick_rate();
        // The first frame with the ground packet already includes one frame
        // of easing. Prior to the cut, the observer runs at server rate.
        let start = shot.map_or(ground, |shot| {
            let cut = shot.start_tick as f64;
            if ground < cut || shot.fps == 0 {
                return ground;
            }
            let fps = f64::from(shot.fps);
            let frame = ((ground + 1.0 - cut) * fps / rate).ceil();
            cut + (frame - 1.0) * rate / fps
        });
        let phase = (tick - start) / (rate * LANDING_HALF_SEC);
        let q = (1.0 - (phase - 1.0).abs()).max(0.0);
        let eased = if q < 0.5 {
            4.0 * q.powi(3)
        } else {
            1.0 - 4.0 * (1.0 - q).powi(3)
        };
        *height -= (3.0 * eased) as f32;
    }

    /// Sample just the observed pawn from the in-memory packet index.
    /// No scene snapshots, additional replay reads or GPU frames are needed.
    pub(crate) fn visit_pov_history(
        &self,
        shot: super::ReplayShot,
        id: &str,
        tick: f64,
        horizon_sec: f64,
        mut visit: impl FnMut(f64, &crate::RenderPlayerState),
    ) {
        use super::interpolation::Bracket;

        let replay = &self.data.replay;
        let rate = replay.fidelity.tick_rate;
        let Some(current) = Bracket::new(replay, &self.rounds, tick) else {
            return;
        };
        let Some(actor) = current
            .a
            .players
            .iter()
            .find(|p| replay.player_id(p.actor) == id)
        else {
            return;
        };
        let round = self.rounds.index(tick);
        let mut sample = crate::RenderPlayerState::default();
        for t in shot.observer_history(tick, rate, horizon_sec) {
            if self.rounds.index(t) != round {
                continue;
            }
            let Some(frame) = Bracket::new(replay, &self.rounds, t) else {
                continue;
            };
            let Some(player) = frame.a.player(actor.actor) else {
                continue;
            };
            if !player.alive || player.motion.pawn_entity != actor.motion.pawn_entity {
                continue;
            }
            let remote = Bracket::remote(replay, &self.rounds, t, Some(shot));
            frame.pawn(player, remote.as_ref(), rate, &mut sample, false);
            visit(t, &sample);
        }
    }

    /// Return the four-tick eye-angle delta used by the HUD model.
    pub(crate) fn pov_packet_turn(&self, id: &str, tick: f64) -> Option<[f32; 2]> {
        let rate = self.tick_rate();
        let current = super::interpolation::Bracket::new(&self.data.replay, &self.rounds, tick)?;
        let actor = current
            .a
            .players
            .iter()
            .find(|p| self.data.replay.player_id(p.actor) == id)?
            .actor;
        let earlier = super::interpolation::Bracket::new(
            &self.data.replay,
            &self.rounds,
            tick - rate * f64::from(crate::viewmodel_gpu::ViewmodelMotionInput::LOOK_WINDOW_SEC),
        )?;
        if self.rounds.index(f64::from(earlier.a.tick))
            != self.rounds.index(f64::from(current.a.tick))
        {
            return None;
        }
        let a = earlier.a.player(actor)?;
        let b = current.a.player(actor)?;
        if !a.alive || !b.alive || a.motion.pawn_entity != b.motion.pawn_entity {
            return None;
        }
        let (_, a_eye) = packet_eye((earlier.a, f64::from(earlier.a.tick)), actor)?;
        let (_, b_eye) = packet_eye((current.a, f64::from(current.a.tick)), actor)?;
        let yaw = super::lerp_angle(a_eye.yaw, b_eye.yaw, 1.0);
        let pitch = b_eye.pitch - a_eye.pitch;
        Some([(yaw - a_eye.yaw + 180.0).rem_euclid(360.0) - 180.0, pitch])
    }
}

impl super::ReplayShot {
    pub(super) fn observer_setup_tick(self) -> f64 {
        let seek = self.start_tick.saturating_sub(128).max(1) as f64;
        (seek + 8.0).min(self.start_tick as f64 - 2.0)
    }

    /// HLAE runs at server rate before the cut, then at capture rate.
    /// Never let UI refresh rate or a previous edit determine the samples.
    fn observer_history(self, tick: f64, rate: f64, horizon_sec: f64) -> impl Iterator<Item = f64> {
        let cut = self.start_tick as f64;
        let first = (tick - horizon_sec * rate)
            .max(self.observer_setup_tick() + 1.0)
            .max(0.0);
        let pre = (first.ceil() as u64..self.start_tick).map(|t| t as f64);
        let fps = f64::from(self.fps).clamp(1.0, 480.0);
        let frame = |t: f64| (((t - cut) * fps / rate) - 1e-7).ceil().max(0.0) as u64;
        let capture = (frame(first)..frame(tick)).map(move |i| cut + i as f64 * rate / fps);
        pre.chain(capture).take_while(move |&t| t < tick)
    }

    // The game processes the latest packet per rendered frame. When a capture
    // frame spans several server ticks, the intervening updates never enter its
    // observer interpolation history. Compute that history from the shot grid
    // even when the editor jumps to this frame without playing its predecessors.
    fn skipped_interval(self, visual_tick: f64, rate: f64) -> Option<(f64, f64, f64)> {
        let start = self.start_tick as f64;
        let fps = f64::from(self.fps);
        if fps == 0.0 || fps >= rate || visual_tick < start - 1.0 {
            return None;
        }
        // Packet k is available at floor(start + k * rate / fps) - 1.
        // Choose the first such packet strictly after the visual sample.
        let frame = ((visual_tick.floor() + 2.0 - start) * fps / rate).ceil();
        let packet = |i: f64| start + (i * rate / fps).floor() - 1.0;
        let a = packet(frame - 1.0);
        let b = packet(frame);
        (b - a > 1.0).then(|| (a, b, (visual_tick - a) / (b - a)))
    }
}

pub(super) struct CapturePackets<'a> {
    left: (&'a super::frames::Frame, f64),
    right: (&'a super::frames::Frame, f64),
    alpha: f64,
}

impl<'a> CapturePackets<'a> {
    pub(super) fn new(
        replay: &'a super::frames::ReplayFrames,
        rounds: &super::supplements::Rounds,
        clock: super::ReplayShot,
        tick: f64,
        visual_tick: f64,
    ) -> Option<Self> {
        let (a, b, alpha) = clock.skipped_interval(visual_tick, replay.fidelity.tick_rate)?;
        let packet = |t| {
            let frame = replay.frames.get(replay.frame_index(t))?;
            (rounds.index(f64::from(frame.tick)) == rounds.index(tick)).then_some((frame, t))
        };
        Some(Self {
            left: packet(a)?,
            right: packet(b)?,
            alpha,
        })
    }

    pub(super) fn flight_interval(&self, start: u32) -> (f64, f64, f64) {
        // If a projectile spawned between two processed packets, the initial
        // transform fills the missing left sample at the same blend fraction.
        (self.left.1.max(f64::from(start)), self.right.1, self.alpha)
    }

    pub(super) fn apply_eyes(&self, actor: u8, out: &mut crate::RenderPlayerState) {
        let Some((left, a)) = packet_eye(self.left, actor) else {
            return;
        };
        let Some((right, b)) = packet_eye(self.right, actor) else {
            return;
        };
        if left
            .motion
            .pawn_entity
            .zip(right.motion.pawn_entity)
            .is_some_and(|(a, b)| a != b)
        {
            return;
        }
        blend_eyes(a, b, self.alpha, out);
    }
}

pub(super) fn packet_eye(
    (frame, tick): (&super::frames::Frame, f64),
    actor: u8,
) -> Option<(&super::frames::Player, Eye)> {
    let player = frame.player(actor).filter(|p| p.alive)?;
    let offset = tick - f64::from(frame.tick);
    let eye = if offset == 0.0 {
        Eye {
            offset: 0,
            position: player.position,
            eye_z: player.motion.eye_offset_z?,
            pitch: player.pitch,
            yaw: player.yaw,
        }
    } else {
        *player
            .view
            .as_ref()?
            .eyes
            .iter()
            .find(|e| f64::from(e.offset) == offset)?
    };
    Some((player, eye))
}

#[cfg(test)]
mod tests {
    use super::super::ReplayShot;
    use super::{Reader, read_view};

    #[test]
    fn rejects_invalid_eye_offsets_and_kick_times() {
        for bytes in [
            &[32][..],
            &[1, 0, 0, 0, 0, 0, 64, 0, 0, 0, 0],
            &[1, 16, 0, 0, 0, 0, 64, 0, 0, 0, 0],
            &[16, 0],
            &[16, 129],
            &[16, 1, 1, 16, 0, 0, 0, 0, 0],
            &[16, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ] {
            assert!(read_view(&mut Reader(bytes), [0; 3]).is_err());
        }
    }

    #[test]
    fn observer_motion_uses_the_pre_roll_and_only_completed_capture_frames() {
        let shot = ReplayShot {
            start_tick: 1000,
            fps: 60,
            pov: None,
        };
        let history = |tick| shot.observer_history(tick, 64.0, 1.6).collect::<Vec<_>>();
        let first = history(1000.);
        assert_eq!(first.first(), Some(&898.));
        assert_eq!(first.last(), Some(&999.));
        let second = history(1000. + 64. / 60.);
        assert_eq!(second.last(), Some(&1000.));
        let halfway = history(1000. + 1.5 * 64. / 60.);
        assert_eq!(halfway.last(), Some(&(1000. + 64. / 60.)));
        let late = history(1064. + 3. * 64.);
        assert_eq!(late.len(), 96);
        assert!(
            late.windows(2)
                .all(|window| ((window[1] - window[0]) - 64. / 60.).abs() < 1e-9)
        );
        let short = ReplayShot {
            start_tick: 8,
            ..shot
        };
        assert_eq!(
            short.observer_history(8., 64., 1.6).collect::<Vec<_>>(),
            [7.]
        );
    }

    #[test]
    fn capture_grid_reconstructs_skipped_observer_updates_at_arbitrary_seeks() {
        let clock = ReplayShot {
            start_tick: 100,
            fps: 60,
            pov: None,
        };
        assert_eq!(clock.skipped_interval(98.0, 64.0), None);
        assert_eq!(clock.skipped_interval(112.9, 64.0), None);
        // Frame 15 crosses ticks 115 and 116, so packet 114 is missing.
        assert_eq!(clock.skipped_interval(114.0, 64.0), Some((113., 115., 0.5)));
        assert_eq!(
            clock.skipped_interval(113.5, 64.0),
            Some((113., 115., 0.25))
        );
        assert_eq!(clock.skipped_interval(115.05, 64.0), None);
        assert_eq!(clock.skipped_interval(130.0, 64.0), Some((129., 131., 0.5)));
        assert_eq!(
            ReplayShot { fps: 120, ..clock }.skipped_interval(114., 64.),
            None
        );
    }
}
