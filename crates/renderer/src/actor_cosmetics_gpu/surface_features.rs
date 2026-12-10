//! `F_SELF_ILLUM` / `F_DETAIL_TEXTURE` uniform packing for `shaders/actor_pbr.wgsl`.
//!
//! Provenance: no new constants are introduced; the math mirrors the world path so actor and
//! map surfaces respond identically.
//! - Self-illum (`csgo_weapon` / `csgo_vertexlitgeneric` `F_SELF_ILLUM`): the
//!   `map_full.wgsl` "Self-Illumination" term
//!   `mask.rgb * mix(1, albedo, saturate(albedo_factor)) * linear_tint * scale * exp2(brightness)`.
//!   `g_vSelfIllumTint` is authored as a colour-picker (sRGB) value and is linearised with the
//!   sRGB EOTF exactly like `source-assets/src/material/params.rs` does for world materials.
//! - Detail UV: `detail_transform(.., environment = false)` in
//!   `source-assets/src/map_render/material.rs` (rotation in degrees about the origin, then
//!   scale and offset).
//! - Detail blend: the `F_DETAIL_TEXTURE == 1` (Mod2X) branch of `map_full.wgsl`.

use vibe_cs_source_assets::{NativeActorDetailTexture, NativeActorSelfIllum};

use super::{ActorPbrMaterialUniforms, FLAG_HAS_DETAIL, FLAG_HAS_SELF_ILLUM};

/// `F_DETAIL_TEXTURE` combo value for Mod2X (`map_render/material.rs`: `1 => DetailMode::Mod2x`).
/// It is the only detail combo authored by installed `characters/` and `weapons/` materials
/// (`weapons/keychains/drboom/materials/kc_db_8ball.vmat`).
pub(super) const DETAIL_MODE_MOD2X: u32 = 1;

/// IEC 61966-2-1 sRGB EOTF (same transfer as `source-assets` `srgb_to_linear`).
pub(super) fn srgb_to_linear(c: f32) -> f32 {
    let c = c.max(0.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// `[lin_r, lin_g, lin_b, brightness_stops]` and `[albedo_factor, scale, scroll_u, scroll_v]`,
/// the same lanes as the world `self_illum_tint` / `self_illum_params` uniforms.
pub(super) fn pack_self_illum(si: &NativeActorSelfIllum) -> ([f32; 4], [f32; 4]) {
    let [r, g, b] = si.tint.map(srgb_to_linear);
    (
        [r, g, b, si.brightness],
        [
            si.albedo_factor,
            si.scale,
            si.scroll_speed[0],
            si.scroll_speed[1],
        ],
    )
}

/// Affine detail UV rows `[a, b, c, 0]` / `[d, e, f, blend_factor]` so that
/// `detail_uv = (dot(row0.xyz, (u, v, 1)), dot(row1.xyz, (u, v, 1)))`.
pub(super) fn pack_detail(detail: &NativeActorDetailTexture) -> ([f32; 4], [f32; 4]) {
    let [sx, sy] = detail.scale;
    let [ox, oy] = detail.offset;
    // Exact quarter turns avoid `sin(pi)` round-off, as in `map_render/material.rs`.
    let (sin, cos) = match detail.rotation.rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        _ => detail.rotation.to_radians().sin_cos(),
    };
    (
        [cos * sx, -sin * sy, ox, 0.0],
        [sin * sx, cos * sy, oy, detail.blend_factor],
    )
}

/// Writes self-illum / detail lanes and feature flags. Materials without either feature keep
/// the zeroed default lanes and their flag bits clear, so the shader skips both branches.
/// Detail is only enabled for the shipped Mod2X combo with a resolved `g_tDetail`.
pub(super) fn apply_surface_features(
    uniforms: &mut ActorPbrMaterialUniforms,
    flags: &mut u32,
    self_illum: Option<&NativeActorSelfIllum>,
    detail: Option<&NativeActorDetailTexture>,
    has_detail_texture: bool,
) {
    if let Some(si) = self_illum {
        *flags |= FLAG_HAS_SELF_ILLUM;
        (uniforms.self_illum_tint, uniforms.self_illum_params) = pack_self_illum(si);
    }
    if let Some(d) = detail
        && d.mode == DETAIL_MODE_MOD2X
        && has_detail_texture
    {
        *flags |= FLAG_HAS_DETAIL;
        (uniforms.detail_u, uniforms.detail_v) = pack_detail(d);
    }
}
