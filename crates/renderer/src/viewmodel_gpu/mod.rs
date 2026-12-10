//! First-person CS2 Viewmodel renderer (ViewmodelRenderer: 1024px FP arms/gloves + 2048px FP
//! weapon, nmgraph clips, independent depth clear, left-hand mirror with flipped cull winding,
//! view-punch kick, CS2 `cl_bob*` bob & exponential look lag, and 2048×2048 viewmodel self-shadow map) and
//! POV Optics & Flashbang Overlay pass (PovOverlayRenderer: sniper scope, AUG/SG553 red-dot
//! \, and CS2 white flashbang blind + captured afterimage blend).

mod helpers;
mod motion;
mod optics;
mod pov_overlay;
mod pov_overlay_pass;
mod render_pass;
mod depth_prepass;
mod renderer;
mod screen_fx;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_motion;

use glam::{Mat4, Vec4};

pub use self::motion::{
    CL_BOBAMT_LAT, CL_BOBAMT_VERT, CL_BOBCYCLE, CL_BOBUP, CS2_EYE_HEIGHT_DUCKED, CS2_EYE_HEIGHT_STANDING,
    ViewmodelMotionInput, ViewmodelMotionState, WEAPON_RECOIL_SCALE, cs2_bob_phase, cs2_duck_eye_height,
    cs2_viewmodel_bob, pov_molotov_wick_light, pov_muzzle_flash_light,
};
pub use self::optics::{
    PovFlashMode, PovOverlayState, PovWeaponOptics, PovZoomTransition, ViewmodelBobAndSway,
    pov_flash_alphas, pov_ironsight_opacity, pov_weapon_optics, pov_zoom_fov,
    should_hide_viewmodel_for_zoom, solve_pov_camera_angles, solve_pov_eye_height,
};
pub use self::pov_overlay::{PovOverlayRenderer, PovOverlayUniforms};
pub use self::screen_fx::{
    POV_DAMAGE_INDICATOR_SEC, POV_LOW_HEALTH_THRESHOLD, PovDamageHit, PovScreenState, pov_screen_fx_params,
};
pub use self::render_pass::{build_viewmodel_root_matrix, compute_viewmodel_sun_shadow_matrix};
pub use self::renderer::{ViewmodelFrameInput, ViewmodelRenderer};
/// Unzoomed CS2 horizontal 4:3 FOV in degrees.
pub const POV_UNZOOMED_FOV: f32 = 90.0;
/// Resolution of the dedicated viewmodel self-shadow depth map.
pub const VIEWMODEL_SHADOW_EDGE: u32 = 2048;

pub(crate) const VIEWMODEL_NEAR: f32 = 0.5;
pub(crate) const VIEWMODEL_FAR: f32 = 128.0;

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

