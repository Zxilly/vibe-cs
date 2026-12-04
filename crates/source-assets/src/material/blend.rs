//! The further layers of a material: how they are laid out, weighted and
//! colour corrected.
//!
//! Parameter names, defaults and formulas follow `ValveResourceFormat`
//! (`csgo_environment_blend`, `csgo_lightmappedgeneric` and
//! `csgo_simple_2way_blend` shaders, `utils.slang` texture coordinate
//! transforms and `VfxEvalFunctions.cs`), revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.

use super::{Params, srgb_to_linear};
use crate::{
    Result,
    map_scene::{
        Affine, Blend, BlendMask, Border, Channel, ColorMatrix, ColorOverlay, Facing, HeightLayer,
        LayerParams, MaskParams, OverlayParams, Softness,
    },
};
use serde::{Deserialize, Serialize};

const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
const SAME_COLOR: ColorMatrix = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
// Rec. 709 weights, as the shaders' colour adjustment uses them.
const LUMINANCE: [f32; 3] = [0.2125, 0.7154, 0.0721];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct LayerOcclusion {
    pub(crate) levels: [f32; 3],
    pub(crate) combine: f32,
    pub(crate) replace: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    surface: Option<LayerSurface>,
}

/// Normal and roughness inputs evaluated alongside the layer AO.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LayerSurface {
    /// Normal combine/replace, then roughness combine/replace.
    composition: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bevel: Option<LayerBevel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LayerBevel {
    spread: f32,
    softness: f32,
    offset: f32,
    strength: f32,
    curve: f32,
    layer_amount: [f32; 2],
}

impl LayerSurface {
    #[expect(
        clippy::float_cmp,
        reason = "only the exact default composition is omitted"
    )]
    fn read(params: &Params<'_>, layer: usize) -> Result<Option<Self>> {
        if layer == 1 {
            return Ok(None);
        }
        let number = |name, default| layer_float(params, name, layer, default);
        let composition = [
            number("g_flNormalCombine", 0.0)?,
            number("g_flNormalReplace", 1.0)?,
            number("g_flRoughnessCombine", 0.0)?,
            number("g_flRoughnessReplace", 1.0)?,
        ];
        let strength = number("g_flBevelStrength", 0.0)?;
        let enabled = strength != 0.0
            && (params.flag(&format!("F_BLEND_EFFECTS_{layer}"))?
                || (layer == 2 && params.flag("F_BLEND_EFFECTS")?));
        let bevel = if enabled {
            Some(LayerBevel {
                spread: number("g_flBevelSpread", 0.1)?,
                softness: number("g_flBevelSoftness", 0.1)?,
                offset: number("g_flBevelOffset", 0.0)?,
                strength,
                curve: number("g_flBevelCurve", 0.0)?,
                layer_amount: params.pair(&format!("g_vBevelLayerAmount{layer}"), 1.0)?,
            })
        } else {
            None
        };
        Ok((composition != [0.0, 1.0, 0.0, 1.0] || bevel.is_some())
            .then_some(Self { composition, bevel }))
    }
}

/// The shape shared by the roughness and color effects on a layer boundary.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LayerBorder {
    spread: f32,
    softness: f32,
    offset: f32,
    layer_amount: [f32; 2],
    tint_mask: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    roughness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<BorderColor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BorderColor {
    tint: [f32; 3],
    mode: u8,
}

fn layer_border(params: &Params<'_>, layer: usize) -> Result<Option<LayerBorder>> {
    if layer == 1 {
        return Ok(None);
    }
    let legacy = layer == 2 && params.flag("F_BLEND_EFFECTS")?;
    let color_on = legacy || params.flag(&format!("F_BLEND_EFFECTS_{layer}"))?;
    let roughness = super::wetness::border(params, layer)?;
    if !color_on && roughness.is_none() {
        return Ok(None);
    }
    let suffix = layer.to_string();
    let scalar = |name, default| {
        Ok::<_, crate::SourceAssetError>(
            params.float(&format!("{name}{suffix}"))?.unwrap_or(default),
        )
    };
    let color = if color_on {
        let name = if legacy {
            "F_BORDER_BLEND_MODE".to_owned()
        } else {
            format!("F_BORDER_BLEND_MODE_{layer}")
        };
        let mode = params.integer("m_intParams", &name)?;
        Some(BorderColor {
            tint: linear_color(params, &format!("g_vBorderTint{suffix}"), 1.0)?,
            mode: match mode {
                1 => 1,
                2 => 2,
                3 => 3,
                _ => 0,
            },
        })
    } else {
        None
    };
    let amount_name = if legacy {
        "g_vBorderLayerAmount".to_owned()
    } else {
        format!("g_vBorderLayerAmount{suffix}")
    };
    Ok(Some(LayerBorder {
        spread: scalar("g_flBorderSpread", 0.1)?,
        softness: scalar("g_flBorderSoftness", 0.1)?,
        offset: scalar("g_flBorderOffset", 0.0)?,
        layer_amount: params
            .vector(&amount_name)?
            .map_or([1.0, 0.0], |[x, y, _, _]| [x, y]),
        tint_mask: params.flag(&format!("g_bBorderTintMask{suffix}"))?,
        roughness: roughness.map(|border| border.roughness),
        color,
    }))
}

/// The authored colour adjustment of one height layer. Its matrices pivot on the
/// average colour of the layer's texture, so they are made once that texture
/// has been read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ColorAdjust {
    pub(crate) contrast: f32,
    pub(crate) saturation: f32,
    pub(crate) brightness: f32,
    /// As stored; the shaders do not linearise it.
    pub(crate) tint: [f32; 3],
    /// The correction also applies where the tint mask is zero.
    pub(crate) correct_untinted: bool,
}

impl ColorAdjust {
    pub(super) fn read(params: &Params<'_>, layer: usize) -> Result<Self> {
        Ok(Self {
            contrast: layer_float(params, "g_fTextureColorContrast", layer, 1.0)?,
            saturation: layer_float(params, "g_fTextureColorSaturation", layer, 1.0)?,
            brightness: layer_float(params, "g_fTextureColorBrightness", layer, 1.0)?,
            tint: params.rgb(&format!("g_vTextureColorTint{layer}"), 1.0)?,
            correct_untinted: params.integer_or(&format!("g_nColorCorrectionMode{layer}"), 0)? == 1,
        })
    }

    /// `(correct, tinted)` of [`LayerParams`] around `average`, the linear
    /// average colour of the layer's texture.
    pub(crate) fn matrices(&self, average: [f32; 3]) -> (Option<ColorMatrix>, ColorMatrix) {
        let correction = self.correction(average);
        (
            (self.correct_untinted && correction != SAME_COLOR).then_some(correction),
            then(correction, self.tinting()),
        )
    }

    /// Contrast around the average, brightness, then saturation.
    fn correction(&self, average: [f32; 3]) -> ColorMatrix {
        let scale = self.contrast * self.brightness;
        let offset = average.map(|channel| channel * (1.0 - self.contrast) * self.brightness);
        let weights = normalised_square(LUMINANCE);
        let saturation: [[f32; 3]; 3] = std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                let own = if row == column { self.saturation } else { 0.0 };
                (1.0 - self.saturation) * weights[column] + own
            })
        });
        let mut matrix = [0.0; 12];
        for (out, rows) in matrix.as_chunks_mut::<4>().0.iter_mut().zip(saturation) {
            for column in 0..3 {
                out[column] = rows[column] * scale;
            }
            out[3] = dot(rows, offset);
        }
        matrix
    }

    /// Pulls colours toward the tint's hue in luminance terms. White is the
    /// identity.
    fn tinting(&self) -> ColorMatrix {
        let [r, g, b] = self.tint;
        let high = r.max(g).max(b);
        let low = r.min(g).min(b);
        let amount = if high == 0.0 {
            0.0
        } else {
            (high - low) / high
        };
        let weights = normalised_square(LUMINANCE);
        let mix = amount * (1.0 - amount);
        let tint_grey = dot(weights, self.tint);
        let mut matrix = [0.0; 12];
        for (row, out) in matrix.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            for column in 0..3 {
                let own = if row == column { 1.0 - amount } else { 0.0 };
                out[column] = own + mix * weights[column];
            }
            out[3] = amount * self.tint[row] - mix * tint_grey;
        }
        matrix
    }
}

fn layer_float(params: &Params<'_>, name: &str, layer: usize, default: f32) -> Result<f32> {
    Ok(params.float(&format!("{name}{layer}"))?.unwrap_or(default))
}

/// Squares of the unit vector along `weights`, which sum to one.
fn normalised_square(weights: [f32; 3]) -> [f32; 3] {
    let squares = weights.map(|weight| weight * weight);
    let total = squares.iter().sum::<f32>();
    squares.map(|square| square / total)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The colour matrix that applies `first`, then `second`.
fn then(first: ColorMatrix, second: ColorMatrix) -> ColorMatrix {
    let mut matrix = [0.0; 12];
    for (row, out) in matrix.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let left = &second[row * 4..row * 4 + 4];
        for (column, value) in out.iter_mut().enumerate() {
            *value = (0..3).map(|k| left[k] * first[k * 4 + column]).sum::<f32>();
        }
        out[3] += left[3];
    }
    matrix
}

/// The affine that applies `first`, then `second`.
#[allow(clippy::many_single_char_names, reason = "matrix terms")]
pub(super) fn compose(first: Affine, second: Affine) -> Affine {
    let [a, b, tx, c, d, ty] = first;
    let [e, f, ux, g, h, uy] = second;
    [
        e * a + f * c,
        e * b + f * d,
        e * tx + f * ty + ux,
        g * a + h * c,
        g * b + h * d,
        g * tx + h * ty + uy,
    ]
}

/// Which of the two coordinate transforms of the shaders a parameter set feeds.
#[derive(Clone, Copy)]
pub(super) enum Pivot {
    /// Scale about the origin, rotate about the centre (`TexCoordXform`).
    Primary,
    /// Scale and rotate about the centre (`SecondaryTexCoordXform`). The v
    /// row of the game's generic shaders adds the turned centre x where a true
    /// rotation about the centre would subtract it.
    Secondary,
}

/// A named VTEX coordinate parameter group (e.g. `Layer1NormalTexCoord`).
pub(super) fn named_transform(params: &Params<'_>, group: &str, pivot: Pivot) -> Result<Affine> {
    transform(
        params,
        &TransformNames {
            rotation: &format!("g_fl{group}Rotation"),
            scale: &format!("g_v{group}Scale"),
            center: &format!("g_v{group}Center"),
            offset: &format!("g_v{group}Offset"),
        },
        pivot,
    )
}

pub(super) fn two_texture(
    params: &Params<'_>,
) -> Result<Option<crate::map_scene::TwoTexture<String>>> {
    let Some(texture) = params.texture_path("g_tColor2")? else {
        return Ok(None);
    };
    let dynamic = |name| {
        params
            .find("m_dynamicParams", name, "m_value")?
            .map(|value| value.blob())
            .transpose()
    };
    let invalid = |name| {
        crate::SourceAssetError::InvalidKv3(format!("unsupported two-texture {name} expression"))
    };
    let vector = |name| -> Result<Option<([f32; 2], &[u8])>> {
        dynamic(name)?
            .map(|value| vector_constant(value).ok_or_else(|| invalid(name)))
            .transpose()
    };
    let mut primary_uv = named_transform(params, "TexCoord", Pivot::Primary)?;
    if let Some(expression) = vector("g_vTexCoordScale")? {
        let (scale, [0]) = expression else {
            return Err(invalid("UV scale"));
        };
        let authored = params.pair("g_vTexCoordScale", 1.0)?;
        if authored.contains(&0.0) {
            return Err(invalid("UV scale"));
        }
        for (u, v) in [(0, 1), (3, 4)] {
            primary_uv[u] *= scale[0] / authored[0];
            primary_uv[v] *= scale[1] / authored[1];
        }
    }
    let offset_rate = if let Some(expression) = vector("g_vTexCoordOffset")? {
        let (rate, [0x06, 0x1b, 0, 0x15, 0x06, 0x03, 0, 0]) = expression else {
            return Err(invalid("UV offset"));
        };
        let [u, v] = params.pair("g_vTexCoordOffset", 0.0)?;
        primary_uv[2] -= u;
        primary_uv[5] -= v;
        Some(rate)
    } else {
        None
    };
    Ok(Some(crate::map_scene::TwoTexture {
        texture,
        primary_uv,
        secondary_uv: named_transform(params, "Tex2Coord", Pivot::Secondary)?,
        offset_rate,
    }))
}

/// `VfxEval`'s float literals followed by a float2 constructor.
fn vector_constant(code: &[u8]) -> Option<([f32; 2], &[u8])> {
    fn literal(code: &[u8]) -> Option<(f32, &[u8])> {
        let [0x07, a, b, c, d, rest @ ..] = code else {
            return None;
        };
        let number = f32::from_le_bytes([*a, *b, *c, *d]);
        if !number.is_finite() {
            return None;
        }
        Some(match rest {
            [0x18, next @ ..] => (-number, next),
            _ => (number, rest),
        })
    }

    let (x, rest) = literal(code)?;
    let (y, rest) = literal(rest)?;
    let [0x06, 0x1a, 0, rest @ ..] = rest else {
        return None;
    };
    Some(([x, y], rest))
}

/// The parameter names of one texture coordinate transform.
struct TransformNames<'a> {
    rotation: &'a str,
    scale: &'a str,
    center: &'a str,
    offset: &'a str,
}

fn transform(params: &Params<'_>, names: &TransformNames<'_>, pivot: Pivot) -> Result<Affine> {
    let [sx, sy] = params.pair(names.scale, 1.0)?;
    let [cx, cy] = params.pair(names.center, 0.5)?;
    let [ox, oy] = params.pair(names.offset, 0.0)?;
    let degrees = params.float(names.rotation)?.unwrap_or(0.0);
    // Exact quarter turns keep the coordinates exactly repeatable.
    let turns = degrees / 90.0;
    let (sin, cos) = if turns.fract() == 0.0 {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number from 0 to 3"
        )]
        let quarter = turns.rem_euclid(4.0) as usize;
        [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][quarter % 4]
    } else {
        degrees.to_radians().sin_cos()
    };
    let (tx, ty) = match pivot {
        Pivot::Primary => (
            cx + ox + sin * cy - cos * cx,
            cy + oy - (sin * cx + cos * cy),
        ),
        Pivot::Secondary => (
            cx + ox + sin * sy * cy - cos * sx * cx,
            cy + oy + sin * sx * cx - cos * sy * cy,
        ),
    };
    Ok([cos * sx, -sin * sy, tx, sin * sx, cos * sy, ty])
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kv3Value;

    #[test]
    fn decodes_negative_unlit_texture_scroll() {
        let code = [
            0x07, 0, 0, 0, 0, 0x07, 0xcd, 0xcc, 0xac, 0x3f, 0x18, 0x06, 0x1a, 0, 0x06, 0x1b, 0,
        ];
        let (rate, next) = vector_constant(&code).unwrap();
        near(rate, [0.0, -1.35]);
        assert_eq!(next, &[0x06, 0x1b, 0]);
    }

    fn near<const N: usize>(actual: [f32; N], expected: [f32; N]) {
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-5, "{actual:?} {expected:?}");
        }
    }

    fn apply(matrix: ColorMatrix, color: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|row| {
            let m = &matrix[row * 4..row * 4 + 4];
            m[0] * color[0] + m[1] * color[1] + m[2] * color[2] + m[3]
        })
    }

    /// The expected values come from a line by line port of the reference's
    /// matrix functions, so they also pin the order: correct, then tint.
    #[test]
    fn colour_matrices_correct_around_the_average_and_then_tint() {
        let adjust = ColorAdjust {
            contrast: 1.4,
            saturation: 0.6,
            brightness: 1.8,
            tint: [0.9, 0.6, 0.3],
            correct_untinted: true,
        };
        let average = [0.2, 0.3, 0.1];
        let color = [0.5, 0.25, 0.75];
        let (correct, tinted) = adjust.matrices(average);
        near(
            apply(correct.expect("a correction"), color),
            [0.862_949_3, 0.441_749_3, 1.284_149_3],
        );
        near(apply(tinted, color), [0.856_994, 0.516_594, 0.597_394]);

        let white = ColorAdjust {
            tint: [1.0; 3],
            ..adjust
        };
        let (correct, tinted) = white.matrices(average);
        assert_eq!(correct.expect("a correction"), tinted);

        let untouched = ColorAdjust {
            contrast: 1.0,
            saturation: 1.0,
            brightness: 1.0,
            tint: [1.0; 3],
            correct_untinted: true,
        };
        let (correct, tinted) = untouched.matrices(average);
        assert_eq!(correct, None);
        near(tinted, SAME_COLOR);
    }

    /// The expected rows are the reference's formulas at a quarter turn.
    #[test]
    fn both_transforms_turn_and_scale_as_the_reference_writes_them() {
        let object = |members: Vec<(&str, Kv3Value)>| {
            Kv3Value::Object(
                members
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
            )
        };
        let entry = |name: &str, key: &str, value| {
            object(vec![
                ("m_name", Kv3Value::String(name.to_owned())),
                (key, value),
            ])
        };
        let vector = |values: [f64; 4]| Kv3Value::Array(values.map(Kv3Value::Float).to_vec());
        let data = object(vec![
            (
                "m_floatParams",
                Kv3Value::Array(vec![entry("turn", "m_flValue", Kv3Value::Float(90.0))]),
            ),
            (
                "m_vectorParams",
                Kv3Value::Array(vec![entry(
                    "scale",
                    "m_value",
                    vector([2.0, 3.0, 0.0, 0.0]),
                )]),
            ),
        ]);
        let names = TransformNames {
            rotation: "turn",
            scale: "scale",
            center: "center",
            offset: "offset",
        };
        let built = |pivot| transform(&Params(&data), &names, pivot).expect("transform");
        assert_eq!(built(Pivot::Primary), [0.0, -3.0, 1.0, 2.0, 0.0, 0.0]);
        assert_eq!(built(Pivot::Secondary), [0.0, -3.0, 2.0, 2.0, 0.0, 1.5]);
    }

    #[test]
    fn affines_compose_in_application_order() {
        // Scale by two, then turn a quarter and shift.
        let composed = compose(
            [2.0, 0.0, 0.0, 0.0, 2.0, 0.0],
            [0.0, -1.0, 0.5, 1.0, 0.0, 0.0],
        );
        assert_eq!(composed, [0.0, -2.0, 0.5, 2.0, 0.0, 0.0]);
    }
}
