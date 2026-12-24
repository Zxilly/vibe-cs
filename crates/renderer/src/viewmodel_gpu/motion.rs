//! First-person motion in eye space, recoil, eye height and muzzle lighting.

use glam::{Quat, Vec2, Vec3};

use super::optics::ViewmodelBobAndSway;
use crate::shadows_gpu::DynamicPointLight;

/// CS2 `weapon_recoil_scale` default applied to the networked aim punch on the POV camera.
pub const WEAPON_RECOIL_SCALE: f32 = 2.0;
/// CS2 `C_CSPlayerPawn` standing view offset `64.093811` (Source units above the hull bottom).
pub const CS2_EYE_HEIGHT_STANDING: f32 = 64.093_81;
/// CS2 `C_CSPlayerPawn` fully ducked view offset.
pub const CS2_EYE_HEIGHT_DUCKED: f32 = 46.044_968;

const LOOK_LAG_SEC: f32 = 0.075;
/// The ARPL stride clock advances at weapon-relative horizontal speed.
const STRIDE_CYCLE_SEC: f32 = 0.64;
/// Per-frame view-angle jump treated as a camera cut (degrees).
const CAMERA_CUT_DEG: f32 = 60.0;
/// Largest demo-time step integrated in one frame; anything larger is a seek.
const MAX_STEP_SEC: f32 = 0.25;

/// CS2 eased stand↔duck view offset for `m_flDuckAmount` in `[0, 1]`.
#[must_use]
pub fn cs2_duck_eye_height(duck: f32) -> f32 {
    let d = if duck.is_finite() {
        duck.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let eased = d * d * (3.0 - 2.0 * d);
    CS2_EYE_HEIGHT_STANDING + (CS2_EYE_HEIGHT_DUCKED - CS2_EYE_HEIGHT_STANDING) * eased
}

fn wrap_deg(a: f32) -> f32 {
    (a + 180.0).rem_euclid(360.0) - 180.0
}

/// Per-frame POV player motion sample fed into [`ViewmodelMotionState::step`].
#[derive(Debug, Clone, Copy)]
pub struct ViewmodelMotionInput<'a> {
    pub player_id: &'a str,
    /// Demo tick (`<= 0` when unavailable, in which case `frame_sec` drives the step).
    pub tick: f64,
    pub tick_rate: f64,
    /// Duration of one presentation on the capture grid, or wall time without a replay.
    pub frame_sec: f32,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    /// Raw packet yaw/pitch change over the HUD model's look window.
    /// The visible camera and movement basis still follow the interpolated eyes.
    pub packet_turn_deg: Option<[f32; 2]>,
    pub horizontal_velocity: [f32; 2],
    pub left_handed: bool,
    pub stride_phase: Option<f32>,
    pub vertical_speed: f32,
    pub on_ground: bool,
}

impl ViewmodelMotionInput<'_> {
    /// The pawn measures its turn over four server ticks at 64 Hz.
    /// See client.dll 0xc960e6 and 0xc9654a-0xc9658f.
    pub(crate) const LOOK_WINDOW_SEC: f32 = 0.0625;
}

/// Filtered movement basis and optic lag for one observed player.
#[derive(Debug, Clone, Default)]
pub struct ViewmodelMotionState {
    player_id: String,
    last_tick: f64,
    last_phase: Option<f32>,
    /// Most recent 1/16 second of unwrapped yaw/pitch, plus the preceding sample.
    angles: std::collections::VecDeque<(f64, Vec2)>,
    clock: f64,
    angular_velocity: Vec2,
    look_offset: Vec2,
    /// Forward and left components in Source space, normalized by weapon speed.
    direction: Vec2,
    speed: f32,
    /// Right, up, back in eye space, before the left-hand mirror.
    movement: Vec3,
    airborne: f32,
}

impl ViewmodelMotionState {
    /// Forget playback history while keeping the sampling buffer for the next seek.
    pub fn reset(&mut self) {
        self.angles.clear();
        self.look_offset = Vec2::ZERO;
    }

    /// Normalized look-lag sway in `[-1, 1]` (right, up) for optic parallax.
    #[must_use]
    pub fn look_sway(&self) -> [f32; 2] {
        (self.look_offset * 4.0)
            .clamp(Vec2::NEG_ONE, Vec2::ONE)
            .to_array()
    }

    fn update_look(&mut self, angles: Vec2, packet_turn: Option<[f32; 2]>, dt: f32) {
        let window = ViewmodelMotionInput::LOOK_WINDOW_SEC;
        self.clock += f64::from(dt);
        self.angles.push_back((self.clock, angles));
        let at = self.clock - f64::from(window);
        while self.angles.len() > 2 && self.angles[1].0 <= at {
            self.angles.pop_front();
        }
        // hudmodel.cpp 0x10cb722-0x10cb8d0 filters the pawn's last
        // measured rate once per presentation, including repeated packets.
        let turn = packet_turn.map_or_else(
            || {
                let (t0, a) = self.angles[0];
                let (t1, b) = self.angles[1];
                angles - a.lerp(b, ((at - t0) / (t1 - t0)).max(0.) as f32)
            },
            Vec2::from,
        );
        let rate = turn / window;
        self.angular_velocity = self.angular_velocity.lerp(rate, (dt * 15.).min(1.));
    }

    /// Advances the two movement filters and the HUD model's independent look lag.
    pub fn step(&mut self, input: &ViewmodelMotionInput<'_>) -> ViewmodelBobAndSway {
        let dt = if input.tick > 0.0 {
            ((input.tick - self.last_tick) / input.tick_rate.max(1.)) as f32
        } else {
            input.frame_sec
        };
        let angles = Vec2::new(input.yaw_deg, input.pitch_deg);
        let last = self.angles.back().map_or(angles, |(_, a)| *a);
        let change = Vec2::new(wrap_deg(angles.x - last.x), angles.y - last.y);
        let cut = self.angles.is_empty()
            || self.player_id != input.player_id
            || !(0.0..=MAX_STEP_SEC).contains(&dt)
            || change.abs().max_element() > CAMERA_CUT_DEG;
        self.last_tick = input.tick;
        if cut {
            input.player_id.clone_into(&mut self.player_id);
            self.angles.clear();
            self.clock = 0.;
            self.angles.push_back((0., angles));
            self.angular_velocity = Vec2::ZERO;
            self.last_phase = None;
            self.speed = 0.;
            self.airborne = 0.;
        } else if dt > 0. {
            self.update_look(last + change, input.packet_turn_deg, dt);
        }

        if cut || dt > 0. {
            self.update_movement(input, dt, cut);
        }
        self.pose(input)
    }

    fn update_movement(&mut self, input: &ViewmodelMotionInput<'_>, dt: f32, cut: bool) {
        // hudmodel.cpp 0x10cb2af-0x10cb3e2. Source filters the local direction
        // and horizontal speed independently, then filters the offset again.
        // Its long-frame path deliberately uses 0.8 rather than snapping.
        let weight = if cut {
            1.
        } else if dt > 0.03 {
            0.8
        } else {
            dt / 0.03
        };
        let velocity = Vec2::from(input.horizontal_velocity);
        // The packet accumulator already accounts for m_flMaxSpeed, including
        // changes of weapon and scope. Recover its derivative across phase wraps.
        let relative = input.stride_phase.zip(self.last_phase).map_or_else(
            || (velocity.length() / 250.).min(1.),
            |(now, prev)| ((now - prev).rem_euclid(1.) * STRIDE_CYCLE_SEC / dt).min(1.),
        );
        self.last_phase = input.stride_phase;
        let dir = velocity
            .extend(input.vertical_speed)
            .normalize_or_zero()
            .truncate();
        let (s, c) = input.yaw_deg.to_radians().sin_cos();
        let local = Vec2::new(dir.dot(Vec2::new(c, s)), dir.dot(Vec2::new(-s, c)));
        self.direction = self.direction.lerp(local * relative, weight);
        self.speed += (relative - self.speed) * weight;

        // hudmodel.cpp 0x10cb41f-0x10cb56f. One lateral cycle and two
        // vertical impulses. Only horizontal swing is gated by ground contact.
        let angle = input.stride_phase.unwrap_or(0.) * std::f32::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        let swing = sin * self.speed;
        let grounded = if input.on_ground { swing } else { 0. };
        let target = Vec3::new(
            -0.4 * self.direction.y - 0.15 * grounded,
            -0.5 * self.speed + 0.12 * swing * cos,
            2. * self.direction.x.abs() - 0.1 * grounded,
        );
        self.movement = self.movement.lerp(target, weight);

        // 0x10cb11d-0x10cb1a7: approach 2 in air and 0 on landing by 0.1
        // per presentation. A fractional scrub after an already sampled
        // capture frame must not integrate a second full frame.
        let fraction = if !cut && input.frame_sec > 0. {
            (dt / input.frame_sec).min(1.)
        } else {
            1.
        };
        let delta = if input.on_ground { -0.1 } else { 0.1 };
        self.airborne = (self.airborne + delta * fraction).clamp(0., 2.);
    }

    fn pose(&mut self, input: &ViewmodelMotionInput<'_>) -> ViewmodelBobAndSway {
        let pitch = input.pitch_deg.to_radians();
        let camera = Quat::from_rotation_x(pitch);
        let lift = (self.airborne * 0.2).to_radians();
        // The air displacement is world vertical. The movement offset uses
        // the pitched basis, before adding gait yaw/pitch/roll (0x10cb577).
        let mut offset =
            Quat::from_rotation_x(lift) * self.movement - camera * Vec3::Y * (0.4 * self.airborne);
        let pitch_delta = lift + (0.4 * self.movement.y).to_radians();
        let yaw_delta = (0.3 * self.movement.x).to_radians();
        let roll_delta = (-0.5 * self.movement.y).to_radians();
        let orientation =
            |yaw, up| camera * Quat::from_rotation_y(yaw) * Quat::from_rotation_x(up - pitch);
        let facing = orientation(yaw_delta, pitch_delta);
        let lag = self.angular_velocity * (LOOK_LAG_SEC * std::f32::consts::PI / 180.);
        let delayed = orientation(yaw_delta - lag.x, pitch_delta + lag.y);
        let look = delayed * Vec3::NEG_Z - facing * Vec3::NEG_Z;
        self.look_offset = look.truncate();
        offset += look;

        // The root mirrors the geometry. Counter-mirror observer-relative
        // motion so both hands follow the same camera trajectory.
        let sign = if input.left_handed { -1.0 } else { 1.0 };
        let rotation = facing * Quat::from_rotation_z(roll_delta);
        offset.x *= sign;
        ViewmodelBobAndSway {
            offset,
            rotation: Quat::from_xyzw(rotation.x, sign * rotation.y, sign * rotation.z, rotation.w),
        }
    }
}

/// Builds the warm flickering POV point light for a held Molotov's burning cloth wick, pulled
/// camera-side of the bottle neck so the player's gloves and bottle catch warm firelight.
#[must_use]
pub fn pov_molotov_wick_light(
    wick_world: Vec3,
    eye_world: Vec3,
    time_sec: f32,
) -> DynamicPointLight {
    let light_pos = wick_world + (eye_world - wick_world) * 0.35 + Vec3::Y * 1.5;
    let flicker = 0.84 + 0.16 * ((time_sec * 19.0).sin() * 0.6 + (time_sec * 37.0).cos() * 0.4);
    DynamicPointLight {
        position: light_pos,
        inverse_square: false,
        radius: 68.0,
        color: Vec3::new(1.0, 0.54, 0.16),
        intensity: 2.3 * flicker,
    }
}
