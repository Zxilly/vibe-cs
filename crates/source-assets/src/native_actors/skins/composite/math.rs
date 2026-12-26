//! Compositor inputs, surface/projection sampling, overlay blending, and mip generation.

use super::{Overlay, Recipe, Transform};
use crate::native_actors::skins::texture::{Image, linear_to_srgb, mix, srgb_to_linear};

/// The images a recipe samples.
#[derive(Debug)]
pub(in crate::native_actors::skins) struct Inputs {
    pub(in crate::native_actors::skins) base: Image,
    pub(in crate::native_actors::skins) base_metalness: Option<Image>,
    pub(in crate::native_actors::skins) paint_roughness: Option<Image>,
    pub(in crate::native_actors::skins) pearlescence_mask: Option<Image>,
    pub(in crate::native_actors::skins) masks: Option<Image>,
    pub(in crate::native_actors::skins) position: Option<Image>,
    pub(in crate::native_actors::skins) pattern: Option<Image>,
    pub(in crate::native_actors::skins) paint_ao: Option<Image>,
    pub(in crate::native_actors::skins) weapon_ao: Option<Image>,
    pub(in crate::native_actors::skins) surface: Option<Image>,
    pub(in crate::native_actors::skins) case_ramp: Option<Image>,
    pub(in crate::native_actors::skins) case_normal: Option<Image>,
    pub(in crate::native_actors::skins) overlay: Option<Image>,
    pub(in crate::native_actors::skins) overlay_mask: Option<Image>,
    pub(in crate::native_actors::skins) wear: Image,
    pub(in crate::native_actors::skins) grunge: Image,
}

/// Picks between four values with three weights, like the paint's colours.
pub(in crate::native_actors::skins) fn pick<const N: usize>(
    values: [[f32; N]; 4],
    weights: [f32; 4],
) -> [f32; N] {
    let first = mix(values[0], values[1], weights[0]);
    mix(mix(first, values[2], weights[1]), values[3], weights[2])
}

pub(super) fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    if (low - high).abs() < f32::EPSILON {
        return f32::from(u8::from(value >= low));
    }
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(in crate::native_actors::skins) fn lerp(from: f32, to: f32, weight: f32) -> f32 {
    from + (to - from) * weight
}

pub(super) fn rgb([red, green, blue, _]: [f32; 4]) -> [f32; 3] {
    [red, green, blue]
}

pub(super) fn luminance([red, green, blue]: [f32; 3]) -> f32 {
    0.2125 * red + 0.7154 * green + 0.0721 * blue
}

pub(super) fn multiply(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|channel| left[channel] * right[channel])
}

/// Worn paint follows the installed shader's dielectric and metallic albedo curves.
pub(super) fn worn_albedo(
    gradient: [f32; 3],
    undirtied: [f32; 3],
    metal: f32,
    wear: f32,
) -> [f32; 3] {
    let floor = lerp(0.045, 0.08, metal).min(luminance(undirtied));
    let peak = gradient.into_iter().fold(0.0, f32::max);
    let adjusted = lerp(floor, 1.0, peak.powf(1.321_928_1).clamp(0.0, 1.0));
    let chroma = gradient.map(|value| value.max(0.0003));
    let chroma_peak = chroma.into_iter().fold(0.0, f32::max);
    mix(
        gradient,
        chroma.map(|value| value * adjusted / chroma_peak),
        wear,
    )
}

/// Adjusts blend chroma to the albedo range declared by the game shader.
fn overlay_colour(chroma: [f32; 3], brightness: [f32; 3], additive: bool) -> [f32; 3] {
    const FLOOR: f32 = 0.045;
    const CEILING: f32 = 0.85;
    const GAMMA: f32 = 0.736_965_6; // -log2(1 - 0.4)
    let chord = chroma.map(|value| value.max(0.0003));
    let norm = chord.iter().map(|x| x * x).sum::<f32>().sqrt();
    let unit = chord.map(|value| value * 1.06 / norm);
    let light = luminance(brightness.map(|value| value.clamp(0.0, 1.0)));
    let peak = brightness.into_iter().fold(0.0, f32::max);
    let target = lerp(FLOOR, CEILING, peak.powf(GAMMA).clamp(0.0, 1.0));
    let minimum = FLOOR * 1.732 / (1.06 * luminance(unit));
    let shade = unit.map(|value| {
        let value = (value * target).max(value * minimum);
        if additive {
            lerp(value, (value + 2.0 * light).min(CEILING), 1.0 / 63.0)
        } else {
            value
        }
    });
    mix([FLOOR; 3], shade, smoothstep(0.0003, FLOOR, light).sqrt())
}

pub(super) fn accents<const N: usize>(
    pattern: [f32; N],
    colours: [[f32; N]; 4],
    masks: [f32; 4],
) -> [f32; N] {
    mix(mix(pattern, colours[2], masks[1]), colours[3], masks[2])
}

/// The body channels for one surface point in the bake.
pub(super) struct Surface {
    pub(super) base: [f32; 3],
    pub(super) base_roughness: f32,
    pub(super) base_metal: f32,
    pub(super) masks: [f32; 4],
    pub(super) ambient: f32,
    pub(super) cavity: f32,
    pub(super) no_paint: f32,
    pub(super) wear: f32,
    pub(super) grunge: [f32; 4],
}

impl Surface {
    pub(super) fn sample(recipe: &Recipe, inputs: &Inputs, u: f32, v: f32) -> Self {
        let [base_roughness, base_metal, ..] = inputs
            .base_metalness
            .as_ref()
            .map_or([0.5, 0.0, 0.0, 1.0], |texture| texture.sample(u, v));
        let [ambient, cavity, _, no_paint] = inputs
            .paint_ao
            .as_ref()
            .map_or([1.0, 1.0, 0.0, 0.0], |image| {
                image.sample_srgb(u, v, [true; 2])
            });
        let masks = inputs.masks.as_ref().map_or([1.0, 0.0, 0.0, 0.0], |image| {
            image.sample_clamped(u, v, [true; 2])
        });
        let (wu, wv) = recipe.wear_transform.apply(u, v);
        let (gu, gv) = recipe.grunge_transform.apply(u, v);
        Self {
            base: rgb(inputs.base.sample_srgb(u, v, [true; 2])),
            base_roughness,
            base_metal,
            masks,
            ambient,
            cavity,
            no_paint,
            wear: inputs.wear.sample(wu, wv)[0],
            grunge: inputs.grunge.sample_srgb(gu, gv, [false; 2]),
        }
    }
}

pub(super) struct Projection {
    pub(super) position: [f32; 3],
    pub(super) weights: [f32; 2],
}

impl Projection {
    pub(super) fn sample(&self, placement: Transform, paint: &Image, clamp: [bool; 2]) -> [f32; 4] {
        let [x, y, z] = self.position;
        let read = |horizontal, vertical| {
            let (horizontal, vertical) = placement.apply(horizontal, vertical);
            paint.sample_clamped(horizontal, vertical, clamp)
        };
        mix(
            mix(read(y, z), read(x, z), self.weights[0]),
            read(y, x),
            self.weights[1],
        )
    }
}

impl Overlay {
    pub(super) fn sample(
        &self,
        inputs: &Inputs,
        surface: &Surface,
        uv: [f32; 2],
    ) -> Option<[f32; 4]> {
        let (u, v) = self.placement.apply(uv[0], uv[1]);
        let mut sample = inputs.overlay.as_ref()?.sample_srgb(u, v, [false; 2]);
        let [red, green, blue, _] = surface.masks;
        let masks = red.max(green).max(blue);
        let mask = match self.mask_mode {
            1 => 1.0 - masks,
            2 => red * (1.0 - green.max(blue)),
            3 => green * (1.0 - blue),
            4 => blue,
            5 => masks,
            6 => 1.0 - surface.no_paint,
            8 => inputs
                .overlay_mask
                .as_ref()
                .map_or(1.0, |mask| mask.sample(uv[0], uv[1])[0]),
            _ => 1.0,
        };
        sample[3] *= mask;
        Some(sample)
    }

    pub(super) fn paint(
        &self,
        sample: [f32; 4],
        colour: [f32; 3],
        metal: f32,
        worn: f32,
    ) -> ([f32; 3], f32) {
        let mut strength = sample[3] * self.strength;
        if self.blend == 4 {
            strength *= 1.0 - worn;
        }
        let layer = rgb(sample).map(|component| component * self.brightness);
        let blended = match self.blend {
            0 | 4 => layer,
            1 => overlay_colour(multiply(colour, layer), colour, false),
            2 => {
                let combined = multiply(colour, layer);
                overlay_colour(combined, combined, false)
            }
            3 => {
                let combined = std::array::from_fn(|channel| colour[channel] + layer[channel]);
                overlay_colour(combined, combined.map(|value| value * 2.0), true)
            }
            _ => colour,
        };
        (
            mix(colour, blended, strength.clamp(0.0, 1.0)),
            lerp(
                metal,
                self.metal,
                (strength * (1.0 - worn) * self.material_strength).clamp(0.0, 1.0),
            ),
        )
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the byte range"
)]
pub(in crate::native_actors::skins) fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A native draw needs all levels down to 1×1. The worker sends only the
/// top level to WebGL, which generates its own mip chain on upload.
pub(in crate::native_actors::skins) fn mip_chain(
    level: Vec<u8>,
    edge: u32,
    srgb: bool,
) -> Vec<Vec<u8>> {
    let mut mips = vec![level];
    if cfg!(target_arch = "wasm32") {
        return mips;
    }
    let mut size = edge as usize;
    while size > 1 {
        let next = (size / 2).max(1);
        let previous = &mips[mips.len() - 1];
        let mut level = Vec::with_capacity(next * next * 4);
        for y in 0..next {
            for x in 0..next {
                for channel in 0..4 {
                    let at = |dx: usize, dy: usize| {
                        f32::from(previous[((2 * y + dy) * size + 2 * x + dx) * 4 + channel])
                            / 255.0
                    };
                    let samples = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                    let average = |values: [f32; 4]| values.iter().sum::<f32>() * 0.25;
                    let value = if srgb && channel < 3 {
                        linear_to_srgb(average(samples.map(srgb_to_linear)))
                    } else {
                        average(samples)
                    };
                    level.push(byte(value));
                }
            }
        }
        mips.push(level);
        size = next;
    }
    mips
}
