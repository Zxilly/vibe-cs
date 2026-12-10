//! CS2 first-person motion: `cl_bob*` grounded viewmodel bob, exponential look lag, eased duck eye
//! height, `weapon_recoil_scale` camera kick, and the POV muzzle-flash light.

use std::f32::consts::PI;

use glam::Vec3;

use super::optics::ViewmodelBobAndSway;
use crate::shadows_gpu::DynamicPointLight;

/// CS2 `cl_bobcycle` default (seconds per vertical bob cycle at full bob speed).
pub const CL_BOBCYCLE: f32 = 0.98;
/// CS2 `cl_bobup` default (fraction of the cycle spent on the up stroke).
pub const CL_BOBUP: f32 = 0.5;
/// CS2 `cl_bobamt_lat` default.
pub const CL_BOBAMT_LAT: f32 = 0.40;
/// CS2 `cl_bobamt_vert` default.
pub const CL_BOBAMT_VERT: f32 = 0.25;
/// CS2 `weapon_recoil_scale` default applied to the networked aim punch on the POV camera.
pub const WEAPON_RECOIL_SCALE: f32 = 2.0;
/// CS2 `C_CSPlayerPawn` standing view offset `64.093811` (Source units above the hull bottom).
pub const CS2_EYE_HEIGHT_STANDING: f32 = 64.093_81;
/// CS2 `C_CSPlayerPawn` fully ducked view offset.
pub const CS2_EYE_HEIGHT_DUCKED: f32 = 46.044_968;

/// Horizontal speed mapped to full bob (`RemapVal(speed, 0, 320, 0, 1)`).
const BOB_MAX_SPEED: f32 = 320.0;
/// Source SDK `CBaseViewModel::CalcViewModelLag` facing catch-up rate (`5.0` 1/s).
const LOOK_LAG_SPEED: f32 = 5.0;
/// Source SDK `CBaseViewModel::CalcViewModelLag` unit-vector chord threshold (`|vDiff| > 1.5`,
/// i.e. `2 * sin(theta / 2) > 1.5`) beyond which look lag catches up proportionally faster.
const LOOK_LAG_CATCHUP_CHORD: f32 = 1.5;
/// Viewmodel translation per unit of lagged facing difference (`cl_wpn_sway_scale`).
const LOOK_LAG_SWAY_SCALE: f32 = 1.6;
/// Per-frame view-angle jump treated as a camera cut (degrees).
const CAMERA_CUT_DEG: f32 = 60.0;
/// Largest demo-time step integrated in one frame; anything larger is a seek.
const MAX_STEP_SEC: f32 = 0.25;

/// Source `CalcViewModelBob` phase in `[0, 2π)` for `bob_time` over a `cycle`-second period.
#[must_use]
pub fn cs2_bob_phase(bob_time: f32, cycle: f32) -> f32 {
    let c = bob_time.rem_euclid(cycle) / cycle;
    if c < CL_BOBUP {
        PI * c / CL_BOBUP
    } else {
        PI + PI * (c - CL_BOBUP) / (1.0 - CL_BOBUP)
    }
}

/// Source `CalcViewModelBob` `(vertical, lateral)` bob for accumulated `bob_time` and speed.
#[must_use]
pub fn cs2_viewmodel_bob(bob_time: f32, horizontal_speed: f32) -> (f32, f32) {
    let amp = horizontal_speed.clamp(0.0, BOB_MAX_SPEED) * 0.005;
    let wave = |phase: f32| (amp * 0.3 + amp * 0.7 * phase.sin()).clamp(-7.0, 4.0);
    let vert = wave(cs2_bob_phase(bob_time, CL_BOBCYCLE)) * CL_BOBAMT_VERT;
    let lat = wave(cs2_bob_phase(bob_time, CL_BOBCYCLE * 2.0)) * CL_BOBAMT_LAT;
    (vert, lat)
}

/// CS2 eased stand↔duck view offset for `m_flDuckAmount` in `[0, 1]`.
#[must_use]
pub fn cs2_duck_eye_height(duck: f32) -> f32 {
    let d = if duck.is_finite() { duck.clamp(0.0, 1.0) } else { 0.0 };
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
    pub horizontal_speed: f32,
    pub vertical_speed: f32,
    pub on_ground: bool,
    pub duck: f32,
}

/// Stateful CS2 viewmodel bob phase and exponential look-lag facing (one per viewport session).
#[derive(Debug, Clone, Default)]
pub struct ViewmodelMotionState {
    player_id: Option<String>,
    last_tick: f64,
    last_angles: (f32, f32),
    lag_angles: (f32, f32),
    bob_time: f32,
}

impl ViewmodelMotionState {
    /// Forgets all history so the next step snaps lag to the view and restarts the bob phase.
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
            self.bob_time = 0.0;
        }
        let dt = if cut { 0.0 } else { dt };
        self.last_tick = input.tick;
        self.last_angles = angles;

        // Grounded bob phase advances with horizontal speed; airborne freezes it (no foot strike).
        let bob_speed = if input.on_ground { input.horizontal_speed.max(0.0) } else { 0.0 };
        self.bob_time += dt * (bob_speed / BOB_MAX_SPEED).min(1.0);
        let (vert, lat) = cs2_viewmodel_bob(self.bob_time, bob_speed);

        // Exponential facing lag with Source SDK `CalcViewModelLag` unit-vector chord catch-up.
        let (dy, dp) = self.lag_delta_deg();
        let diff_rad = dy.to_radians().hypot(dp.to_radians());
        let diff_chord = 2.0 * (0.5 * diff_rad).sin();
        let speed = LOOK_LAG_SPEED * (diff_chord / LOOK_LAG_CATCHUP_CHORD).max(1.0);
        let k = 1.0 - (-speed * dt).exp();
        self.lag_angles.0 = wrap_deg(self.lag_angles.0 + dy * k);
        self.lag_angles.1 += dp * k;
        let (dy, dp) = self.lag_delta_deg();
        let sway_x = dy.to_radians().sin() * LOOK_LAG_SWAY_SCALE;
        let sway_y = dp.to_radians().sin() * LOOK_LAG_SWAY_SCALE;

        let crouch = input.duck.clamp(0.0, 1.0);
        let air = if input.on_ground {
            0.0
        } else {
            (input.vertical_speed / 260.0).clamp(-1.0, 1.0)
        };

        // Source `AddViewmodelBob` mapped into eye space (x right, y up, -z forward).
        ViewmodelBobAndSway {
            x: lat * 0.8 + sway_x,
            y: vert * 0.1 + sway_y - 0.55 * air - 0.14 * crouch,
            z: -vert * 0.4,
            pitch_deg: vert * 0.4 - 0.06 * dp.clamp(-10.0, 10.0) + 1.1 * air,
            yaw_deg: -lat * 0.3 - 0.1 * dy.clamp(-30.0, 30.0),
            roll_deg: vert * 0.5 - 0.04 * dy.clamp(-30.0, 30.0),
        }
    }
}

/// Fraction of the muzzle -> eye segment the POV muzzle light is pulled back along. The viewmodel
/// sits below-right of the eye, so every camera-visible face `N` satisfies `N·(eye - p) > 0`; a
/// light on the bore axis at the muzzle tip lies in the plane of the receiver top / flanks
/// (`N·L <= 0`, rejected by `evaluate_dynamic_point_lights_pbr`). Pulling it 40% toward the eye
/// puts it above and camera-side of the receiver so the flash actually reaches gun and gloves.
pub(super) const POV_MUZZLE_LIGHT_PULLBACK: f32 = 0.4;
/// World-up lift (Source units) of the POV muzzle light above the pulled-back bore point.
pub(super) const POV_MUZZLE_LIGHT_LIFT: f32 = 2.0;

/// Builds the warm first-person muzzle light for the POV shooter `fire_age_sec` after the shot,
/// pulled back toward the eye (and lifted) so the receiver and hands catch the flash.
#[must_use]
pub fn pov_muzzle_flash_light(
    muzzle_world: Vec3,
    eye_world: Vec3,
    fire_age_sec: f32,
    suppressed: bool,
    bolt_action: bool,
) -> Option<DynamicPointLight> {
    let to_eye = eye_world - muzzle_world;
    let light_pos =
        muzzle_world + to_eye * POV_MUZZLE_LIGHT_PULLBACK + Vec3::Y * POV_MUZZLE_LIGHT_LIFT;
    let mut light =
        DynamicPointLight::muzzle_flash(light_pos, fire_age_sec, suppressed, bolt_action)?;
    light.color = Vec3::new(1.0, 0.62, 0.24);
    if !suppressed {
        light.intensity *= 1.35;
        light.radius = light.radius.max(80.0);
    }
    Some(light)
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
    let flicker =
        0.84 + 0.16 * ((time_sec * 19.0).sin() * 0.6 + (time_sec * 37.0).cos() * 0.4);
    DynamicPointLight {
        position: light_pos,
        radius: 68.0,
        color: Vec3::new(1.0, 0.54, 0.16),
        intensity: 2.3 * flicker,
    }
}
