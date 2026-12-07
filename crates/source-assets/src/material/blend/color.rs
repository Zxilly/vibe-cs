use serde::{Deserialize, Serialize};

use crate::{Result, map_scene::ColorMatrix};

use super::super::{Params, wetness};
use super::{SAME_COLOR, layer_float, linear_color};

// Rec. 709 weights, as the shaders' colour adjustment uses them.
const LUMINANCE: [f32; 3] = [0.2125, 0.7154, 0.0721];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct LayerOcclusion {
    pub(crate) levels: [f32; 3],
    pub(crate) combine: f32,
    pub(crate) replace: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) surface: Option<LayerSurface>,
}

/// Normal and roughness inputs evaluated alongside the layer AO.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LayerSurface {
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
    pub(super) fn read(params: &Params<'_>, layer: usize) -> Result<Option<Self>> {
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

pub(super) fn layer_border(params: &Params<'_>, layer: usize) -> Result<Option<LayerBorder>> {
    if layer == 1 {
        return Ok(None);
    }
    let legacy = layer == 2 && params.flag("F_BLEND_EFFECTS")?;
    let color_on = legacy || params.flag(&format!("F_BLEND_EFFECTS_{layer}"))?;
    let roughness = wetness::border(params, layer)?;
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

    /// `(correct, tinted)` of [`LayerParams`](crate::map_scene::LayerParams) around `average`, the
    /// linear average colour of the layer's texture.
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
