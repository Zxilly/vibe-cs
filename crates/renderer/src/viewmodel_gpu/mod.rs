//! First-person CS2 arms, gloves, and weapon rendering. The viewmodel samples
//! VNMGraph clips and packet-driven movement, with independent depth, mirrored
//! culling, and camera-local recoil. POV overlays cover scopes and flashbangs.

mod depth_prepass;
mod helpers;
mod legs_pass;
mod motion;
mod optics;
mod pov_overlay;
mod pov_overlay_pass;
mod render_pass;
mod renderer;
mod screen_fx;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_motion;

use glam::{Mat4, Vec4};

pub use self::legs_pass::{FirstPersonLegsParams, FirstPersonLegsPass};
pub use self::motion::{
    CS2_EYE_HEIGHT_DUCKED, CS2_EYE_HEIGHT_STANDING, ViewmodelMotionInput, ViewmodelMotionState,
    WEAPON_RECOIL_SCALE, cs2_duck_eye_height, pov_molotov_wick_light,
};
pub use self::optics::{
    PovFlashMode, PovOverlayState, PovWeaponOptics, PovZoomTransition, ViewmodelBobAndSway,
    pov_flash_alphas, pov_ironsight_opacity, pov_weapon_optics, pov_zoom_fov,
    should_hide_viewmodel_for_zoom, solve_pov_camera_angles, solve_pov_eye_height,
};
pub use self::pov_overlay::{PovOverlayRenderer, PovOverlayUniforms};
pub use self::render_pass::build_viewmodel_root_matrix;
pub use self::renderer::{ViewmodelFrameInput, ViewmodelRenderer};
pub(crate) use self::screen_fx::{CsgoFlashbangOverlayPass, CsgoFlashbangParams};
pub use self::screen_fx::{POV_LOW_HEALTH_THRESHOLD, PovScreenState, pov_screen_fx_params};
/// Unzoomed CS2 horizontal 4:3 FOV in degrees.
pub const POV_UNZOOMED_FOV: f32 = 90.0;
// client.dll RVAs 0x126dfa and 0x126d5a register the viewmodel clip distances.
pub(crate) const VIEWMODEL_NEAR: f32 = 1.0;
pub(crate) const VIEWMODEL_FAR: f32 = 100.0;
/// viewmodel_grenade fires WPN_ACTION_COMPLETE with this much Pullpin
/// remaining, then linearly crossfades to Ready over the same interval.
pub(crate) const GRENADE_READY_BLEND_SEC: f32 = 0.2;

// CS2 weapon item definition IDs with POV optics.
pub const ITEM_AUG: u16 = 8;
pub const ITEM_AWP: u16 = 9;
pub const ITEM_G3SG1: u16 = 11;
pub const ITEM_SCAR20: u16 = 38;
pub const ITEM_SG553: u16 = 39;
pub const ITEM_SSG08: u16 = 40;
pub const ITEM_MOLOTOV: u16 = 46;

/// Maps Source 2 viewmodel space (+X forward, +Y left, +Z up) into camera eye space (-Z, -X, +Y).
pub const SOURCE_TO_EYE_MAT: Mat4 = Mat4::from_cols(
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(-1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.0, 1.0),
);

/// CS2 Classic viewmodel profile (`viewmodel_fov 68`, `offset 2.5, 0, -1.5`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewmodelProfile {
    pub fov: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub offset_z: f32,
}

/// CS2 Desktop default viewmodel profile (`viewmodel_presetpos 1`: `fov 60`, `offset 1, 1, -1`).
pub const DESKTOP_VIEWMODEL_PROFILE: ViewmodelProfile = ViewmodelProfile {
    fov: 60.0,
    offset_x: 1.0,
    offset_y: 1.0,
    offset_z: -1.0,
};

pub const CLASSIC_VIEWMODEL_PROFILE: ViewmodelProfile = ViewmodelProfile {
    fov: 68.0,
    offset_x: 2.5,
    offset_y: 0.0,
    offset_z: -1.5,
};

/// CS2 evaluates recoil as a change in Source yaw/pitch about the
/// current view. Express the rotation in eye coordinates so a non-level
/// camera also gets the corresponding roll about the viewing axis.
pub(crate) fn weapon_kick([pitch, yaw]: [f32; 2], view_pitch: f32) -> glam::Quat {
    const TRACKING: f32 = 0.65;
    let pitch = pitch.to_radians() * TRACKING;
    let yaw = yaw.to_radians() * TRACKING;
    glam::Quat::from_rotation_x(view_pitch)
        * glam::Quat::from_rotation_y(yaw)
        * glam::Quat::from_rotation_x(-view_pitch - pitch)
}
