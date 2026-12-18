//! `F_SELF_ILLUM` / `F_DETAIL_TEXTURE` readers for actor and weapon materials.
//!
//! Provenance: parameter names come from installed CS2 `pak01_dir.vpk`
//! (`survey::survey_surface_feature_params`): `weapon_c4`,
//! `stattrak_module_display`, `weapon_molotov_broken_glass` (`csgo_weapon`),
//! `weapon_molotov_flame` (`csgo_vertexlitgeneric`) and `kc_db_8ball`
//! (`F_DETAIL_TEXTURE`). Every installed material that enables a feature
//! authors all of its parameters, so the fallbacks below are only the
//! multiplicative/additive identities (never observed in shipped data).
//! `F_CLEARCOAT` is enabled by no `characters/` or `weapons/` material and is
//! therefore not read.

use std::collections::HashMap;

use super::material_params::{TextureRole, load_texture};
use crate::{
    NativeTexture, Result,
    native_actors::{
        Source,
        skins::SurfaceParams,
        types::{NativeActorDetailTexture, NativeActorSelfIllum},
    },
};

/// `F_SELF_ILLUM` scalars; `mask` is filled by [`resolve`].
pub(super) fn self_illum(params: &SurfaceParams) -> Option<NativeActorSelfIllum> {
    params.enabled("F_SELF_ILLUM").then(|| {
        let [red, green, blue] = params.vector("g_vSelfIllumTint", [1.0; 3]);
        let scroll = params.vector("g_vSelfIllumScrollSpeed", [0.0; 2]);
        NativeActorSelfIllum {
            mask: None,
            tint: [red, green, blue],
            brightness: params.vector("g_flSelfIllumBrightness", [0.0])[0],
            scale: params.vector("g_flSelfIllumScale", [1.0])[0],
            albedo_factor: params.vector("g_flSelfIllumAlbedoFactor", [0.0])[0],
            scroll_speed: scroll,
        }
    })
}

/// `F_DETAIL_TEXTURE` scalars; `texture` is filled by [`resolve`]. Gated on
/// the combo, not on `g_tDetail` (81 weapon materials carry the default
/// detail texture with the combo off).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "F_DETAIL_TEXTURE is a small non-negative combo index"
)]
pub(super) fn detail(params: &SurfaceParams) -> Option<NativeActorDetailTexture> {
    let mode = params.vector("F_DETAIL_TEXTURE", [0.0])[0];
    (mode > 0.0).then(|| {
        let scale = params.vector("g_vDetailTexCoordScale", [1.0; 2]);
        let offset = params.vector("g_vDetailTexCoordOffset", [0.0; 2]);
        NativeActorDetailTexture {
            mode: mode as u32,
            texture: None,
            blend_factor: params.vector("g_fDetailBlendFactor", [1.0])[0],
            scale,
            offset,
            rotation: params.vector("g_flDetailTexCoordRotation", [0.0])[0],
            mask_by_tint_mask: params.enabled("g_bMaskDetailTextureByTintMask"),
        }
    })
}

/// Reads both features and loads their textures through the shared,
/// deduplicated texture cache (mask linear, detail colour).
pub(super) fn resolve(
    source: &Source,
    params: &SurfaceParams,
    edge: u32,
    indices: &mut HashMap<(String, TextureRole, u32), usize>,
    textures: &mut Vec<NativeTexture>,
) -> Result<(
    Option<NativeActorSelfIllum>,
    Option<NativeActorDetailTexture>,
)> {
    let mut illum = self_illum(params);
    if let Some(illum) = illum.as_mut() {
        illum.mask = load_texture(
            source,
            params.texture("g_tSelfIllumMask"),
            TextureRole::Occlusion,
            edge,
            indices,
            textures,
        )?;
    }
    let mut detail = detail(params);
    if let Some(detail) = detail.as_mut() {
        detail.texture = load_texture(
            source,
            params.texture("g_tDetail"),
            TextureRole::Colour,
            edge,
            indices,
            textures,
        )?;
    }
    Ok((illum, detail))
}
