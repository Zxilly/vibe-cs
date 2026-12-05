//! Blended materials: the further layers over a material's own colour, as
//! height, mask or decal blends. `T` stands for a texture: its source path on
//! the way in, an index into the manifest's textures on the way out.
use serde::{Deserialize, Serialize};

use super::{format::invalid, material::Material, texture::Slot};
use crate::SourceAssetError;

/// `[a, b, tx, c, d, ty]`: `u' = a*u + b*v + tx`, `v' = c*u + d*v + ty`, applied
/// to the raw coordinate set.
pub(crate) type Affine = [f32; 6];
/// Three rows of four: `out.r = m0*r + m1*g + m2*b + m3`, and so on.
pub(crate) type ColorMatrix = [f32; 12];

/// A second (and third) layer over the material's own colour, which is layer 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Blend<T> {
    /// Layers weighted by their height maps and the vertex paint. One layer
    /// alone is `csgo_environment`: no weighting, only its tinting.
    Height {
        new_blending: bool,
        /// Linear; what vertex paint colour is mixed into.
        color_tint: [f32; 3],
        model_tint_amount: f32,
        /// How much the blend softens with the mip level of the heights
        /// (`g_flBlendSoftnessDistanceModifierStrength`).
        softness_at_range: f32,
        /// One to three, layer 1 first.
        layers: Vec<HeightLayer<T>>,
        overlay: Option<ColorOverlay<T>>,
    },
    /// Two layers weighted by the vertex paint and a blend modulation mask.
    Mask {
        layer2: T,
        layer1_uv: Affine,
        layer2_uv: Affine,
        /// Linear.
        tint1: [f32; 3],
        tint2: [f32; 3],
        /// Absent when the paint alone is the weight.
        mask: Option<BlendMask<T>>,
    },
    /// A texture on the second coordinate set, multiplied or laid over.
    Decal { texture: T, multiply: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HeightLayer<T> {
    pub(crate) texture: T,
    pub(crate) height: T,
    #[serde(flatten)]
    pub(crate) params: LayerParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LayerParams {
    /// 0 biplanar, 1 the first coordinate set, 2 the second.
    pub(crate) uv_set: u8,
    pub(crate) uv: Affine,
    /// Colour correction where the tint mask is zero; absent is none.
    pub(crate) correct: Option<ColorMatrix>,
    /// Correction and tint where the tint mask is one.
    pub(crate) tinted: ColorMatrix,
    /// Contrast and brightness of the height texture's tint mask.
    pub(crate) tint_mask: [f32; 2],
    pub(crate) model_tint: bool,
    pub(crate) vertex_color_mode: u8,
    pub(crate) height_scale: f32,
    pub(crate) height_zero: f32,
    /// Mip levels the shipped height texture lies below the game's full one;
    /// the softness at range counts levels of the full texture.
    pub(crate) height_lod_bias: u8,
    pub(crate) softness: f32,
    pub(crate) mask_with_height: f32,
    pub(crate) underlying: f32,
    pub(crate) color_overlay: f32,
    pub(crate) color_replace: f32,
    /// How far the layer's flat normal replaces the bevels below it where it
    /// lies.
    pub(crate) normal_replace: f32,
    pub(crate) facing: Option<Facing>,
    /// The seam decoration of layers 2 and 3 (`F_BLEND_EFFECTS_k`).
    pub(crate) effects: Option<SeamEffects>,
}

/// What is drawn where a layer meets the layers below it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct SeamEffects {
    pub(crate) border: SeamBorder,
    pub(crate) bevel: SeamBevel,
}

/// A band of colour along the seam.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeamBorder {
    pub(crate) spread: f32,
    pub(crate) softness: f32,
    pub(crate) offset: f32,
    /// Linear.
    pub(crate) tint: [f32; 3],
    /// How much of the band the lower and the upper side take.
    pub(crate) layer_amount: [f32; 2],
    /// Only inside the tint mask of the layers it joins.
    pub(crate) tint_mask: bool,
    pub(crate) mode: BorderMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BorderMode {
    Multiply,
    Replace,
    /// Multiply by twice the tint.
    Mod2x,
    /// Take the tint's hue, keep the luminance.
    Colorize,
}

/// A rounded edge along the seam, which bends the shading normal.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeamBevel {
    pub(crate) spread: f32,
    pub(crate) softness: f32,
    pub(crate) offset: f32,
    /// -1 .. 1: the ramp height in Source units on the old blending path, and
    /// how far the normal tilts toward the ramp on the new one; zero is none.
    pub(crate) strength: f32,
    pub(crate) curve: f32,
    pub(crate) layer_amount: [f32; 2],
}

/// Limits a layer to surfaces that face a direction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Facing {
    /// Source space.
    pub(crate) direction: [f32; 3],
    pub(crate) spread: f32,
    pub(crate) softness: f32,
}

/// One colour variation texture shared by the layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ColorOverlay<T> {
    pub(crate) texture: T,
    #[serde(flatten)]
    pub(crate) params: OverlayParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverlayParams {
    pub(crate) uv_set: u8,
    pub(crate) uv: Affine,
    pub(crate) layer_strength: [f32; 3],
    pub(crate) mask_strength: [f32; 3],
    pub(crate) darkness: f32,
    pub(crate) brightness: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BlendMask<T> {
    pub(crate) texture: T,
    #[serde(flatten)]
    pub(crate) params: MaskParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct MaskParams {
    pub(crate) channel: Channel,
    pub(crate) uv: Affine,
    pub(crate) softness: Softness,
    pub(crate) border: Option<Border>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Channel {
    R,
    G,
    A,
}

/// How wide the transition between the two layers is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "camelCase")]
pub(crate) enum Softness {
    Constant { value: f32 },
    MaskRed,
    PaintAlpha,
}

/// A tint along the transition, on layer 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Border {
    pub(crate) offset: f32,
    pub(crate) softness: f32,
    pub(crate) strength: f32,
    /// Linear.
    pub(crate) tint: [f32; 3],
}

impl<T> Blend<T> {
    /// The same blend with every texture replaced by what `f` makes of it.
    pub(crate) fn try_map<'a, U, E>(
        &'a self,
        mut f: impl FnMut(&'a T, Slot) -> Result<U, E>,
    ) -> Result<Blend<U>, E> {
        Ok(match self {
            Self::Height {
                new_blending,
                color_tint,
                model_tint_amount,
                softness_at_range,
                layers,
                overlay,
            } => Blend::Height {
                new_blending: *new_blending,
                color_tint: *color_tint,
                model_tint_amount: *model_tint_amount,
                softness_at_range: *softness_at_range,
                layers: layers
                    .iter()
                    .map(|layer| {
                        Ok(HeightLayer {
                            texture: f(&layer.texture, Slot::Colour)?,
                            height: f(&layer.height, Slot::Colour)?,
                            params: layer.params.clone(),
                        })
                    })
                    .collect::<Result<_, E>>()?,
                overlay: overlay
                    .as_ref()
                    .map(|overlay| {
                        Ok(ColorOverlay {
                            texture: f(&overlay.texture, Slot::Colour)?,
                            params: overlay.params,
                        })
                    })
                    .transpose()?,
            },
            Self::Mask {
                layer2,
                layer1_uv,
                layer2_uv,
                tint1,
                tint2,
                mask,
            } => Blend::Mask {
                layer2: f(layer2, Slot::Colour)?,
                layer1_uv: *layer1_uv,
                layer2_uv: *layer2_uv,
                tint1: *tint1,
                tint2: *tint2,
                mask: mask
                    .as_ref()
                    .map(|mask| {
                        Ok(BlendMask {
                            texture: f(&mask.texture, Slot::ColourOrMask)?,
                            params: mask.params,
                        })
                    })
                    .transpose()?,
            },
            Self::Decal { texture, multiply } => Blend::Decal {
                texture: f(texture, Slot::Colour)?,
                multiply: *multiply,
            },
        })
    }
}

/// What a height blend must hold for its shader to draw it.
pub(super) fn check(material: &Material, blend: &Blend<usize>) -> Result<(), SourceAssetError> {
    if let Blend::Height {
        layers, overlay, ..
    } = blend
    {
        // The shader is chosen by these, and layer 1 is the material's own.
        // Layer 1 has no seam, and one layer alone has no overlay either.
        let sets_hold = layers
            .iter()
            .map(|layer| layer.params.uv_set)
            .chain(overlay.iter().map(|overlay| overlay.params.uv_set))
            .all(|set| set <= 2);
        if !(1..=3).contains(&layers.len())
            || !sets_hold
            || layers
                .iter()
                .any(|layer| layer.params.vertex_color_mode > 2)
            || layers[0].params.effects.is_some()
            || (layers.len() == 1 && overlay.is_some())
            || material.texture != Some(layers[0].texture)
            || material.tint_mask.is_some()
        {
            return Err(invalid("height blend"));
        }
    }
    Ok(())
}
