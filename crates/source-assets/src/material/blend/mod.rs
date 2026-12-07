//! The further layers of a material: how they are laid out, weighted and
//! colour corrected.
//!
//! Parameter names, defaults and formulas follow `ValveResourceFormat`
//! (`csgo_environment_blend`, `csgo_lightmappedgeneric` and
//! `csgo_simple_2way_blend` shaders, `utils.slang` texture coordinate
//! transforms and `VfxEvalFunctions.cs`), revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../../licenses/ValveResourceFormat-MIT.txt.

use super::{Params, srgb_to_linear};
use crate::{
    Result,
    map_scene::{
        Affine, Blend, BlendMask, Border, Channel, ColorMatrix, ColorOverlay, Facing, HeightLayer,
        LayerParams, MaskParams, OverlayParams, Softness,
    },
};

mod color;
mod transform;

pub(crate) use color::{ColorAdjust, LayerBorder, LayerOcclusion};
pub(super) use transform::{Pivot, compose, named_transform, two_texture};

use color::{LayerSurface, layer_border};
use transform::{TransformNames, transform};

const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
const SAME_COLOR: ColorMatrix = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

fn layer_float(params: &Params<'_>, name: &str, layer: usize, default: f32) -> Result<f32> {
    Ok(params.float(&format!("{name}{layer}"))?.unwrap_or(default))
}

/// A tint stored as sRGB, as linear colour.
fn linear_color(params: &Params<'_>, name: &str, default: f32) -> Result<[f32; 3]> {
    Ok(params
        .vector(name)?
        .map_or([default; 3], |[r, g, b, _]| [r, g, b])
        .map(|channel| srgb_to_linear(channel.max(0.0))))
}

/// The blend of a material and, for height blends, the colour adjustment of
/// each layer. A material that names no texture for a further layer is drawn as
/// its first layer.
pub(super) fn blend(
    shader: &str,
    params: &Params<'_>,
) -> Result<Option<(Blend<String>, Vec<ColorAdjust>)>> {
    Ok(match shader {
        "csgo_environment" => height(params, 1)?,
        "csgo_environment_blend" => height(
            params,
            if params.flag("F_ENABLE_LAYER_3")? {
                3
            } else {
                2
            },
        )?,
        "csgo_lightmappedgeneric" if params.integer("m_intParams", "F_LAYERS")? > 0 => {
            layered(params)?.map(|blend| (blend, Vec::new()))
        }
        "csgo_simple_2way_blend" => two_way(params)?.map(|blend| (blend, Vec::new())),
        // The decal is laid out on the second set unless the material says
        // otherwise.
        "csgo_vertexlitgeneric" | "csgo_complex"
            if params.flag("F_DECAL_TEXTURE")?
                && params.integer_or("g_bUseSecondaryUvForDecal", 1)? != 0 =>
        {
            params
                .texture("g_tDecal")?
                .map(|texture| {
                    let multiply = params.integer("m_intParams", "F_DECAL_BLEND_MODE")? != 0;
                    Ok::<_, crate::SourceAssetError>((
                        Blend::Decal {
                            texture: texture.to_owned(),
                            multiply,
                        },
                        Vec::new(),
                    ))
                })
                .transpose()?
        }
        _ => None,
    })
}

/// Both environment shaders share the first height, tint, and surface inputs.
fn height(params: &Params<'_>, count: usize) -> Result<Option<(Blend<String>, Vec<ColorAdjust>)>> {
    let mut layers = Vec::with_capacity(count);
    let mut adjust = Vec::with_capacity(count);
    let new_blending = params.flag("F_USE_NEW_BLENDING")?;
    for k in 1..=count {
        let (Some(texture), Some(height)) = (
            params.texture(&format!("g_tColor{k}"))?,
            params.texture(&format!("g_tHeight{k}"))?,
        ) else {
            return Ok(None);
        };
        let number =
            |name: &str, default: f32| -> Result<f32> { layer_float(params, name, k, default) };
        let uv_set = uv_set(params.integer_or(&format!("g_nUVSet{k}"), 1)?);
        let uv = environment_transform(params, k, uv_set)?;
        adjust.push(ColorAdjust::read(params, k)?);
        // The first layer is never laid over another.
        let upper = |name: &str, default: f32| -> Result<f32> {
            if k == 1 {
                Ok(default)
            } else {
                number(name, default)
            }
        };
        let facing = if k > 1 && params.flag(&format!("F_BLEND_BY_FACING_DIRECTION_{k}"))? {
            Some(facing(params, k)?)
        } else {
            None
        };
        layers.push(HeightLayer {
            texture: texture.to_owned(),
            height: height.to_owned(),
            params: LayerParams {
                distance_softness: if k == 1 && count > 1 {
                    params.float("g_flBlendSoftnessDistanceModifierStrength")?
                } else {
                    None
                },
                uv_set,
                uv,
                correct: None,
                tinted: SAME_COLOR,
                tint_mask: [
                    number("g_fTintMaskContrast", 1.0)?,
                    number("g_fTintMaskBrightness", 1.0)?,
                ],
                model_tint: params.integer_or(&format!("g_bModelTint{k}"), 1)? != 0,
                vertex_color_mode: match params
                    .integer("m_intParams", &format!("g_nVertexColorMode{k}"))?
                {
                    0 => 0,
                    2 => 2,
                    // Any other mode behaves as the unmasked one.
                    _ => 1,
                },
                height_scale: number("g_flHeightMapScale", 1.0)?,
                height_zero: number("g_flHeightMapZeroPoint", 0.5)?,
                softness: upper("g_flBlendSoftness", 0.01)?,
                mask_with_height: upper("g_flMaskWithHeight", 0.0)?,
                underlying: upper("g_flUnderlyingHeightMapInfluence", 1.0)?,
                color_overlay: upper("g_flColorOverlay", 0.0)?,
                color_replace: upper("g_flColorReplace", 1.0)?,
                facing,
                border_roughness: layer_border(params, k)?,
                occlusion: Some(LayerOcclusion {
                    levels: params
                        .vector(&format!("g_vAmbientOcclusionLevels{k}"))?
                        .map_or([0.0, 0.5, 1.0], |[min, exponent, max, _]| {
                            [min, exponent, max]
                        }),
                    combine: upper("g_flAOCombine", 0.0)?,
                    replace: upper("g_flAOReplace", 1.0)?,
                    surface: LayerSurface::read(params, k)?,
                }),
            },
        });
    }
    Ok(Some((
        Blend::Height {
            new_blending,
            color_tint: linear_color(params, "g_vColorTint", 1.0)?,
            model_tint_amount: if params.flag("F_NOTINT")? {
                0.0
            } else {
                params.float("g_flModelTintAmount")?.unwrap_or(1.0)
            },
            layers,
            overlay: overlay(params, new_blending)?,
        },
        adjust,
    )))
}

/// 0 is a projection along the world axes, 2 the second set, anything else the
/// first.
fn uv_set(value: i64) -> u8 {
    match value {
        0 => 0,
        2 => 2,
        _ => 1,
    }
}

/// The transform of a height layer's set. A projected layer only scales.
pub(super) fn environment_transform(params: &Params<'_>, k: usize, uv_set: u8) -> Result<Affine> {
    layer_transform(
        params,
        uv_set,
        &TransformNames {
            rotation: &format!("g_flTexCoordRotation{k}"),
            scale: &format!("g_vTexCoordScale{k}"),
            center: &format!("g_vTexCoordCenter{k}"),
            offset: &format!("g_vTexCoordOffset{k}"),
        },
    )
}

fn layer_transform(params: &Params<'_>, set: u8, names: &TransformNames<'_>) -> Result<Affine> {
    if set == 0 {
        let [u, v] = params.pair(names.scale, 1.0)?;
        return Ok([u, 0.0, 0.0, 0.0, v, 0.0]);
    }
    transform(params, names, Pivot::Primary)
}

fn facing(params: &Params<'_>, k: usize) -> Result<Facing> {
    let [x, y, z, _] = params
        .vector(&format!("g_vFacingDirection{k}"))?
        .unwrap_or([0.0, 0.0, 1.0, 0.0]);
    // As the shader does, so that normalising cannot fail.
    let z = if z == 0.0 { 0.0001 } else { z };
    let length = (x * x + y * y + z * z).sqrt();
    Ok(Facing {
        direction: [x / length, y / length, z / length],
        spread: params
            .float(&format!("g_flFacingDirectionMaskSpread{k}"))?
            .unwrap_or(0.5),
        softness: params
            .float(&format!("g_vFacingDirectionMaskSoftness{k}"))?
            .unwrap_or(0.1),
    })
}

/// The shared colour variation of the height layers.
fn overlay(params: &Params<'_>, new_blending: bool) -> Result<Option<ColorOverlay<String>>> {
    if !params.flag("F_SHARED_COLOR_OVERLAY")? {
        return Ok(None);
    }
    let Some(texture) = params.texture("g_tSharedColorOverlay")? else {
        return Ok(None);
    };
    let uv_set = uv_set(params.integer_or("g_nColorOverlayUVSet", 2)?);
    let uv = layer_transform(
        params,
        uv_set,
        &TransformNames {
            rotation: "g_flOverlayTexCoordRotation",
            scale: "g_vOverlayTexCoordScale",
            center: "g_vOverlayTexCoordCenter",
            offset: "g_vOverlayTexCoordOffset",
        },
    )?;
    let triple = |name: &str, default: f32| -> Result<[f32; 3]> {
        Ok(params
            .vector(name)?
            .map_or([default; 3], |[r, g, b, _]| [r, g, b]))
    };
    let (layer_strength, mask_strength) = if new_blending {
        (
            triple("g_vColorOverlayLayerStrengths", 1.0)?,
            triple("g_vColorOverlayTintMaskStrengths", 0.0)?,
        )
    } else {
        // The older blend names one layer, or zero for all of them, for each.
        let mode = params.integer("m_intParams", "g_nColorOverlayMode")?;
        let masked = params.integer("m_intParams", "g_nColorOverlayTintMask")?;
        let on = |setting: i64, layer: i64| {
            if setting == 0 || setting == layer {
                1.0
            } else {
                0.0
            }
        };
        (
            [on(mode, 1), on(mode, 2), on(mode, 3)],
            [on(masked, 1), on(masked, 2), on(masked, 3)],
        )
    };
    Ok(Some(ColorOverlay {
        texture: texture.to_owned(),
        params: OverlayParams {
            uv_set,
            uv,
            layer_strength,
            mask_strength,
            darkness: params.float("g_flOverlayDarknessContrast")?.unwrap_or(1.0),
            brightness: params
                .float("g_flOverlayBrightnessContrast")?
                .unwrap_or(1.0),
        },
    }))
}

/// The two layers of `csgo_lightmappedgeneric`. The second layer and the mask
/// are transformed on top of the first layer's transform.
fn layered(params: &Params<'_>) -> Result<Option<Blend<String>>> {
    let Some(layer2) = params.texture("g_tLayer2Color")? else {
        return Ok(None);
    };
    let transforms = params.flag("F_TEXTURETRANSFORMS")?;
    let named = |names: &TransformNames<'_>| -> Result<Affine> {
        if transforms {
            transform(params, names, Pivot::Secondary)
        } else {
            Ok(IDENTITY)
        }
    };
    let layer1_uv = named(&TransformNames {
        rotation: "g_flLayer1TexCoordRotation",
        scale: "g_vLayer1TexCoordScale",
        center: "g_vLayer1TexCoordCenter",
        offset: "g_vLayer1TexCoordOffset",
    })?;
    let layer2_uv = compose(
        layer1_uv,
        named(&TransformNames {
            rotation: "g_flLayer2TexCoordRotation",
            scale: "g_vLayer2TexCoordScale",
            center: "g_vLayer2TexCoordCenter",
            offset: "g_vLayer2TexCoordOffset",
        })?,
    );
    // 0 weighs by paint alone; 1 takes softness from the mask's red channel; 2
    // and 3 a constant one, with the mask in green or alpha, and a border.
    let fancy = params.integer("m_intParams", "F_FANCY_BLENDING")?;
    let mask = match params.texture("g_tBlendModulation")? {
        Some(texture) if fancy > 0 => {
            let uv = compose(
                layer1_uv,
                named(&TransformNames {
                    rotation: "g_flBlendModulateTexCoordRotation",
                    scale: "g_vBlendModulateTexCoordScale",
                    center: "g_vBlendModulateTexCoordCenter",
                    offset: "g_vBlendModulateTexCoordOffset",
                })?,
            );
            let number = |name: &str, default: f32| -> Result<f32> {
                Ok(params.float(name)?.unwrap_or(default))
            };
            let softness = if fancy == 1 {
                Softness::MaskRed
            } else {
                Softness::Constant {
                    value: number("g_flBlendSoftness", 0.5)?,
                }
            };
            let border = if fancy > 1 {
                Some(Border {
                    offset: number("g_flLayerBorderOffset", 0.0)?,
                    softness: number("g_flLayerBorderSoftness", 0.5)?,
                    strength: number("g_flLayerBorderStrength", 0.5)?,
                    tint: linear_color(params, "g_vLayerBorderTint", 1.0)?,
                })
            } else {
                None
            };
            Some(BlendMask {
                texture: texture.to_owned(),
                params: MaskParams {
                    channel: if fancy == 3 { Channel::A } else { Channel::G },
                    uv,
                    softness,
                    border,
                },
            })
        }
        _ => None,
    };
    Ok(Some(Blend::Mask {
        layer2: layer2.to_owned(),
        layer1_uv,
        layer2_uv,
        tint1: linear_color(params, "g_vLayer1Tint", 1.0)?,
        tint2: linear_color(params, "g_vLayer2Tint", 1.0)?,
        mask,
    }))
}

/// `csgo_simple_2way_blend`: the second layer and the mask share one scale on
/// top of the material's own transform, and the paint's alpha softens the edge.
fn two_way(params: &Params<'_>) -> Result<Option<Blend<String>>> {
    let (Some(layer2), Some(mask)) = (params.texture("g_tColorB")?, params.texture("g_tMask")?)
    else {
        return Ok(None);
    };
    let layer1_uv = transform(
        params,
        &TransformNames {
            rotation: "g_flTexCoordRotation",
            scale: "g_vTexCoordScale",
            center: "g_vTexCoordCenter",
            offset: "g_vTexCoordOffset",
        },
        Pivot::Primary,
    )?;
    let [u, v] = params.pair("g_vTexCoordScale2", 1.0)?;
    let layer2_uv = compose(layer1_uv, [u, 0.0, 0.0, 0.0, v, 0.0]);
    Ok(Some(Blend::Mask {
        layer2: layer2.to_owned(),
        layer1_uv,
        layer2_uv,
        tint1: [1.0; 3],
        tint2: [1.0; 3],
        mask: Some(BlendMask {
            texture: mask.to_owned(),
            params: MaskParams {
                channel: Channel::R,
                uv: layer2_uv,
                softness: Softness::PaintAlpha,
                border: None,
            },
        }),
    }))
}
