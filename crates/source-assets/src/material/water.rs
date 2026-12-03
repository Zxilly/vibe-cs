//! What a `csgo_water_fancy` material stores, as the parameters of the scene's
//! water shading. Names and defaults follow the uniforms of
//! `ValveResourceFormat` `csgo_water_fancy.frag.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
use serde::{Deserialize, Serialize};

use super::{Params, srgb_to_linear};
use crate::{
    Result, SourceAssetError,
    map_scene::{Water, WaterParams, WaterSkyboxFade},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaterFoamCausticsParams<T> {
    pub(crate) foam_texture: Option<T>,
    pub(crate) debris_normal_texture: Option<T>,
    pub(crate) caustics_enabled: bool,
    pub(crate) caustics_strength: f32,
    pub(crate) foam_scale: f32,
    /// Width of the shoreline transition in the water shader's depth units.
    pub(crate) foam_depth: f32,
    pub(crate) foam_range: [f32; 2],
    pub(crate) foam_wobble: f32,
    pub(crate) foam_color: [f32; 3],
    pub(crate) debris_normal_strength: f32,
    pub(crate) caustic_uv_scale: f32,
    pub(crate) caustic_distortion: f32,
    pub(crate) caustic_sharpness: f32,
    pub(crate) caustic_depth_falloff: f32,
    pub(crate) caustic_shadow_cutoff: f32,
    pub(crate) caustics_tint: [f32; 3],
}

pub(crate) fn foam_caustics(params: &Params<'_>) -> Result<WaterFoamCausticsParams<String>> {
    let number = |name, default| params.number(name, default);
    let edge_hardness = number("g_flEdgeHardness", 10.0)?;
    Ok(WaterFoamCausticsParams {
        foam_texture: params.texture_path("g_tFoam")?,
        debris_normal_texture: params.texture_path("g_tDebrisNormal")?,
        caustics_enabled: params.integer("m_intParams", "F_CAUSTICS")? == 1,
        caustics_strength: number("g_flCausticsStrength", 40.0)?,
        foam_scale: number("g_flFoamScale", 1.0)?,
        // VRF's edge blend reaches one at depth * g_flEdgeHardness == 1.
        // csgo_water_fancy has no dedicated g_flFoamDepth parameter.
        foam_depth: if edge_hardness > 0.0 {
            edge_hardness.recip()
        } else {
            0.0
        },
        foam_range: [number("g_flFoamMin", 0.0)?, number("g_flFoamMax", 1.0)?],
        foam_wobble: number("g_flFoamWobble", 1.0)?,
        foam_color: params.rgb("g_vFoamColor", 0.7)?.map(srgb_to_linear),
        debris_normal_strength: number("g_flDebrisNormalStrength", 1.0)?,
        caustic_uv_scale: number("g_flCausticUVScaleMultiple", 2.5)?,
        caustic_distortion: number("g_flCausticDistortion", 0.5)?,
        caustic_sharpness: number("g_flCausticSharpness", 0.5)?,
        caustic_depth_falloff: number("g_flCausticDepthFallOffDistance", 100.0)?,
        caustic_shadow_cutoff: number("g_flCausticShadowCutOff", 0.2)?,
        caustics_tint: params.rgb("g_vCausticsTint", 0.5)?,
    })
}

/// The water of a material and how far its surface is raised above the mesh.
/// The depth is left zero: it is measured where the surface is placed.
pub(super) fn water(params: &Params<'_>) -> Result<(Water<String>, f32)> {
    let waves = params.texture("g_tWavesNormalHeight")?.ok_or_else(|| {
        SourceAssetError::InvalidKv3("water material names no wave texture".to_owned())
    })?;
    let number = |name, default| params.number(name, default);
    let linear = |stored: [f32; 3]| stored.map(|channel| srgb_to_linear(channel.max(0.0)));
    let plane_offset = number("g_flWaterPlaneOffset", 0.0)?;
    let fade_range = number("g_flSkyBoxFadeRange", 0.0)?;
    let skybox_fade = if (0.0..=1.0).contains(&fade_range) && fade_range > 0.0 {
        let min = params.pair("g_vMapUVMin", 0.0)?;
        let max = params.pair("g_vMapUVMax", 0.0)?;
        (max[0] > min[0] && max[1] > min[1]).then_some(WaterSkyboxFade {
            min,
            max,
            range: fade_range,
        })
    } else {
        None
    };
    let water = Water {
        waves: waves.to_owned(),
        debris: params.texture("g_tDebris")?.map(str::to_owned),
        params: WaterParams {
            depth: 0.0,
            plane_offset,
            glossiness: number("g_flGlossiness", 0.75)?.clamp(0.0, 1.0),
            max_depth: number("g_flWaterMaxDepth", 100.0)?,
            fog_color: linear(params.rgb("g_vWaterFogColor", 0.5)?),
            fog_strength: number("g_flWaterFogStrength", 0.5)?,
            // The shader uses this one as stored.
            decay_color: params.rgb("g_vWaterDecayColor", 1.0)?,
            decay_strength: number("g_flWaterDecayStrength", 8.0)?,
            fog_shadow_strength: number("g_flWaterFogShadowStrength", 0.5)?,
            darkening: number("g_flUnderwaterDarkening", 0.6)?,
            wave_scale: params.pair("g_vWaveScale", 15.0)?,
            direction: number("g_flWaterInitialDirection", 1.5)?,
            speed: number("g_flWavesSpeed", 1.0)?,
            iterations: u8::try_from(params.integer_or("g_nWaveIterations", 3)?.clamp(1, 4))
                .expect("clamped to 1..=4"),
            frequency_weights: [
                number("g_flLowFreqWeight", 0.5)?,
                number("g_flMedFreqWeight", 0.5)?,
                number("g_flHighFreqWeight", 0.5)?,
            ],
            phase_offset: number("g_flWavesPhaseOffset", 0.4)?,
            sharpness: number("g_flWavesSharpness", 0.5)?,
            normal_strength: number("g_flWavesNormalStrength", 1.0)?,
            roughness: [
                number("g_flWaterRoughnessMin", 0.25)?,
                number("g_flWaterRoughnessMax", 1.0)?,
            ],
            debris_range: [number("g_flDebrisMin", 0.0)?, number("g_flDebrisMax", 1.0)?],
            debris_scale: number("g_flDebrisScale", 1.0)?,
            debris_sharpness: number("g_flDebrisEdgeSharpness", 10.0)?,
            debris_reflectance: number("g_flDebrisReflectance", 0.1)?,
            debris_tint: linear(params.rgb("g_vDebrisTint", 0.7)?),
            reflectance: number("g_flReflectance", 0.2)?,
            fresnel_exponent: number("g_flFresnelExponent", 5.0)?,
            specular_power: number("g_flSpecularPower", 300.0)?,
            skybox_fade,
        },
    };
    Ok((water, plane_offset))
}
