//! POV weapon optics, zoom FOV transitions, eye height, bob/sway, and flashbang alpha math.

use glam::{EulerRot, Mat4, Quat, Vec3};
use vibe_cs_source_assets::NativeIronsightOpacity;

use super::helpers::smoothstep01;
use super::{ITEM_AUG, ITEM_AWP, ITEM_G3SG1, ITEM_SCAR20, ITEM_SG553, ITEM_SSG08, POV_UNZOOMED_FOV};
// ---------------------------------------------------------------------------
// POV Optics, Bob/Sway, Eye Height, Aim Punch, and Flash Math
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PovWeaponOptics {
    pub zoom1_fov: f32,
    pub zoom2_fov: Option<f32>,
    /// Source VData zoom transition durations indexed by destination zoom level `(0, 1, 2)`.
    pub zoom_time: [f32; 3],
    pub hide_viewmodel_when_zoomed: bool,
}

#[must_use]
pub const fn pov_weapon_optics(item_def: u16) -> Option<PovWeaponOptics> {
    match item_def {
        ITEM_AWP => Some(PovWeaponOptics {
            zoom1_fov: 40.0,
            zoom2_fov: Some(10.0),
            zoom_time: [0.05, 0.05, 0.05],
            hide_viewmodel_when_zoomed: true,
        }),
        ITEM_SSG08 | ITEM_SCAR20 | ITEM_G3SG1 => Some(PovWeaponOptics {
            zoom1_fov: 40.0,
            zoom2_fov: Some(15.0),
            zoom_time: [0.05, 0.05, 0.05],
            hide_viewmodel_when_zoomed: true,
        }),
        ITEM_AUG | ITEM_SG553 => Some(PovWeaponOptics {
            zoom1_fov: 45.0,
            zoom2_fov: None,
            zoom_time: [0.06, 0.10, 0.0],
            hide_viewmodel_when_zoomed: false,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PovZoomTransition {
    pub item_def: u16,
    pub from_level: u8,
    pub to_level: u8,
    pub elapsed_sec: f32,
}

pub(super) fn zoom_progress(item_def: u16, to_level: u8, elapsed_sec: f32) -> f32 {
    let duration = pov_weapon_optics(item_def)
        .and_then(|o| o.zoom_time.get(usize::from(to_level)).copied())
        .unwrap_or(0.0);
    if duration > 0.0 {
        smoothstep01((elapsed_sec / duration).clamp(0.0, 1.0))
    } else {
        1.0
    }
}

/// Resolves CS2 horizontal 4:3 FOV for a zoomed weapon (with optional smooth zoom transition).
#[must_use]
pub fn pov_zoom_fov(
    item_def: u16,
    zoom_level: u8,
    transition: Option<PovZoomTransition>,
) -> f32 {
    let target_for = |lvl: u8| -> f32 {
        let Some(opt) = pov_weapon_optics(item_def) else {
            return POV_UNZOOMED_FOV;
        };
        match lvl {
            1 => opt.zoom1_fov,
            2 => opt.zoom2_fov.unwrap_or(POV_UNZOOMED_FOV),
            _ => POV_UNZOOMED_FOV,
        }
    };
    let target = target_for(zoom_level);
    if let Some(tr) = transition {
        let start = target_for(tr.from_level);
        start + (target - start) * zoom_progress(item_def, tr.to_level, tr.elapsed_sec)
    } else {
        target
    }
}

/// Evaluates Source 2 `$ent_ironsight` material opacity modulation for AUG/SG553 lenses.
#[must_use]
pub fn pov_ironsight_opacity(opacity: NativeIronsightOpacity, ironsight: f32) -> f32 {
    let cover = (1.0 - ironsight).clamp(0.0, 1.0);
    match opacity {
        NativeIronsightOpacity::Constant { value } => value,
        NativeIronsightOpacity::IronsightPower { exponent } => cover.powf(exponent),
        NativeIronsightOpacity::IronsightScale { scale } => cover * scale,
    }
}

/// Resolves CS2 POV eye height in Source units (`64.093811` standing, `46.044968` crouched).
#[must_use]
pub fn solve_pov_eye_height(duck: f32, duck_view_offset: Option<f32>) -> f32 {
    if let Some(off) = duck_view_offset
        && (45.5..=65.0).contains(&off)
    {
        return off;
    }
    let d = if duck.is_finite() {
        duck.clamp(0.0, 1.0)
    } else {
        0.0
    };
    64.0 - 18.0 * d
}

/// Resolves POV camera angles with CS2 aim-punch applied (Source degrees, +pitch down).
#[must_use]
pub fn solve_pov_camera_angles(
    yaw_deg: f32,
    pitch_deg: f32,
    aim_punch_pitch: f32,
    aim_punch_yaw: f32,
) -> (f32, f32) {
    let yaw = (yaw_deg + aim_punch_yaw + 180.0).rem_euclid(360.0) - 180.0;
    let pitch = (pitch_deg + aim_punch_pitch).clamp(-89.9, 89.9);
    (yaw, pitch)
}

/// Camera-local viewmodel bob & sway displacement (Source units & degrees).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ViewmodelBobAndSway {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    pub roll_deg: f32,
}

impl ViewmodelBobAndSway {
    /// Converts bob & sway into a camera-local `Mat4` composed after view-punch & profile offset.
    #[must_use]
    pub fn to_matrix(&self) -> Mat4 {
        let rot = Quat::from_euler(
            EulerRot::XYZ,
            self.pitch_deg.to_radians(),
            self.yaw_deg.to_radians(),
            self.roll_deg.to_radians(),
        );
        Mat4::from_rotation_translation(rot, Vec3::new(self.x, self.y, self.z))
    }
}

/// Evaluates CS2 velocity bob, crouch dampening, air dip, and angular look sway.
#[must_use]
pub fn solve_viewmodel_bob_and_sway(
    horizontal_speed: f32,
    vertical_speed: f32,
    airborne: bool,
    duck: f32,
    yaw_velocity_deg_per_sec: f32,
    pitch_velocity_deg_per_sec: f32,
    source_time_sec: f32,
) -> ViewmodelBobAndSway {
    let movement = (horizontal_speed / 250.0).clamp(0.0, 1.0);
    let crouch = duck.clamp(0.0, 1.0);
    let phase = std::f32::consts::TAU * 1.7 * source_time_sec;
    let stride = if airborne {
        0.0
    } else {
        movement * (1.0 - 0.55 * crouch)
    };
    let turn = (yaw_velocity_deg_per_sec / 360.0).clamp(-1.0, 1.0);
    let look = (pitch_velocity_deg_per_sec / 360.0).clamp(-1.0, 1.0);
    let air = if airborne {
        (vertical_speed / 260.0).clamp(-1.0, 1.0)
    } else {
        0.0
    };

    ViewmodelBobAndSway {
        x: 0.44 * stride * phase.sin() - 0.62 * turn,
        y: 0.32 * stride * (2.0 * phase).cos() - 0.33 * look - 0.55 * air - 0.14 * crouch,
        z: 0.28 * stride * (2.0 * phase).sin(),
        yaw_deg: -1.8 * turn,
        pitch_deg: 0.65 * stride * (2.0 * phase).sin() - 1.6 * look + 1.1 * air,
        roll_deg: 0.85 * stride * phase.sin() - 1.2 * turn,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PovFlashMode {
    #[default]
    Observer,
    InEye,
}

/// State driving the CS2 POV scope, rifle red-dot sight, and flashbang overlay pass.
#[derive(Debug, Clone, Default)]
pub struct PovOverlayState {
    pub weapon_item: Option<u16>,
    pub zoom_level: u8,
    pub scope_alpha: f32,
    pub scope_transition: Option<PovZoomTransition>,
    /// Optional custom RGB dot color in display sRGB `[0, 1]` (defaults to CS2 green `[0.32, 1.0, 0.09]`).
    pub rifle_dot_color: Option<[f32; 3]>,
    /// Normalized weapon inaccuracy `[0, 1]` driving scope reticle & red-dot blur.
    pub scope_inaccuracy: f32,
    /// Normalized movement speed `[0, 1]` driving peripheral/reticle blur.
    pub movement: f32,
    /// Seconds of flash blind remaining.
    pub flash_remaining: f32,
    /// Peak CS2 flash alpha byte `[0, 255]`.
    pub flash_max_alpha: f32,
    /// Total flash duration in seconds when known from demo onset.
    pub flash_duration: Option<f32>,
    /// Tick when the active flashbang detonated (identifies matching afterimage capture).
    pub flash_onset_tick: Option<f64>,
    /// When set, captures the live scene into the flash afterimage texture at the end of this frame.
    pub flash_capture_onset_tick: Option<f64>,
    pub flash_view_id: Option<String>,
    pub flash_mode: PovFlashMode,
    /// Observer flash scale `[0, 1]` (defaults to `0.6`).
    pub observer_flash_opacity: Option<f32>,
    /// Low-HP / damage / underwater / inside-smoke first-person screen states.
    pub screen: super::PovScreenState,
}

/// Computes `(flash_alpha, screenshot_afterimage_alpha)` for either Observer or In-Eye flash mode.
#[must_use]
pub fn pov_flash_alphas(state: &PovOverlayState) -> (f32, f32) {
    if !(state.flash_remaining > 0.0 && state.flash_max_alpha > 0.0) {
        return (0.0, 0.0);
    }
    let peak = (state.flash_max_alpha / 255.0).clamp(0.0, 1.0);
    let duration = state
        .flash_duration
        .filter(|d| *d > 0.0)
        .unwrap_or_else(|| state.flash_remaining.max(2.0));
    match state.flash_mode {
        PovFlashMode::InEye => {
            let fade_sec = if let Some(dur) = state.flash_duration.filter(|d| *d > 0.0) {
                (dur - (dur / 4.0).min(0.5)).max(1e-4)
            } else {
                0.75
            };
            let flash_a = peak * smoothstep01((state.flash_remaining / fade_sec).clamp(0.0, 1.0));
            let shot_a = peak * smoothstep01((state.flash_remaining / duration).clamp(0.0, 1.0));
            (flash_a, shot_a)
        }
        PovFlashMode::Observer => {
            let obs_opacity = state.observer_flash_opacity.unwrap_or(0.6).clamp(0.0, 1.0);
            let obs = 0.12 * obs_opacity * peak;
            let rem = (state.flash_remaining / duration.clamp(1e-4, 2.0)).clamp(0.0, 1.0);
            let flash_a = obs * rem.powi(3);
            let shot_a = obs * smoothstep01((state.flash_remaining / duration).clamp(0.0, 1.0));
            (flash_a, shot_a)
        }
    }
}

/// Returns `true` when the active zoom hides the first-person viewmodel (AWP/SSG08/SCAR20/G3SG1).
#[must_use]
pub fn should_hide_viewmodel_for_zoom(item_def: Option<u16>, zoom_level: u8) -> bool {
    if zoom_level == 0 {
        return false;
    }
    item_def
        .and_then(pov_weapon_optics)
        .is_some_and(|o| o.hide_viewmodel_when_zoomed)
}
