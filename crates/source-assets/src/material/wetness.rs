//! CS2 environment wetness, following Source 2 Viewer's reconstruction of
//! the compiled shaders (Renderer/Shaders/common/wetness.slang, MIT).

use serde::{Deserialize, Serialize};

use super::{Params, blend::environment_transform, srgb_to_linear};
use crate::{
    Result,
    map_scene::{Affine, Blend},
};

const WAVES: &str = "materials/dev/water_waves.vtex";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Wetness<T> {
    pub(crate) waves: T,
    /// A single layer samples its own height; terrain reuses its blend samples.
    pub(crate) height: Option<WetHeight<T>>,
    #[serde(flatten)]
    pub(crate) params: WetnessParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WetnessParams {
    pub(crate) darkening: [f32; 3],
    pub(crate) sediment_tint: [f32; 3],
    pub(crate) sediment_opacity: f32,
    /// Authored height. The VFX binding resolves it as `height * 2 - 1`.
    pub(crate) sediment_height: f32,
    pub(crate) puddle_height: f32,
    pub(crate) puddle_strength: f32,
    pub(crate) puddle_softness: f32,
    pub(crate) puddle_roughness: f32,
    pub(crate) edge_strength: f32,
    pub(crate) edge_spread: f32,
    pub(crate) edge_softness: f32,
    pub(crate) sheen_strength: f32,
    pub(crate) horizontal_tolerance: f32,
    pub(crate) underlying_height_influence: f32,
    pub(crate) rain_strength: f32,
    pub(crate) ripple_strength: f32,
    pub(crate) vertical_puddles: bool,
    pub(crate) adjust_height: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WetHeight<T> {
    pub(crate) texture: T,
    pub(crate) uv: Affine,
    pub(crate) uv_set: u8,
    pub(crate) scale: f32,
    pub(crate) zero: f32,
}

impl<T> Wetness<T> {
    pub(crate) fn try_map<U>(
        &self,
        mut texture: impl FnMut(&T) -> Result<U>,
    ) -> Result<Wetness<U>> {
        Ok(Wetness {
            waves: texture(&self.waves)?,
            height: self
                .height
                .as_ref()
                .map(|height| -> Result<_> {
                    Ok(WetHeight {
                        texture: texture(&height.texture)?,
                        uv: height.uv,
                        uv_set: height.uv_set,
                        scale: height.scale,
                        zero: height.zero,
                    })
                })
                .transpose()?,
            params: self.params,
        })
    }
}

pub(super) fn decode(
    shader: &str,
    params: &Params<'_>,
    blend: Option<&Blend<String>>,
) -> Result<Option<Box<Wetness<String>>>> {
    if !matches!(shader, "csgo_environment" | "csgo_environment_blend")
        || !params.flag("F_WETNESS")?
    {
        return Ok(None);
    }
    let read =
        |name, default| Ok::<_, crate::SourceAssetError>(params.float(name)?.unwrap_or(default));
    let height = if matches!(blend, Some(Blend::Height { .. })) {
        None
    } else if let Some(texture) = params.texture("g_tHeight1")? {
        // The selected mesh UV set is already the main stream for a single layer.
        let uv_set = u8::from(params.integer_or("g_nUVSet1", 1)? != 0);
        Some(WetHeight {
            texture: texture.to_owned(),
            uv: environment_transform(params, 1, uv_set)?,
            uv_set,
            scale: read("g_flHeightMapScale1", 1.0)?,
            zero: read("g_flHeightMapZeroPoint1", 0.5)?,
        })
    } else {
        None
    };
    let [r, g, b, _] = params
        .vector("g_vPuddleSedimentColor")?
        .unwrap_or([0.62, 0.56, 0.50, 0.0]);
    let params = WetnessParams {
        darkening: [
            read("g_flWetnessDarkeningStrength1", 1.0)?,
            read("g_flWetnessDarkeningStrength2", 1.0)?,
            read("g_flWetnessDarkeningStrength3", 1.0)?,
        ],
        sediment_tint: [r, g, b].map(srgb_to_linear),
        sediment_opacity: read("g_fPuddleSedimentOpacity", 0.25)?,
        sediment_height: read("g_fPuddleSedimentHeight", 0.9)?,
        puddle_height: read("g_fPuddleHeight", 0.5)?,
        puddle_strength: read("g_fPuddleStrength", 1.0)?,
        puddle_softness: read("g_fPuddleBlendSoftness", 0.08)?,
        puddle_roughness: read("g_fPuddleRoughness", 0.02)?,
        edge_strength: read("g_fWetEdgeStrength", 0.5)?,
        edge_spread: read("g_fWetEdgeSpread", 0.2)?,
        edge_softness: read("g_fWetEdgeSoftness", 0.2)?,
        sheen_strength: read("g_fWetnessStrength", 1.0)?,
        horizontal_tolerance: read("g_flHorizontalSurfaceTolerance", 32.0)?,
        underlying_height_influence: read("g_flWetnessUnderlyingHeightMapInfluence", 1.0)?,
        rain_strength: read("g_fRainStrength", 1.0)?,
        ripple_strength: read("g_fRippleStrength", 1.0)?,
        vertical_puddles: params.flag("g_bPuddlesOnVerticalSurfaces")?,
        adjust_height: params.flag("g_bWetnessUseHeightmapAdjustments")?,
    };
    Ok(Some(Box::new(Wetness {
        waves: WAVES.to_owned(),
        height,
        params,
    })))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WetWeather {
    pub(crate) coverage: f32,
    pub(crate) drying: f32,
    pub(crate) rain: f32,
    pub(crate) ripples: f32,
    pub(crate) direction: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BorderRoughness {
    pub(crate) roughness: f32,
    pub(crate) spread: f32,
    pub(crate) softness: f32,
    pub(crate) offset: f32,
    pub(crate) layer_amount: [f32; 2],
    pub(crate) tint_mask: bool,
}

pub(super) fn border(params: &Params<'_>, layer: usize) -> Result<Option<BorderRoughness>> {
    if layer == 1
        || !params.flag(&format!("F_BLEND_EFFECTS_{layer}"))?
        || !params.flag(&format!("F_BORDER_ROUGHNESS_{layer}"))?
    {
        return Ok(None);
    }
    let read = |name, default| {
        Ok::<_, crate::SourceAssetError>(
            params.float(&format!("{name}{layer}"))?.unwrap_or(default),
        )
    };
    Ok(Some(BorderRoughness {
        roughness: read("g_fBorderRoughness", 0.5)?,
        spread: read("g_flBorderSpread", 0.1)?,
        softness: read("g_flBorderSoftness", 0.1)?,
        offset: read("g_flBorderOffset", 0.0)?,
        layer_amount: params.pair(&format!("g_vBorderLayerAmount{layer}"), 1.0)?,
        tint_mask: params.flag(&format!("g_bBorderTintMask{layer}"))?,
    }))
}
