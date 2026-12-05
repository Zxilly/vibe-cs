//! How the scene's light is shown: the eye adaptation, tone curve, bloom,
//! vignette and colour correction lookup table of the map's master post
//! processing volume. `L` stands for the table: its texels on the way in, a
//! view on the way out.
use serde::{Deserialize, Serialize};

use super::{
    encode::Writer,
    format::{invalid, view},
};
use crate::Result;

/// What the post pass does to the map's light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Post<L> {
    pub(crate) tonemap: Tonemap,
    /// `None` where the volume does not enable exposure: the exposure is one.
    pub(crate) exposure: Option<Exposure>,
    pub(crate) bloom: Option<Bloom>,
    pub(crate) vignette: Option<Vignette>,
    pub(crate) color_correction: Option<L>,
}

/// VRF's default curve at exposure one, no bloom, no vignette and no grading.
impl<L> Default for Post<L> {
    fn default() -> Self {
        Self {
            tonemap: Tonemap::filmic(),
            exposure: None,
            bloom: None,
            vignette: None,
            color_correction: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tonemap {
    /// The exposure bias and the fixed factor of the curve together, by which
    /// the exposed light is scaled.
    pub(crate) scale: f32,
    pub(crate) shoulder: f32,
    pub(crate) linear_strength: f32,
    pub(crate) linear_angle: f32,
    pub(crate) toe_strength: f32,
    pub(crate) toe_num: f32,
    pub(crate) toe_den: f32,
    /// Linear white point.
    pub(crate) white: f32,
}

impl Tonemap {
    /// The factor the game applies to the exposed scene before the curve.
    pub(crate) const PRE_SCALE: f32 = 2.8;

    /// VRF's default filmic curve (`TonemapSettings()` in
    /// `ScenePostProcessVolume.cs`), drawn where no post processing gives one.
    pub(crate) fn filmic() -> Self {
        Self {
            scale: Self::PRE_SCALE,
            shoulder: 0.15,
            linear_strength: 0.5,
            linear_angle: 0.1,
            toe_strength: 0.2,
            toe_num: 0.02,
            toe_den: 0.3,
            white: 4.0_f32.exp2(),
        }
    }
}

/// CS2's eye adaptation, converged: the exposure that brings the scene's mean
/// luminance to middle grey, kept in the volume's range, times the
/// compensation. The renderer meters each frame it draws.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Exposure {
    /// Positive, as are the others. Authored ranges may be inverted: VRF then
    /// takes `min` below it and `max` everywhere else.
    pub(crate) min: f32,
    pub(crate) max: f32,
    /// `2^exposurecompensation`.
    pub(crate) compensation: f32,
}

/// The glow around light brighter than a threshold: the scene is thresholded
/// into a quarter-resolution chain of four blurred levels, summed and
/// composited three ways at once.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bloom {
    /// Added to the exposed light, screened over the encoded colour, and
    /// blended over the exposed light in place of part of it. The largest
    /// also scales what is thresholded.
    pub(crate) strengths: [f32; 3],
    /// The exposure times the luminance of the exposed scene at which bloom
    /// starts, and over which it fades in.
    pub(crate) threshold: f32,
    /// Positive.
    pub(crate) threshold_width: f32,
    /// Tint times weight of the five blur buffers, 1/2 to 1/32 of the screen.
    pub(crate) blur_tints: [[f32; 3]; 5],
}

impl Bloom {
    /// A strength below this shows nothing (VRF's `PostProcessRenderer`).
    pub(crate) const MIN_STRENGTH: f32 = 1e-5;
}

/// A darkening towards the edges of the screen, outside a superellipse around
/// its centre (VRF `ApplyVignette`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Vignette {
    /// In the aperture, -1 to 1 across.
    pub(crate) center: [f32; 2],
    /// Where the darkening starts; positive.
    pub(crate) radius: f32,
    /// How far beyond the radius it is complete, twice the authored feather;
    /// positive, as the shader's smoothstep needs its edges apart.
    pub(crate) feather: f32,
    /// Of the norm the distance is measured in: two is an ellipse; positive.
    pub(crate) exponent: f32,
    /// What remains of the light where the darkening is complete, below one.
    pub(crate) scale: f32,
    /// Of the darkened light.
    pub(crate) tint: [f32; 3],
}

/// A lookup table of the encoded colour: RGBA8 texels, red fastest, then
/// green, then blue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ColorLut {
    pub(crate) size: u32,
    pub(crate) texels: Vec<u8>,
}

impl ColorLut {
    /// No shipped table is larger than 32 a side.
    pub(crate) const MAX_SIZE: u32 = 64;

    /// Bytes of a table `size` texels a side.
    pub(crate) fn bytes(size: u32) -> usize {
        (size as usize).pow(3) * 4
    }
}

/// A [`ColorLut`] in the binary section, `size³ * 4` bytes long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LutView {
    pub(crate) size: u32,
    pub(crate) offset: usize,
}

impl Writer {
    pub(super) fn post(&mut self, post: Post<ColorLut>) -> Result<()> {
        let color_correction = post
            .color_correction
            .map(|lut| -> Result<_> {
                Ok(LutView {
                    size: lut.size,
                    offset: self.view(lut.texels)?,
                })
            })
            .transpose()?;
        self.manifest.post = Post {
            tonemap: post.tonemap,
            exposure: post.exposure,
            bloom: post.bloom,
            vignette: post.vignette,
            color_correction,
        };
        Ok(())
    }
}

/// A positive exposure range, bloom that shows and fades in over a width, a
/// vignette the shader can measure, and a lookup table of a size the renderer
/// takes that lies inside the binary section. The renderer divides by the
/// exposure, the largest strength and the vignette's radius and exponent. JSON
/// holds no number that is not finite.
pub(super) fn check(post: &Post<LutView>, binary: &[u8]) -> Result<()> {
    if let Some(exposure) = post.exposure
        && !(exposure.min > 0.0 && exposure.max > 0.0 && exposure.compensation > 0.0)
    {
        return Err(invalid("exposure range"));
    }
    if let Some(bloom) = post.bloom {
        if bloom.threshold_width <= 0.0 {
            return Err(invalid("bloom threshold width"));
        }
        if bloom
            .strengths
            .iter()
            .all(|&strength| strength < Bloom::MIN_STRENGTH)
        {
            return Err(invalid("bloom strength"));
        }
    }
    if let Some(vignette) = post.vignette
        && !(vignette.radius > 0.0
            && vignette.feather > 0.0
            && vignette.exponent > 0.0
            && vignette.scale < 1.0)
    {
        return Err(invalid("vignette"));
    }
    if let Some(lut) = post.color_correction {
        if !(2..=ColorLut::MAX_SIZE).contains(&lut.size) {
            return Err(invalid("colour correction size"));
        }
        view(binary, lut.offset, ColorLut::bytes(lut.size))?;
    }
    Ok(())
}
