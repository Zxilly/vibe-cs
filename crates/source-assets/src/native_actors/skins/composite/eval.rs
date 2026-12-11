//! Per-texel evaluation of weapon finish recipes across all CS2 paint styles.

use rayon::prelude::*;

use super::{
    Metalness, Recipe, Style,
    math::{
        Inputs, Projection, Surface, accents, byte, lerp, luminance, multiply, pick, rgb,
        smoothstep, worn_albedo,
    },
};
use crate::native_actors::skins::texture::{linear_to_srgb, mix};

impl Recipe {
    fn metal(&self, weights: [f32; 4]) -> f32 {
        match self.metalness {
            Metalness::Constant(value) => value,
            Metalness::PerColour(values) => pick(values.map(|value| [value]), weights)[0],
        }
    }

    fn pattern(&self, inputs: &Inputs, surface: &Surface, uv: [f32; 2]) -> [f32; 4] {
        let Some(pattern) = &inputs.pattern else {
            return [0.0, 0.0, 0.0, 1.0];
        };
        let Some(position) = &inputs.position else {
            let (u, v) = self.pattern_transform.apply(uv[0], uv[1]);
            return if matches!(self.style, Style::Custom | Style::Gunsmith | Style::Patina)
                && self.case_hardening.is_none()
            {
                pattern.sample_srgb(u, v, self.clamp)
            } else {
                pattern.sample_clamped(u, v, self.clamp)
            };
        };
        let [across, along, up] = rgb(position.sample_clamped(uv[0], uv[1], [true; 2]))
            .map(|coordinate| coordinate * 2.0);
        let normal = inputs.surface.as_ref().map_or([1.0, 0.0, 0.0], |normal| {
            rgb(normal.sample_clamped(uv[0], uv[1], [true; 2])).map(|channel| 2.0 * channel - 1.0)
        });
        let length = normal
            .iter()
            .map(|component| component * component)
            .sum::<f32>()
            .sqrt();
        let weights = [1, 2].map(|axis| {
            (self.spray_bias[axis - 1] * (normal[axis].abs() / length.max(f32::EPSILON)).powi(7))
                .clamp(0.0, 1.0)
        });
        let projection = Projection {
            position: [
                across,
                along,
                if self.halftone.is_some() { -up } else { up },
            ],
            weights,
        };
        let mut sampled = projection.sample(self.pattern_transform, pattern, self.clamp);
        if let Some(halftone) = self.halftone {
            let ambient = if halftone.cavity {
                surface.ambient.min(halftone.cutoff)
            } else {
                surface.ambient
            };
            let [low, exponent, high] = halftone.levels;
            let weight = smoothstep(low, high, (2.0 * ambient * surface.cavity).powf(exponent));
            let [start, end] = halftone.thresholds;
            let weight = if halftone.cavity == (start < end) {
                1.0 - weight
            } else {
                weight
            };
            for (channel, placement) in halftone.transforms.into_iter().enumerate() {
                let dot = projection.sample(placement, pattern, self.clamp)[3];
                sampled[channel] = smoothstep(start, end, sampled[channel] * weight * dot);
            }
        }
        sampled
    }

    /// Hardening tints metal via the authored two-dimensional oxide ramp.
    fn case(
        &self,
        inputs: &Inputs,
        surface: &Surface,
        pattern: [f32; 4],
        uv: [f32; 2],
    ) -> Option<[f32; 4]> {
        let case = self.case_hardening.as_ref()?;
        let ramp = inputs.case_ramp.as_ref()?;
        let angle = inputs.case_normal.as_ref().map_or(1.0, |texture| {
            let [x, y, _, _] = texture.sample(uv[0], uv[1]);
            2.0 * [x, y]
                .into_iter()
                .map(|component| smoothstep(0.85, 0.2, component.min(1.0 - component)))
                .fold(1.0, f32::min)
        });
        let geometry = lerp(0.5, surface.ambient.powf(0.85), case.geometry)
            * lerp(1.0, surface.cavity * angle, case.geometry);
        let x = lerp(2.0 * geometry, geometry + pattern[0], case.pattern);
        let y = (pattern[1] * case.pattern).max((1.0 - surface.cavity) * 0.2 * case.geometry)
            + case.offset;
        Some(ramp.sample_srgb(x, y, [true; 2]))
    }

    fn patinate(
        &self,
        pattern: [f32; 4],
        surface: &Surface,
        grunge: [f32; 4],
        wear: f32,
    ) -> ([f32; 3], f32, [f32; 3], f32) {
        let [base_metal, fresh, aged, dirt] = self.colours;
        let colour = rgb(pattern);
        let scratch = smoothstep(
            0.1,
            0.2,
            surface.wear * surface.cavity * surface.ambient.powi(2) * wear,
        );
        let grime = (surface.grunge[0] * surface.grunge[1] * surface.grunge[2]).clamp(0.0, 1.0);
        let clean = smoothstep(
            0.0,
            0.15,
            (surface.ambient * surface.cavity - wear * 0.1).clamp(0.0, 1.0) - grime * 0.23 + 0.08,
        );
        let tint = mix(
            mix(fresh, dirt, wear.sqrt()),
            multiply(mix(fresh, aged, wear), colour),
            clean,
        );
        let bare = base_metal.map(|channel| channel * luminance(colour));
        let ramp_metal = if self.case_hardening.is_some() {
            pattern[3]
        } else {
            1.0
        };
        let wear_metal = lerp(
            1.0,
            (clean * grunge[3] * luminance(rgb(grunge))).sqrt(),
            wear,
        );
        // The native roughness pass darkens the oxide ramp's metalness
        // before bright metal is exposed by scratches.
        let metal = lerp(ramp_metal * wear_metal, 1.0, scratch);
        (
            mix(tint, bare, scratch),
            metal,
            multiply(fresh, colour),
            scratch,
        )
    }

    fn paint(
        &self,
        inputs: &Inputs,
        surface: &Surface,
        wear: f32,
        uv: [f32; 2],
    ) -> ([f32; 3], f32, f32, f32) {
        let [u, v] = uv;
        let masks = surface.masks;
        let mut pattern = self.pattern(inputs, surface, uv);
        let hardened = self.case(inputs, surface, pattern, uv);
        let dirt = surface.grunge;
        let dirt_strength = (1.0 - surface.ambient).powi(4) * 0.25 + 0.75 * wear;
        let grunge = mix([1.0; 4], dirt, dirt_strength);
        if let Some(hardened) = hardened {
            pattern = match self.style {
                Style::Patina => hardened,
                Style::Gunsmith => mix(pattern, hardened, masks[1]),
                _ => pattern,
            };
        }
        let paint_alpha = pattern[3];
        let durable = smoothstep(0.0, 0.5, paint_alpha);
        let masked = smoothstep(0.5, 0.6, paint_alpha) * smoothstep(1.0, 0.9, paint_alpha);
        // csgo_customweapon Vulkan 0-0: cavity and ambient-modulated wear
        // precede the wear multiplier and authored paint durability mask.
        let abrasive_input =
            (surface.no_paint + surface.wear * surface.ambient) * (1.0 + 6.0 * wear);
        let effective_durability = match self.style {
            Style::Solid => pick(self.durability.map(|value| [value]), masks)[0],
            Style::Anodized => self.durability[0],
            Style::Hydrographic
            | Style::Spray
            | Style::AnodizedMulticolour
            | Style::AnodizedAirbrushed => {
                let durability = self.durability.map(|value| [value]);
                accents(pick(durability, pattern), durability, masks)[0]
            }
            Style::Patina => 1.0,
            Style::Custom | Style::Gunsmith => durable,
        };
        let abrasive = match self.style {
            Style::Hydrographic | Style::AnodizedMulticolour => {
                (abrasive_input + masked) * durable.max((masks[1] + masks[2]).min(1.0))
            }
            // Static combo 6-0 uses the pattern alpha rather than the
            // paint-durability vector from the default solid compositor.
            Style::Custom => abrasive_input + masked,
            Style::Gunsmith => {
                (surface.no_paint.min(1.0 - masks[0]) + surface.wear * surface.ambient)
                    * (1.0 + 6.0 * wear)
                    + masked
            }
            _ => abrasive_input,
        } * effective_durability;
        let softness = self.wear_softness * effective_durability;
        let expose = |abrasive| smoothstep(0.58 - softness, 0.68 + softness, abrasive);
        let exposed = expose(abrasive);
        let colours = self
            .colours
            .map(|colour| colour.map(|channel| channel * self.brightness));
        let mut substrate_roughness = 0.0;
        let (colour, metal, exposed, undirtied) = match self.style {
            Style::Custom => (
                rgb(pattern).map(|channel| channel * self.brightness),
                self.metal([0.0; 4]),
                exposed,
                None,
            ),
            Style::Patina | Style::Gunsmith => {
                let patina = masks[0];
                let brightness = lerp(1.0, self.brightness, patina.max(self.colour_adjustment));
                let raw = rgb(pattern).map(|channel| channel * brightness);
                let (tint, metal, fresh, bare) =
                    self.patinate([raw[0], raw[1], raw[2], pattern[3]], surface, grunge, wear);
                substrate_roughness = bare * patina;
                if self.style == Style::Patina {
                    (tint, metal, 1.0 - patina, Some(fresh))
                } else {
                    let scratch = if patina > 0.99 { abrasive } else { exposed };
                    let base_metal = inputs
                        .base_metalness
                        .as_ref()
                        .map_or(0.0, |texture| texture.sample(u, v)[1]);
                    let paint_metal =
                        lerp(self.metal([0.0; 4]), base_metal, scratch.clamp(0.0, 1.0));
                    (
                        mix(raw, tint, patina),
                        lerp(paint_metal, metal, patina),
                        scratch * (1.0 - patina),
                        Some(mix(raw, fresh, patina)),
                    )
                }
            }
            Style::Solid => {
                let colours =
                    self.case_hardening
                        .as_ref()
                        .zip(hardened)
                        .map_or(colours, |(case, value)| {
                            std::array::from_fn(|index| {
                                mix(colours[index], rgb(value), case.colours[index])
                            })
                        });
                let colour = pick(colours, masks);
                (colour, self.metal(masks), exposed, None)
            }
            Style::Anodized => (colours[0], 1.0, exposed.max(1.0 - masks[0]), None),
            Style::Hydrographic
            | Style::Spray
            | Style::AnodizedMulticolour
            | Style::AnodizedAirbrushed => {
                let feather_start = 0.56 - 0.06 * wear;
                let feather_mid = 0.54 - 0.12 * wear;
                let feather_end = 0.52 - 0.18 * wear;
                let feather = [
                    (0.58, feather_start),
                    (feather_start, feather_mid),
                    (feather_mid, feather_end),
                ];
                let mut picked = pattern;
                for (weight, (high, low)) in picked.iter_mut().zip(feather) {
                    *weight *= smoothstep(high + softness, low - softness, abrasive);
                }
                let colour = accents(pick(colours, picked), colours, masks);
                let metal = if self.style == Style::AnodizedAirbrushed {
                    1.0
                } else if let Metalness::PerColour(values) = self.metalness {
                    let values = values.map(|value| [value]);
                    accents(pick(values, picked), values, masks)[0]
                } else {
                    self.metal(picked)
                };
                let exposed = match self.style {
                    Style::Hydrographic => exposed,
                    Style::Spray if self.spray_all_masks => exposed,
                    // Spray and multicolour anodize paint the G/B accent masks with
                    // colours 2/3 (`accents`), so only texels outside every paint
                    // mask fall back to the bare substrate.
                    Style::Spray | Style::AnodizedMulticolour => {
                        exposed.max(1.0 - masks[0] - masks[1] - masks[2])
                    }
                    _ => exposed.max(1.0 - masks[0]),
                };
                (colour, metal, exposed, None)
            }
        };
        let (colour, metal, exposed) = self
            .overlay
            .as_ref()
            .and_then(|overlay| Some((overlay, overlay.sample(inputs, surface, uv)?)))
            .map_or((colour, metal, exposed), |(overlay, sample)| {
                let worn = expose(
                    surface.wear * surface.ambient * (1.0 + 6.0 * wear) * overlay.durability,
                );
                let exposed = if self.style == Style::Solid {
                    let under_overlay = expose(abrasive * lerp(1.0, overlay.durability, sample[3]));
                    if overlay.mask_mode == 0 {
                        lerp(
                            under_overlay,
                            under_overlay.min(worn),
                            sample[3] * overlay.strength,
                        )
                    } else {
                        under_overlay
                    }
                } else {
                    exposed
                };
                let (colour, metal) = overlay.paint(sample, colour, metal, worn);
                (colour, metal, exposed)
            });
        let colour = worn_albedo(
            multiply(colour, rgb(grunge)),
            undirtied.unwrap_or(colour),
            metal,
            wear,
        );
        (
            colour,
            metal,
            exposed.clamp(0.0, 1.0),
            (exposed + substrate_roughness).clamp(0.0, 1.0),
        )
    }

    fn texel(&self, inputs: &Inputs, wear: f32, u: f32, v: f32) -> ([u8; 4], [u8; 4]) {
        let base = rgb(inputs.base.sample_srgb(u, v, [true; 2]));
        let [base_roughness, base_metal, ..] = inputs
            .base_metalness
            .as_ref()
            .map_or([0.5, 0.0, 0.0, 1.0], |texture| texture.sample(u, v));
        let surface = Surface::sample(self, inputs, u, v);
        let (paint, paint_metal, exposed, exposed_roughness) =
            self.paint(inputs, &surface, wear, [u, v]);
        let colour = mix(paint, base, exposed);
        let metal = lerp(paint_metal, base_metal, exposed);
        let mut finish = inputs.paint_roughness.as_ref().map_or_else(
            || self.paint_roughness.unwrap_or(base_roughness),
            |map| map.sample_clamped(u, v, [true; 2])[0],
        );
        if self.style == Style::Custom {
            // The native custom-paint roughness pass weathers intact paint
            // using the grunge alpha before mixing in the exposed substrate.
            let grunge = (1.0 - surface.ambient).powi(4) * 0.25 + 0.75 * wear;
            finish = (finish + 0.5 * (1.0 - surface.grunge[3]) * grunge * wear * wear).min(1.0);
        }
        let roughness = lerp(finish, base_roughness, exposed_roughness);
        let ao = inputs
            .ambient_occlusion
            .as_ref()
            .map_or(1.0, |image| image.sample(u, v)[0]);
        (
            [
                byte(linear_to_srgb(colour[0])),
                byte(linear_to_srgb(colour[1])),
                byte(linear_to_srgb(colour[2])),
                byte(metal),
            ],
            [byte(roughness), byte(metal), byte(ao), 0],
        )
    }

    /// The paint over the body's texture space, `edge`² RGBA8 texels: colour
    /// in RGB and metalness in A.
    #[allow(
        clippy::cast_precision_loss,
        reason = "texel indices are far below the float mantissa"
    )]
    pub(in crate::native_actors::skins) fn composite(
        &self,
        inputs: &Inputs,
        wear: f32,
        edge: u32,
    ) -> (Vec<u8>, Vec<u8>) {
        let mut texels = vec![0; edge as usize * edge as usize * 4];
        let mut surface = vec![0; texels.len()];
        let size = edge as f32;
        texels
            .par_chunks_mut(edge as usize * 4)
            .zip(surface.par_chunks_mut(edge as usize * 4))
            .enumerate()
            .for_each(|(y, (row, surface_row))| {
                let v = (y as f32 + 0.5) / size;
                for (x, (texel, surface)) in row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(surface_row.as_chunks_mut::<4>().0)
                    .enumerate()
                {
                    (*texel, *surface) = self.texel(inputs, wear, (x as f32 + 0.5) / size, v);
                }
            });
        (texels, surface)
    }
}
