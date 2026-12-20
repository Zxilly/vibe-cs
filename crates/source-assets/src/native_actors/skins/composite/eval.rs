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

struct PaintLayer {
    colour: [f32; 3],
    metal: f32,
    exposed: f32,
    roughness: f32,
}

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

    fn paint(&self, inputs: &Inputs, surface: &Surface, wear: f32, uv: [f32; 2]) -> PaintLayer {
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
            Style::Hydrographic => {
                (abrasive_input + masked) * durable.max((masks[1] + masks[2]).min(1.0))
            }
            Style::AnodizedMulticolour | Style::Custom => abrasive_input + masked,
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
        let scalar_finish = self.paint_roughness.unwrap_or(surface.base_roughness);
        let mut finish = inputs
            .paint_roughness
            .as_ref()
            .map_or(scalar_finish, |map| {
                let (x, y) = if self.roughness_pattern_uvs {
                    self.pattern_transform.apply(u, v)
                } else {
                    (u, v)
                };
                map.sample(x, y)[0]
            });
        if self.style == Style::Custom {
            finish = (finish + 0.5 * (1.0 - grunge[3]) * wear * wear).min(1.0);
        }
        let colours = self
            .colours
            .map(|colour| colour.map(|channel| channel * self.brightness));
        let mut substrate_roughness = 0.0;
        let mut paint_grunge = rgb(grunge);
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
                    let paint_metal = lerp(
                        self.metal([0.0; 4]),
                        surface.base_metal,
                        scratch.clamp(0.0, 1.0),
                    );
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
            Style::AnodizedMulticolour | Style::AnodizedAirbrushed => {
                // csgo_customweapon 96b0ea04 sid 4 :62-79, :121-132 and
                // sid 5 :205-222, :262-273. R limits the coating. G/B
                // select accents without extending it onto the grip.
                let coverage = masks[0];
                let scratch = smoothstep(0.0, 0.01, exposed) * (1.0 - masked) * coverage;
                let bare = exposed.max(1.0 - coverage);
                let weights = if self.style == Style::AnodizedMulticolour {
                    pattern.map(|x| x * coverage)
                } else {
                    pattern
                };
                let picked = pick(self.colours, weights);
                let colour = mix(surface.base, accents(picked, self.colours, masks), coverage);
                let brightness = lerp(self.brightness, 1.0, scratch);
                let colour = mix(colour, [0.38, 0.37, 0.35], scratch)
                    .map(|x| ((x * brightness).clamp(0.0, 1.0) * brightness).clamp(0.0, 1.0));
                // Alpha below 0.5 encodes the finish. Accents retain the
                // scalar material roughness, even on patterned blades.
                if self.style == Style::AnodizedMulticolour && paint_alpha < 0.5 {
                    finish = 0.15 + 0.85 * (1.0 - 2.0 * paint_alpha).powi(2);
                }
                finish = lerp(finish, scalar_finish, masks[1].max(masks[2]).max(bare));
                finish =
                    (lerp(finish, 0.35, scratch) + (1.0 - luminance(paint_grunge)) * 0.2).min(1.0);
                paint_grunge = mix(paint_grunge, [1.0; 3], scratch);
                (colour, coverage, bare, None)
            }
            Style::Hydrographic | Style::Spray => {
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
                let metal = if let Metalness::PerColour(values) = self.metalness {
                    let values = values.map(|value| [value]);
                    accents(pick(values, picked), values, masks)[0]
                } else {
                    self.metal(picked)
                };
                let exposed = if self.style == Style::Spray && !self.spray_all_masks {
                    exposed.max(1.0 - masks[0] - masks[1] - masks[2])
                } else {
                    exposed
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
        PaintLayer {
            colour: worn_albedo(
                multiply(colour, paint_grunge),
                undirtied.unwrap_or(colour),
                metal,
                wear,
            ),
            metal,
            exposed: exposed.clamp(0.0, 1.0),
            roughness: lerp(
                finish,
                surface.base_roughness,
                (exposed + substrate_roughness).clamp(0.0, 1.0),
            ),
        }
    }

    fn texel(&self, inputs: &Inputs, wear: f32, u: f32, v: f32) -> ([u8; 4], [u8; 4]) {
        let surface = Surface::sample(self, inputs, u, v);
        let paint = self.paint(inputs, &surface, wear, [u, v]);
        let colour = mix(paint.colour, surface.base, paint.exposed);
        let metal = lerp(paint.metal, surface.base_metal, paint.exposed);
        // csgo_customweapon sid 4 and 0x4c. Pack g_tMetalness.b in A since
        // the B channel of our surface texture carries authored occlusion.
        let mask = inputs.pearlescence_mask.as_ref().map_or(1.0, |map| {
            let (x, y) = if self.pearlescence_pattern_uvs {
                self.pattern_transform.apply(u, v)
            } else {
                (u, v)
            };
            map.sample(x, y)[0]
        });
        let pearlescence = (1.0 - paint.exposed) * mask;
        let ao = inputs
            .weapon_ao
            .as_ref()
            .map_or(1.0, |image| image.sample(u, v)[0]);
        (
            [
                byte(linear_to_srgb(colour[0])),
                byte(linear_to_srgb(colour[1])),
                byte(linear_to_srgb(colour[2])),
                byte(metal),
            ],
            [paint.roughness, metal, ao, pearlescence].map(byte),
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
