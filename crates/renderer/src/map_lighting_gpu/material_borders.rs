//! `csgo_environment_blend` layer-border and `csgo_water_fancy` caustic extras packed into
//! [`MapMaterialUniforms`] (968dc392 `mapWetness.ts::bindBorderRoughness` layout).

use vibe_cs_source_assets::NativeHeightLayer;

use super::uniforms::MapMaterialUniforms;

/// Border color mode meaning "no `g_vLayerBorderTint`" in `hb_tint_border`.
pub(super) const BORDER_COLOR_NONE: f32 = -1.0;

/// Packs `NativeLayerBorder` of height-blend layers 1 and 2 (layer 0 has no lower seam).
pub(super) fn pack_layer_borders(layers: &[NativeHeightLayer], u: &mut MapMaterialUniforms) {
    u.border_color = [[0.0, 0.0, 0.0, BORDER_COLOR_NONE]; 2];
    for (slot, layer) in layers.iter().skip(1).take(2).enumerate() {
        let Some(b) = layer.border_roughness else {
            continue;
        };
        u.border_shape[slot] = [b.roughness.unwrap_or(0.0), b.spread, b.softness, b.offset];
        u.border_layer[slot] = [
            b.layer_amount[0],
            b.layer_amount[1],
            f32::from(u8::from(b.tint_mask)),
            1.0,
        ];
        u.border_flags[slot] = f32::from(u8::from(b.roughness.is_some()));
        if let Some(c) = b.color {
            u.border_color[slot] = [c.tint[0], c.tint[1], c.tint[2], f32::from(c.mode)];
        }
    }
}

/// Packs `g_flCausticDistortion`, `g_flCausticShadowCutOff` and `g_vCausticsTint`.
pub(super) fn pack_caustics_ext(
    distortion: f32,
    shadow_cutoff: f32,
    tint: [f32; 3],
    u: &mut MapMaterialUniforms,
) {
    u.water_caustic_ext = [distortion, shadow_cutoff, 0.0, 0.0];
    u.water_caustic_tint = [tint[0], tint[1], tint[2], 0.0];
}
