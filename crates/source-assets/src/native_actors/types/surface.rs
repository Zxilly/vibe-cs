//! Typed `F_SELF_ILLUM` / `F_DETAIL_TEXTURE` material features. Parameter
//! names are the ones authored in installed CS2 `pak01_dir.vpk` `.vmat_c`
//! files (see `skinned::survey`); values are stored exactly as authored.

use serde::{Deserialize, Serialize};

/// `F_SELF_ILLUM` (`csgo_weapon`, `csgo_vertexlitgeneric`): C4, `StatTrak`
/// display, molotov glass/flame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeActorSelfIllum {
    /// `g_tSelfIllumMask`, decoded linear (RGB mask).
    pub mask: Option<usize>,
    /// `g_vSelfIllumTint` RGB as authored (colour-picker value).
    pub tint: [f32; 3],
    /// `g_flSelfIllumBrightness`.
    pub brightness: f32,
    /// `g_flSelfIllumScale`.
    pub scale: f32,
    /// `g_flSelfIllumAlbedoFactor`: 0 = mask/tint only, 1 = modulated by albedo.
    pub albedo_factor: f32,
    /// `g_vSelfIllumScrollSpeed` XY (UV units per second).
    pub scroll_speed: [f32; 2],
}

/// `F_DETAIL_TEXTURE` (`csgo_weapon`; e.g. `kc_db_8ball`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeActorDetailTexture {
    /// The authored `F_DETAIL_TEXTURE` combo value (selects the blend).
    pub mode: u32,
    /// `g_tDetail` colour texture.
    pub texture: Option<usize>,
    /// `g_fDetailBlendFactor`.
    pub blend_factor: f32,
    /// `g_vDetailTexCoordScale` XY.
    pub scale: [f32; 2],
    /// `g_vDetailTexCoordOffset` XY.
    pub offset: [f32; 2],
    /// `g_flDetailTexCoordRotation`.
    pub rotation: f32,
    /// `g_bMaskDetailTextureByTintMask`.
    pub mask_by_tint_mask: bool,
}
