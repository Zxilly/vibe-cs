use super::vpcf::{
    Range, array, control_index, field_number, flag, operation, string, value_range,
};
use crate::Kv3Value;
use serde::{Deserialize, Serialize};

/// Compiled `C_OP_RenderTrails` inputs shared by extraction and playback.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent VPCF renderer flags"
)]
pub struct NativeTrail {
    pub duration: Option<Range>,
    pub length_scale: f32,
    pub min_length: f32,
    pub max_length: f32,
    pub length_fade_in_time: f32,
    pub ignore_dt: bool,
    pub constrain_radius_to_length_ratio: f32,
    pub tail_alpha_scale: Option<f32>,
    pub clamp_v: bool,
    pub clamp_uv: bool,
    pub effects_bloom: bool,
    pub self_illum: Option<f32>,
    pub overbright: Option<f32>,
    pub scale_offset_v: Range,
    pub sequence: [u8; 2],
    pub animation_rate: Option<f32>,
    pub fit_lifetime: bool,
    pub yaw: Option<Range>,
    pub fade_out: Option<f32>,
    pub varying_rate: Option<Range>,
    /// Period, active interval and particles/second for gated continuous emitters.
    pub bursts: Vec<[f32; 3]>,
    pub flip_uv_based_on_pitch_yaw: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feathering_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feathering_min_dist: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feathering_max_dist: Option<f32>,
    pub textures: Vec<String>,
}

impl NativeTrail {
    pub(super) fn read(
        data: &Kv3Value,
        renderer: &Kv3Value,
        duration: Option<Range>,
        yaw: Option<Range>,
    ) -> Self {
        let initializers = array(data, "m_Initializers");
        let operators = array(data, "m_Operators");
        let emitters = array(data, "m_Emitters");
        let controls = array(renderer, "m_vecTexturesInput")
            .first()
            .and_then(|v| v.get("m_TextureControls"));
        let sequence = operation(initializers, "C_INIT_RandomSequence");
        let varying_rate = operation(emitters, "C_OP_ContinuousEmitter")
            .and_then(|op| op.get("m_flEmitRate"))
            .filter(|v| string(v, "m_nRandomMode") == Some("PF_RANDOM_MODE_VARYING"))
            .and_then(value_range);
        let bursts = emitters
            .iter()
            .filter_map(|op| {
                Some([
                    field_number(op, "m_flOpFadeOscillatePeriod")?,
                    field_number(op, "m_flOpEndFadeOutTime")?,
                    field_number(op, "m_flEmitRate")?,
                ])
            })
            .collect();
        // particles.dll C_OP_RenderTrails default constructor, RVA 0x2d1c11.
        Self {
            duration,
            length_scale: field_number(renderer, "m_flLengthScale").unwrap_or(1.0),
            min_length: field_number(renderer, "m_flMinLength").unwrap_or(0.0),
            max_length: field_number(renderer, "m_flMaxLength").unwrap_or(2000.0),
            length_fade_in_time: field_number(renderer, "m_flLengthFadeInTime").unwrap_or(0.0),
            ignore_dt: flag(renderer, "m_bIgnoreDT"),
            constrain_radius_to_length_ratio: field_number(
                renderer,
                "m_flConstrainRadiusToLengthRatio",
            )
            .unwrap_or(1.0),
            tail_alpha_scale: field_number(renderer, "m_flTailAlphaScale"),
            clamp_v: flag(renderer, "m_bClampV"),
            clamp_uv: flag(renderer, "m_bClampUV"),
            effects_bloom: flag(renderer, "m_bOnlyRenderInEffectsBloomPass"),
            self_illum: field_number(renderer, "m_flSelfIllumAmount"),
            overbright: field_number(renderer, "m_flOverbrightFactor"),
            scale_offset_v: [
                controls
                    .and_then(|v| field_number(v, "m_flFinalTextureScaleV"))
                    .unwrap_or(1.0),
                controls
                    .and_then(|v| field_number(v, "m_flFinalTextureOffsetV"))
                    .unwrap_or(0.0),
            ],
            sequence: ["m_nSequenceMin", "m_nSequenceMax"]
                .map(|k| sequence.and_then(|op| control_index(op, k)).unwrap_or(0)),
            animation_rate: field_number(renderer, "m_flAnimationRate"),
            fit_lifetime: string(renderer, "m_nAnimationType")
                == Some("ANIMATION_TYPE_FIT_LIFETIME"),
            yaw,
            fade_out: operation(operators, "C_OP_FadeOutSimple")
                .and_then(|op| field_number(op, "m_flFadeOutTime"))
                .or_else(|| {
                    operation(operators, "C_OP_FadeAndKill")
                        .and_then(|op| field_number(op, "m_flStartFadeOutTime"))
                        .map(|start| 1.0 - start)
                }),
            varying_rate,
            bursts,
            flip_uv_based_on_pitch_yaw: flag(renderer, "m_bFlipUVBasedOnPitchYaw"),
            feathering_mode: string(renderer, "m_nFeatheringMode").map(str::to_owned),
            feathering_min_dist: field_number(renderer, "m_flFeatheringMinDist"),
            feathering_max_dist: field_number(renderer, "m_flFeatheringMaxDist"),
            textures: array(renderer, "m_vecTexturesInput")
                .iter()
                .filter_map(|entry| string(entry, "m_hTexture"))
                .map(str::to_owned)
                .collect(),
        }
    }
}
