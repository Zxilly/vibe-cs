//! What a `csgo_water_fancy` material stores, as the parameters of the scene's
//! water shading. Names and defaults follow the uniforms of
//! `ValveResourceFormat` `csgo_water_fancy.frag.slang`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Foam, ripples, refraction, screen-space reflection and caustics are not
//! modelled; water of reflection type 2 reflects its environment map alone.

use super::{Params, srgb_to_linear};
use crate::{
    Result, SourceAssetError,
    map_scene::{Water, WaterParams},
};

/// The water of a material and how far its surface is raised above the mesh.
/// The depth is left zero: it is measured where the surface is placed.
pub(super) fn water(params: &Params<'_>) -> Result<(Water<String>, f32)> {
    let waves = params.texture("g_tWavesNormalHeight")?.ok_or_else(|| {
        SourceAssetError::InvalidKv3("water material names no wave texture".to_owned())
    })?;
    let number =
        |name: &str, default: f32| -> Result<f32> { Ok(params.float(name)?.unwrap_or(default)) };
    let color = |name: &str, default: f32| -> Result<[f32; 3]> {
        Ok(params
            .vector(name)?
            .map_or([default; 3], |[r, g, b, _]| [r, g, b]))
    };
    let linear = |stored: [f32; 3]| stored.map(|channel| srgb_to_linear(channel.max(0.0)));
    let water = Water {
        waves: waves.to_owned(),
        debris: params.texture("g_tDebris")?.map(str::to_owned),
        // Picked where the surface is placed.
        capture: None,
        params: WaterParams {
            depth: 0.0,
            max_depth: number("g_flWaterMaxDepth", 100.0)?,
            fog_color: linear(color("g_vWaterFogColor", 0.5)?),
            fog_strength: number("g_flWaterFogStrength", 0.5)?,
            // The shader uses this one as stored.
            decay_color: color("g_vWaterDecayColor", 1.0)?,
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
            debris_tint: linear(color("g_vDebrisTint", 0.7)?),
            reflectance: number("g_flReflectance", 0.2)?,
            fresnel_exponent: number("g_flFresnelExponent", 5.0)?,
            specular_power: number("g_flSpecularPower", 300.0)?,
            specular_normal_multiple: number("g_flSpecularNormalMultiple", 2.0)?,
            bloom_boost_strength: number("g_flSpecularBloomBoostStrength", 100.0)?,
            bloom_boost_threshold: number("g_flSpecularBloomBoostThreshold", 0.7)?,
            reflection_type: u8::try_from(
                params
                    .integer("m_intParams", "F_REFLECTION_TYPE")?
                    .clamp(0, 2),
            )
            .expect("clamped to 0..=2"),
            simple_sky_reflection: linear(color("g_vSimpleSkyReflectionColor", 1.0)?),
            environment_brightness: number("g_flEnvironmentMapBrightness", 1.0)?,
            glossiness: number("g_flGlossiness", 0.75)?,
            reflection_distance: number("g_flReflectionDistanceEffect", 0.5)?,
        },
    };
    Ok((water, number("g_flWaterPlaneOffset", 0.0)?))
}
