//! CS2 1.42.0.1 water material bindings from `csgo_water_fancy` 5c-2 and `csgo_water` 19-4.
use serde::{Deserialize, Serialize};

use super::{Params, srgb_to_linear};
use crate::{
    Result, SourceAssetError,
    map_scene::{Water, WaterParams, WaterSkyboxFade},
};

pub(crate) const WATER_BLUE_NOISE: &str = "textures/dev/blue_noise_256.vtex";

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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FancyWaterParams {
    pub(crate) waves_height_offset: f32,
    pub(crate) waves_normal_jitter: f32,
    pub(crate) reflection_distance_effect: f32,
    pub(crate) edge_shape_effect: f32,
    pub(crate) edge_hardness: f32,
    pub(crate) debris_wobble: f32,
    pub(crate) debris_oilyness: f32,
    pub(crate) cube_intensity: f32,
    pub(crate) environment_brightness: f32,
    pub(crate) cube_roughness: [f32; 2],
    pub(crate) triplanar_caustics: bool,
    pub(crate) specular_normal_multiple: f32,
    pub(crate) specular_bloom_threshold: f32,
    pub(crate) specular_bloom_strength: f32,
    pub(crate) ssr: Option<WaterSsrParams>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaterSsrParams {
    pub(crate) steps: u16,
    pub(crate) step_size: f32,
    pub(crate) jitter: f32,
    pub(crate) thickness: f32,
    pub(crate) brightness: f32,
    pub(crate) boost_threshold: f32,
    pub(crate) boost: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FlowWater<T> {
    pub(crate) flow_map: T,
    pub(crate) noise_map: T,
    #[serde(flatten)]
    pub(crate) params: FlowWaterParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FlowWaterParams {
    pub(crate) world_position_scale: f32,
    pub(crate) world_uv_scale: f32,
    pub(crate) normal_uv_scale: f32,
    pub(crate) noise_uv_scale: f32,
    pub(crate) time_scale: f32,
    pub(crate) phase_interval: f32,
    pub(crate) scroll_distance: f32,
    pub(crate) lerp_exponent: f32,
    pub(crate) noise_strength: f32,
    pub(crate) bump_strength: f32,
    pub(crate) refraction_amount: f32,
    pub(crate) clip_adjustment: f32,
    pub(crate) depth_start: f32,
    pub(crate) depth_end: f32,
    pub(crate) refraction_tint: [f32; 3],
    pub(crate) reflection_direction: [f32; 3],
    pub(crate) reflection_color: [f32; 3],
    pub(crate) reflection_power: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum WaterShader<T> {
    Fancy(FancyWaterParams),
    Flow(FlowWater<T>),
}

pub(crate) fn fancy_params(params: &Params<'_>) -> Result<FancyWaterParams> {
    let number = |name, default| params.number(name, default);
    let ssr = if params.integer("m_intParams", "F_REFLECTION_TYPE")? == 2 {
        Some(WaterSsrParams {
            steps: u16::try_from(params.integer_or("g_nSSRMaxForwardSteps", 20)?)
                .map_err(|_| SourceAssetError::InvalidKv3("invalid SSR step count".into()))?,
            step_size: number("g_flSSRStepSize", 0.1)?,
            jitter: number("g_flSSRSampleJitter", 0.02)?,
            thickness: number("g_flSSRMaxThickness", 4.0)?,
            brightness: number("g_flSSRBrightness", 1.0)?,
            boost_threshold: number("g_flSSRBoostThreshold", 1.0)?,
            boost: number("g_flSSRBoost", 0.0)?,
        })
    } else {
        None
    };
    // g_vRoughness is populated by a VFX expression in both water programs.
    let roughness = (1.0 - number("g_flGlossiness", 0.75)?).max(0.01);
    Ok(FancyWaterParams {
        waves_height_offset: number("g_flWavesHeightOffset", 1.0)?,
        waves_normal_jitter: number("g_flWavesNormalJitter", 0.1)?,
        reflection_distance_effect: number("g_flReflectionDistanceEffect", 0.5)?,
        edge_shape_effect: number("g_flEdgeShapeEffect", 1.0)?,
        edge_hardness: number("g_flEdgeHardness", 10.0)?,
        debris_wobble: number("g_flDebrisWobble", 1.0)?,
        debris_oilyness: number("g_flDebrisOilyness", 0.1)?,
        cube_intensity: number("g_flLowEndCubeMapIntensity", 1.0)?,
        environment_brightness: number("g_flEnvironmentMapBrightness", 1.0)?,
        cube_roughness: [roughness; 2],
        triplanar_caustics: params.flag("g_bUseTriplanarCaustics")?,
        specular_normal_multiple: number("g_flSpecularNormalMultiple", 2.0)?,
        specular_bloom_threshold: number("g_flSpecularBloomBoostThreshold", 0.7)?,
        specular_bloom_strength: number("g_flSpecularBloomBoostStrength", 100.0)?,
        ssr,
    })
}

fn required_texture(params: &Params<'_>, name: &str) -> Result<String> {
    params.texture_path(name)?.ok_or_else(|| {
        SourceAssetError::InvalidKv3(format!("water material names no {name} texture"))
    })
}

fn flow_params(params: &Params<'_>) -> Result<FlowWater<String>> {
    let number = |name, default| params.number(name, default);
    let phase_interval = number("g_flNormalFlowTimeIntervalInSeconds", 0.4)?;
    let depth_start = number("g_flWaterStart", 0.0)?;
    let depth_end = number("g_flWaterDepth", 35.0)?;
    let world_uv_scale = number("g_flWorldUvScale", 0.1)?;
    let normal_uv_scale = number("g_flNormalUvScale", 1.0)?;
    if phase_interval <= 0.0
        || depth_end <= depth_start
        || world_uv_scale == 0.0
        || normal_uv_scale == 0.0
    {
        return Err(SourceAssetError::InvalidKv3(
            "invalid water flow interval, scale or depth range".into(),
        ));
    }
    Ok(FlowWater {
        flow_map: required_texture(params, "g_tFlow")?,
        noise_map: required_texture(params, "g_tNoise")?,
        params: FlowWaterParams {
            world_position_scale: number("g_flWorldPositionScale", 1.0)?,
            // Both authored UV scales are inverted by their VFX expressions.
            world_uv_scale: world_uv_scale.recip(),
            normal_uv_scale: normal_uv_scale.recip(),
            noise_uv_scale: number("g_flNoiseUvScale", 1.0)?,
            time_scale: number("g_flFlowTimeScale", 1.0)?,
            phase_interval,
            scroll_distance: number("g_flNormalFlowUvScrollDistance", 0.25)?,
            lerp_exponent: number("g_flNormalFlowLerpExp", 1.0)?,
            noise_strength: number("g_flNoiseStrength", 1.0)?,
            bump_strength: number("g_flBumpStrength", 1.0)?,
            refraction_amount: number("g_flRefractionAmount", 1.0)?,
            clip_adjustment: number("g_flRefractionClipPlaneAdjust", 0.0)?,
            depth_start,
            depth_end,
            refraction_tint: params.rgb("g_vRefractionTint", 1.0)?.map(srgb_to_linear),
            reflection_direction: params
                .vector("g_vReflectionDir")?
                .map_or([0.0, 0.0, 1.0], |[x, y, z, _]| [x, y, z]),
            reflection_color: params.rgb("g_vReflectionColor", 1.0)?.map(srgb_to_linear),
            reflection_power: number("g_flReflectionPower", 1.0)?,
        },
    })
}

pub(crate) fn foam_caustics(params: &Params<'_>) -> Result<WaterFoamCausticsParams<String>> {
    let number = |name, default| params.number(name, default);
    let edge_hardness = fancy_params(params)?.edge_hardness;
    Ok(WaterFoamCausticsParams {
        foam_texture: params.texture_path("g_tFoam")?,
        debris_normal_texture: params.texture_path("g_tDebrisNormal")?,
        caustics_enabled: params.integer("m_intParams", "F_CAUSTICS")? == 1,
        caustics_strength: number("g_flCausticsStrength", 40.0)?,
        foam_scale: number("g_flFoamScale", 1.0)?,
        // Store the depth at which the g_flEdgeHardness term reaches one.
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
    let shader = if params.flag("F_FLOW_NORMALS")? {
        WaterShader::Flow(flow_params(params)?)
    } else {
        WaterShader::Fancy(fancy_params(params)?)
    };
    let (texture, max_depth) = match &shader {
        WaterShader::Flow(flow) => ("g_tNormal", flow.params.depth_end * 0.01),
        WaterShader::Fancy(_) => (
            "g_tWavesNormalHeight",
            params.number("g_flWaterMaxDepth", 100.0)?,
        ),
    };
    let waves = required_texture(params, texture)?;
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
        waves,
        shader,
        debris: params.texture("g_tDebris")?.map(str::to_owned),
        params: WaterParams {
            depth: 0.0,
            plane_offset,
            glossiness: number("g_flGlossiness", 0.75)?.clamp(0.0, 1.0),
            max_depth,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kv3Value as Kv;

    type ParameterGroup<'a> = (&'a str, &'a str, &'a [(&'a str, Kv)]);

    fn params(groups: &[ParameterGroup<'_>]) -> Kv {
        Kv::Object(
            groups
                .iter()
                .map(|(group, field, values)| {
                    let items = values.iter().map(|(name, value)| {
                        Kv::Object(
                            [
                                ("m_name".into(), Kv::String((*name).into())),
                                ((*field).into(), value.clone()),
                            ]
                            .into(),
                        )
                    });
                    ((*group).into(), Kv::Array(items.collect()))
                })
                .collect(),
        )
    }

    #[test]
    fn selects_ssr_only_for_reflection_type_two() {
        for reflection in [1, 2] {
            let data = params(&[
                (
                    "m_intParams",
                    "m_nValue",
                    &[
                        ("F_REFLECTION_TYPE", Kv::Integer(reflection)),
                        ("g_nSSRMaxForwardSteps", Kv::Integer(17)),
                    ],
                ),
                (
                    "m_floatParams",
                    "m_flValue",
                    &[
                        ("g_flWavesHeightOffset", Kv::Float(1.75)),
                        ("g_flDebrisWobble", Kv::Float(0.25)),
                        ("g_flSSRStepSize", Kv::Float(0.125)),
                    ],
                ),
            ]);
            let decoded = fancy_params(&Params(&data)).unwrap();
            assert_eq!(decoded.waves_height_offset, 1.75);
            assert_eq!(decoded.debris_wobble, 0.25);
            assert_eq!(
                decoded.ssr.map(|ssr| ssr.steps),
                (reflection == 2).then_some(17)
            );
            assert_eq!(
                decoded.ssr.map(|ssr| ssr.step_size),
                (reflection == 2).then_some(0.125)
            );
        }
    }

    #[test]
    fn reads_flow_textures_and_checks_the_phase_interval() {
        for interval in [0.0, 1.0] {
            let data = params(&[
                (
                    "m_intParams",
                    "m_nValue",
                    &[("F_FLOW_NORMALS", Kv::Integer(1))],
                ),
                (
                    "m_textureParams",
                    "m_pValue",
                    &[
                        ("g_tNormal", Kv::String("normal.vtex".into())),
                        ("g_tFlow", Kv::String("flow.vtex".into())),
                        ("g_tNoise", Kv::String("noise.vtex".into())),
                    ],
                ),
                (
                    "m_floatParams",
                    "m_flValue",
                    &[
                        ("g_flNormalFlowTimeIntervalInSeconds", Kv::Float(interval)),
                        ("g_flNormalFlowLerpExp", Kv::Float(2.0)),
                        ("g_flWaterDepth", Kv::Float(50.0)),
                    ],
                ),
            ]);
            let decoded = water(&Params(&data));
            if interval == 0.0 {
                assert!(decoded.is_err());
            } else {
                let (surface, lift) = decoded.unwrap();
                let flow = flow_params(&Params(&data)).unwrap();
                assert_eq!(flow.flow_map, "flow.vtex");
                assert_eq!(flow.noise_map, "noise.vtex");
                assert_eq!(flow.params.lerp_exponent, 2.0);
                assert_eq!(surface.waves, "normal.vtex");
                assert_eq!(surface.params.max_depth, 0.5);
                assert_eq!(lift, 0.0);
            }
        }
    }
}
