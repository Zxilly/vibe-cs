//! The per-texel maths of a paint style, over the body's texture coordinates.
//!
//! `csgo_customweapon.vfx`, which composites skins in the game, ships neither
//! in the package nor in `ValveResourceFormat`, so everything here is inferred
//! from parameter names and checked by eye against the game's own icons:
//!
//! - placement rotates about the texture centre, scales, then offsets;
//! - custom paint and gunsmith patterns are the paint colour itself, authored
//!   in the body's texture space, wood included where a kit keeps the wood
//!   (AK Panthera onca, Jaguar). Gunsmith alpha is the paint's metalness;
//!   custom alpha is not a coverage mask (Aztec and Phantom Disruptor paint
//!   where it is zero);
//! - hydrographic and spray patterns pick between the four colours with their
//!   red, green and blue channels; spray projects the pattern from the side
//!   through the body's position map instead of using texture coordinates;
//! - solid paint picks the colours with the red, green and blue part masks;
//! - the anodized styles colour only the metal, where the red part mask is
//!   set: plain anodized with the first colour, multicolour and airbrushed
//!   with the colours the pattern picks. Plain and airbrushed are metal,
//!   multicolour is not (see the calibration note in `Recipe::paint`).
//!   Airbrushed patterns are projected along the weapon like spray, but
//!   without their authored offset: the fades' offset of -0.7 would push the
//!   gradient off the weapon in these coordinates, while without it the Glock
//!   Fade and Desert Eagle Blaze match their icons;
//! - a pattern sampling mode other than 0 (`g_nPatternTexture*Sampling`)
//!   clamps that coordinate instead of repeating it;
//! - paint survives where the shared wear texture exceeds a threshold that
//!   rises with wear (`0.25 + 0.4 × wear`, picked by eye and not calibrated:
//!   the game's icons do not say which float they show), revealing the base
//!   colour, and grunge darkens the result in proportion to wear. Both are
//!   read far below their single 2048² level, so they are point sampled;
//! - overlay textures (`F_OVERLAY_TEXTURE`) are not drawn: their blend modes
//!   are not understood, and the one checked (USP-S Royal Guard, a neutral
//!   grey "cavity" overlay in translucent mode) would grey the whole paint.
use rayon::prelude::*;

use super::{
    recipe::{Params, Value},
    texture::{Image, mix},
};
use crate::{Result, SourceAssetError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Solid,
    Hydrographic,
    Spray,
    Anodized,
    AnodizedMulticolour,
    AnodizedAirbrushed,
    Custom,
    Gunsmith,
}

/// Where a texture lands in texture space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placement {
    pub(super) scale: f32,
    pub(super) offset: [f32; 2],
    /// Degrees.
    pub(super) rotation: f32,
}

impl Placement {
    fn apply(self, u: f32, v: f32) -> (f32, f32) {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (cu, cv) = (u - 0.5, v - 0.5);
        (
            (cu * cos - cv * sin) * self.scale + 0.5 + self.offset[0],
            (cu * sin + cv * cos) * self.scale + 0.5 + self.offset[1],
        )
    }
}

/// How the paint's metalness is chosen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Metalness {
    Constant(f32),
    /// One value for each of the four colours, picked like them.
    PerColour([f32; 4]),
}

/// Everything a bake reads, resolved from the colour generation's parameters.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Recipe {
    pub(super) style: Style,
    pub(super) base: String,
    pub(super) base_metalness: Option<String>,
    pub(super) masks: Option<String>,
    pub(super) position: Option<String>,
    pub(super) pattern: Option<String>,
    pub(super) wear: String,
    pub(super) grunge: String,
    pub(super) colours: [[f32; 3]; 4],
    pub(super) brightness: f32,
    pub(super) metalness: Metalness,
    pub(super) pattern_placement: Placement,
    /// Whether the pattern's u and v are clamped rather than repeated.
    pub(super) clamp: [bool; 2],
    pub(super) wear_placement: Placement,
    pub(super) grunge_placement: Placement,
}

fn missing(name: &str) -> SourceAssetError {
    SourceAssetError::InvalidKv3(format!("the paint has no {name}"))
}

fn numbers<'a>(params: &'a Params, name: &str) -> Option<&'a [f32]> {
    params.get(name).and_then(Value::numbers)
}

fn scalar(params: &Params, name: &str, default: f32) -> f32 {
    numbers(params, name)
        .and_then(|values| values.first().copied())
        .unwrap_or(default)
}

fn switch(params: &Params, name: &str) -> bool {
    scalar(params, name, 0.0) != 0.0
}

fn texture(params: &Params, name: &str) -> Option<String> {
    params
        .get(name)
        .and_then(Value::text)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

fn placement(params: &Params, kind: &str) -> Placement {
    let offset = numbers(params, &format!("g_v{kind}TexCoordOffset")).unwrap_or(&[]);
    Placement {
        scale: scalar(params, &format!("g_fl{kind}TexCoordScale"), 1.0),
        offset: [
            offset.first().copied().unwrap_or(0.0),
            offset.get(1).copied().unwrap_or(0.0),
        ],
        rotation: scalar(params, &format!("g_fl{kind}TexCoordRotation"), 0.0),
    }
}

impl Recipe {
    /// The recipe of a reproduced style, or `None`. Case hardening and
    /// halftone spray need maths that is not reproduced; patina is not
    /// reproduced either.
    pub(super) fn read(params: &Params) -> Result<Option<Self>> {
        if switch(params, "F_CASE_HARDENING") || switch(params, "F_SPRAYPAINT_HALFTONE") {
            return Ok(None);
        }
        #[allow(clippy::cast_possible_truncation, reason = "a small authored switch")]
        let style = match scalar(params, "F_PAINT_STYLE", 0.0) as i32 {
            0 => Style::Solid,
            1 => Style::Hydrographic,
            2 => Style::Spray,
            3 => Style::Anodized,
            4 => Style::AnodizedMulticolour,
            5 => Style::AnodizedAirbrushed,
            6 => Style::Custom,
            8 => Style::Gunsmith,
            _ => return Ok(None),
        };
        let colour = |index: usize| {
            let value = numbers(params, &format!("g_vColor{index}")).unwrap_or(&[]);
            [0, 1, 2].map(|channel| value.get(channel).copied().unwrap_or(1.0))
        };
        let projected = matches!(style, Style::Spray | Style::AnodizedAirbrushed);
        let mut pattern_placement = placement(params, "Pattern");
        if style == Style::AnodizedAirbrushed {
            pattern_placement.offset = [0.0; 2];
        }
        if !switch(params, "g_bIgnoreWeaponSizeScale") {
            // Patterns keep one density across weapons: texture-mapped ones
            // through the body's UV scale, projected ones through its length
            // (32 units being the template's default).
            pattern_placement.scale *= if projected {
                scalar(params, "g_flWeaponLength1", 32.0) / 32.0
            } else {
                scalar(params, "g_flUvScale1", 1.0)
            };
        }
        let metalness = match numbers(params, "g_vPaintMetalness") {
            Some(&[base, red, green, blue, ..]) if !switch(params, "F_METALNESS_TEXTURE") => {
                Metalness::PerColour([base, red, green, blue])
            }
            _ => Metalness::Constant(scalar(params, "g_flPaintMetalness", 0.0)),
        };
        // Only the textures the style samples.
        let needs = |name: &str, needed: bool| match texture(params, name) {
            None if needed => Err(missing(name)),
            found => Ok(found.filter(|_| needed)),
        };
        Ok(Some(Self {
            style,
            base: needs("g_tColor", true)?.unwrap_or_default(),
            base_metalness: texture(params, "g_tMetalness"),
            masks: needs(
                "g_tMasks",
                matches!(
                    style,
                    Style::Solid
                        | Style::Anodized
                        | Style::AnodizedMulticolour
                        | Style::AnodizedAirbrushed
                ),
            )?,
            position: needs("g_tPosition", projected)?,
            pattern: needs(
                "g_tPattern",
                !matches!(style, Style::Solid | Style::Anodized),
            )?,
            wear: needs("g_tWear", true)?.unwrap_or_default(),
            grunge: needs("g_tGrunge", true)?.unwrap_or_default(),
            colours: [colour(0), colour(1), colour(2), colour(3)],
            brightness: scalar(params, "g_flColorBrightness", 1.0),
            metalness,
            pattern_placement,
            clamp: [
                switch(params, "g_nPatternTextureHorizontalSampling"),
                switch(params, "g_nPatternTextureVerticalSampling"),
            ],
            wear_placement: placement(params, "Wear"),
            grunge_placement: placement(params, "Grunge"),
        }))
    }
}

/// The images a recipe samples.
#[derive(Debug)]
pub(super) struct Inputs {
    pub(super) base: Image,
    pub(super) base_metalness: Option<Image>,
    pub(super) masks: Option<Image>,
    pub(super) position: Option<Image>,
    pub(super) pattern: Option<Image>,
    pub(super) wear: Image,
    pub(super) grunge: Image,
}

/// Picks between four values with three weights, like the paint's colours.
fn pick<const N: usize>(values: [[f32; N]; 4], weights: [f32; 4]) -> [f32; N] {
    let first = mix(values[0], values[1], weights[0]);
    mix(mix(first, values[2], weights[1]), values[3], weights[2])
}

fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Recipe {
    fn metal(&self, weights: [f32; 4]) -> f32 {
        match self.metalness {
            Metalness::Constant(value) => value,
            Metalness::PerColour(values) => pick(values.map(|value| [value]), weights)[0],
        }
    }

    /// Paint colour, paint metalness and how much of the texel is painted.
    fn paint(&self, inputs: &Inputs, u: f32, v: f32) -> ([f32; 3], f32, f32) {
        let (pu, pv) = match (self.style, inputs.position.as_ref()) {
            (Style::Spray | Style::AnodizedAirbrushed, Some(position)) => {
                // Side projection: y runs along the weapon, z up.
                let [_, along, up, _] = position.sample(u, v);
                self.pattern_placement.apply(along, 1.0 - up)
            }
            _ => self.pattern_placement.apply(u, v),
        };
        let pattern = || {
            inputs.pattern.as_ref().map_or([0.0; 4], |pattern| {
                pattern.sample_clamped(pu, pv, self.clamp)
            })
        };
        let colours = self
            .colours
            .map(|colour| colour.map(|channel| channel * self.brightness));
        match self.style {
            Style::Custom => {
                let texel = pattern();
                let paint = [texel[0], texel[1], texel[2]].map(|channel| channel * self.brightness);
                (paint, self.metal([0.0; 4]), 1.0)
            }
            Style::Gunsmith => {
                let texel = pattern();
                let paint = [texel[0], texel[1], texel[2]].map(|channel| channel * self.brightness);
                (paint, texel[3], 1.0)
            }
            Style::Hydrographic | Style::Spray => {
                let texel = pattern();
                (pick(colours, texel), self.metal(texel), 1.0)
            }
            Style::Solid => {
                let masks = inputs
                    .masks
                    .as_ref()
                    .map_or([0.0; 4], |masks| masks.sample(u, v));
                (pick(colours, masks), self.metal(masks), 1.0)
            }
            Style::Anodized | Style::AnodizedMulticolour | Style::AnodizedAirbrushed => {
                let colour = if self.style == Style::Anodized {
                    colours[0]
                } else {
                    pick(colours, pattern())
                };
                let coverage = inputs
                    .masks
                    .as_ref()
                    .map_or(1.0, |masks| masks.sample(u, v)[0]);
                // Calibrated against the icons under the replay renderer's
                // `albedo·(1−m)² + env·albedo·m` with env 0.5: plain anodized
                // (AUG Red) and airbrushed (Fade, Blaze) match as metal, but
                // the marbles' icons are about twice as bright as a metal of
                // their colours can be there, so they are baked as paint.
                let metal = if self.style == Style::AnodizedMulticolour {
                    0.0
                } else {
                    1.0
                };
                (colour, metal, coverage)
            }
        }
    }

    fn texel(&self, inputs: &Inputs, wear: f32, u: f32, v: f32) -> [u8; 4] {
        let base_texel = inputs.base.sample(u, v);
        let base = [base_texel[0], base_texel[1], base_texel[2]];
        // Metalness is the second channel of the body's metalness texture.
        let base_metal = inputs
            .base_metalness
            .as_ref()
            .map_or(0.0, |texture| texture.sample(u, v)[1]);
        let (paint, paint_metal, coverage) = self.paint(inputs, u, v);
        let (wu, wv) = self.wear_placement.apply(u, v);
        let threshold = 0.25 + 0.4 * wear;
        let worn = inputs.wear.nearest(wu, wv)[0];
        let kept = smoothstep(threshold - 0.02, threshold + 0.02, worn) * coverage;
        let colour = mix(base, paint, kept);
        let metal = base_metal + (paint_metal - base_metal) * kept;
        let (gu, gv) = self.grunge_placement.apply(u, v);
        let grunge = inputs.grunge.nearest(gu, gv);
        let dirty: [f32; 3] = std::array::from_fn(|channel| colour[channel] * grunge[channel]);
        let colour = mix(colour, dirty, wear * 0.6);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to the byte range first"
        )]
        let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        [
            byte(colour[0]),
            byte(colour[1]),
            byte(colour[2]),
            byte(metal),
        ]
    }

    /// The paint over the body's texture space, `edge`² RGBA8 texels: colour
    /// in RGB and metalness in A.
    #[allow(
        clippy::cast_precision_loss,
        reason = "texel indices are far below the float mantissa"
    )]
    pub(super) fn composite(&self, inputs: &Inputs, wear: f32, edge: u32) -> Vec<u8> {
        let mut texels = vec![0; edge as usize * edge as usize * 4];
        let size = edge as f32;
        texels
            .par_chunks_mut(edge as usize * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let v = (y as f32 + 0.5) / size;
                for (x, texel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    texel.copy_from_slice(&self.texel(inputs, wear, (x as f32 + 0.5) / size, v));
                }
            });
        texels
    }
}

/// `level` and every level below it, each a box filter of the one before,
/// down to 1×1.
pub(super) fn mip_chain(level: Vec<u8>, edge: u32) -> Vec<Vec<u8>> {
    let mut mips = vec![level];
    let mut size = edge as usize;
    while size > 1 {
        let next = (size / 2).max(1);
        let previous = &mips[mips.len() - 1];
        let mut level = Vec::with_capacity(next * next * 4);
        for y in 0..next {
            for x in 0..next {
                for channel in 0..4 {
                    let at = |dx: usize, dy: usize| {
                        let (sx, sy) = ((2 * x + dx).min(size - 1), (2 * y + dy).min(size - 1));
                        u32::from(previous[(sy * size + sx) * 4 + channel])
                    };
                    let sum = at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1);
                    #[allow(
                        clippy::cast_possible_truncation,
                        reason = "the rounded mean of four bytes is a byte"
                    )]
                    level.push(((sum + 2) / 4) as u8);
                }
            }
        }
        mips.push(level);
        size = next;
    }
    mips
}
