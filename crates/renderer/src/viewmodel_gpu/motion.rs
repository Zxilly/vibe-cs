//! First-person motion in eye space, recoil, eye height and muzzle lighting.

use glam::{Vec2, Vec3};

use super::optics::ViewmodelBobAndSway;
use crate::shadows_gpu::DynamicPointLight;

/// CS2 `weapon_recoil_scale` default applied to the networked aim punch on the POV camera.
pub const WEAPON_RECOIL_SCALE: f32 = 2.0;
/// CS2 `C_CSPlayerPawn` standing view offset `64.093811` (Source units above the hull bottom).
pub const CS2_EYE_HEIGHT_STANDING: f32 = 64.093_81;
/// CS2 `C_CSPlayerPawn` fully ducked view offset.
pub const CS2_EYE_HEIGHT_DUCKED: f32 = 46.044_968;

// A rapid turn changes the aim before the movement basis catches up.
// Decay times are in seconds, independent of the display refresh rate.
const MOVEMENT_HEADING_SEC: f32 = 0.20;
const LOOK_LAG_SEC: f32 = 0.05;
/// Eye-space viewmodel translation per unit of lagged facing sine (`cl_wpn_sway_scale`).
const LOOK_LAG_SWAY_SCALE: f32 = 1.65;
const VELOCITY_SEC: f32 = 0.017;
const WEAPON_SEC: f32 = 0.033;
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
    /// Demo tick (`<= 0` when unavailable, in which case `wall_dt_sec` drives the step).
    pub tick: f64,
    pub tick_rate: f64,
    pub wall_dt_sec: f32,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub horizontal_velocity: [f32; 2],
    pub left_handed: bool,
    pub stride_phase: Option<f32>,
    pub vertical_speed: f32,
    pub on_ground: bool,
}

/// Filtered movement basis and optic lag for one observed player.
#[derive(Debug, Clone, Default)]
pub struct ViewmodelMotionState {
    player_id: Option<String>,
    last_tick: f64,
    last_angles: (f32, f32),
    lag_angles: (f32, f32),
    move_yaw: f32,
    velocity: Vec2,
    movement: Vec3,
    stride: Vec2,
}

impl ViewmodelMotionState {
    /// Forgets all history so the next step settles immediately at the observed velocity.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Normalized look-lag sway `[-1, 1]` (`x` right, `y` up) used for optic parallax.
    #[must_use]
    pub fn look_sway(&self) -> [f32; 2] {
        let (dy, dp) = self.lag_delta_deg();
        [
            (dy.to_radians().sin() * 4.0).clamp(-1.0, 1.0),
            (dp.to_radians().sin() * 4.0).clamp(-1.0, 1.0),
        ]
    }

    fn lag_delta_deg(&self) -> (f32, f32) {
        (
            wrap_deg(self.last_angles.0 - self.lag_angles.0),
            self.last_angles.1 - self.lag_angles.1,
        )
    }

    /// Advances bob and look lag by one frame and returns the eye-space viewmodel offset.
    pub fn step(&mut self, input: &ViewmodelMotionInput<'_>) -> ViewmodelBobAndSway {
        let angles = (input.yaw_deg, input.pitch_deg);
        let tick_rate = input.tick_rate.max(1.0);
        let dt = if input.tick > 0.0 {
            ((input.tick - self.last_tick) / tick_rate) as f32
        } else {
            input.wall_dt_sec
        };
        let jump = wrap_deg(angles.0 - self.last_angles.0)
            .abs()
            .max((angles.1 - self.last_angles.1).abs());
        let cut = self.player_id.as_deref() != Some(input.player_id)
            || !(0.0..=MAX_STEP_SEC).contains(&dt)
            || jump > CAMERA_CUT_DEG;
        if cut {
            self.player_id = Some(input.player_id.to_owned());
            self.lag_angles = angles;
            self.move_yaw = angles.0;
            self.velocity = Vec2::from(input.horizontal_velocity);
        }
        let dt = if cut { 0.0 } else { dt };
        self.last_tick = input.tick;
        self.last_angles = angles;

        let approach = |seconds: f32| {
            if cut {
                1.0
            } else {
                1.0 - (-dt / seconds).exp()
            }
        };
        self.move_yaw = wrap_deg(
            self.move_yaw + wrap_deg(angles.0 - self.move_yaw) * approach(MOVEMENT_HEADING_SEC),
        );
        let (s, c) = self.move_yaw.to_radians().sin_cos();
        self.velocity = self
            .velocity
            .lerp(input.horizontal_velocity.into(), approach(VELOCITY_SEC));
        let lateral = self.velocity.dot(Vec2::new(s, -c));
        let forward = self.velocity.dot(Vec2::new(c, s));
        self.movement = self.movement.lerp(
            Vec3::new(lateral, self.velocity.length(), forward.abs()) / 320.0,
            approach(WEAPON_SEC),
        );

        let (dy, dp) = self.lag_delta_deg();
        self.lag_angles.0 = wrap_deg(self.lag_angles.0 + dy * approach(LOOK_LAG_SEC));
        self.lag_angles.1 += dp * approach(LOOK_LAG_SEC);
        let (dy, dp) = self.lag_delta_deg();
        let sway_x = dy.to_radians().sin();
        let sway_y = dp.to_radians().sin();
        let air = if input.on_ground {
            0.0
        } else {
            (input.vertical_speed / 260.0).clamp(-1.0, 1.0)
        };

        // One lateral swing and two vertical impulses per recorded stride.
        // Filtering in Cartesian space keeps the wrap continuous at a cut.
        let target = input.stride_phase.map_or(Vec2::ZERO, |phase| {
            let angle = phase * std::f32::consts::TAU;
            Vec2::new(-angle.sin(), (angle * 2.).sin()) * (self.velocity.length() / 215.).min(1.)
        });
        self.stride = self.stride.lerp(target, approach(0.04));
        let [swing, step] = self.stride.to_array();

        // Right, up, back in Source units. The root subsequently mirrors
        // the mesh, so undo that mirror for observer-relative motion.
        let sign = if input.left_handed { -1.0 } else { 1.0 };
        let [side, speed, forward] = self.movement.to_array();
        ViewmodelBobAndSway {
            x: sign * (0.625 * side + LOOK_LAG_SWAY_SCALE * sway_x + 0.155 * swing),
            y: -0.75 * speed + LOOK_LAG_SWAY_SCALE * sway_y - 0.55 * air + 0.065 * step,
            z: 3.0 * forward + 0.10 * swing,
            pitch_deg: -0.3 * speed + 1.1 * air + 0.026 * step,
            yaw_deg: sign * (0.2 * side + 0.1 * sway_x + 0.05 * swing),
            roll_deg: sign * (0.45 * speed - 0.04 * step),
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
