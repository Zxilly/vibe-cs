//! Sticker texel sampling, PBR albedo fitting, wear/scratch erosion, and normal encoding.

use super::Sticker;
use crate::native_actors::skins::sample_linear;

#[derive(Default)]
pub(super) struct Texel {
    pub(super) colour: [f32; 3],
    pub(super) normal: [f32; 3],
    pub(super) roughness: f32,
    pub(super) metalness: f32,
    pub(super) alpha: f32,
    pub(super) finish: [[f32; 4]; 2],
}

impl Sticker {
    pub(super) fn uv_at(&self, position: [f32; 2]) -> Option<[f32; 2]> {
        let (sin, cos) = self.angle;
        let x = (position[0] - self.offset[0]) * self.scale;
        let y = (position[1] - self.offset[1]) * self.scale;
        let uv = [x * cos - y * sin + 0.5, x * sin + y * cos + 0.5];
        uv.iter()
            .all(|axis| (0.0..1.0).contains(axis))
            .then_some(uv)
    }

    pub(super) fn sample(&self, [u, v]: [f32; 2]) -> Texel {
        let [red, green, blue, authored_alpha] = self.colour.sample_srgb(u, v, [true; 2]);
        let mut alpha = (12.75 * authored_alpha).min(1.0);
        if alpha == 0.0 {
            return Texel::default();
        }
        let [nx, ny, mut roughness, _] = self
            .normal
            .as_ref()
            .map_or([128.0 / 255.0, 128.0 / 255.0, 0.5, 0.0], |image| {
                sample_linear(image, u, v, [true; 2])
            });
        let mut normal = decode_normal([nx, ny]);
        let mask = self.effects.as_ref().map_or([0.0, 0.0, 0.0, 1.0], |image| {
            sample_linear(image, u, v, [true; 2])
        });
        let mut metalness: f32 = if self.metallic { 1.0 } else { 0.0 };
        let glitter = 1.0 - mask[3];
        let holo = if self.spectrum.is_some() {
            mask[0]
        } else {
            0.0
        };
        let mut finish = [
            [holo, mask[1], mask[2], mask[3]],
            [
                if self.glitter_normal.is_some() {
                    glitter
                } else {
                    0.0
                },
                u,
                v,
                0.0,
            ],
        ];
        if self.foil_mask {
            metalness = metalness.max(glitter);
        }
        if let Some(flakes) = &self.glitter_normal {
            let scale = 2.5 * self.glitter_scale;
            let flake = flakes.nearest(u * scale, v * scale);
            let offset_flake =
                sample_linear(flakes, (u + 0.5) * scale, (v + 0.5) * scale, [false; 2]);
            let first = decode_normal([flake[0], flake[1]]);
            let second = decode_normal([offset_flake[0], offset_flake[1]]);
            for axis in 0..2 {
                let sign = if axis == 0 { 1.0 } else { -1.0 };
                normal[axis] += sign
                    * glitter
                    * 0.04
                    * (first[axis] * first[2] + second[axis] * offset_flake[3]);
            }
            metalness = metalness.max(glitter * 0.5);
        }

        let rgb = [red, green, blue];
        // Leave the holo contribution out of the static colour layer. The
        // renderer adds its view-dependent spectrum before evaluating the BRDF.
        let mut colour = self
            .albedo(rgb, metalness)
            .map(|channel| channel.clamp(0.0, 1.0) * (1.0 - holo));
        metalness *= 1.0 - holo;

        let near_alpha = alpha;
        if let Some(scratches) = &self.scratches {
            let wear = self.wear;
            let scratches = (1.0
                - self
                    .scratch_strength
                    .min(sample_linear(scratches, u, v, [true; 2])[0]))
                * (1.0 - 0.5 * wear);
            let edge = ((authored_alpha - f32::from_bits(0x3da0_a0a1))
                * f32::from_bits(0x3f8a_e4c4))
            .clamp(0.0, 1.0);
            let erosion = (wear - edge.powf(self.wear_bias[0].powi(2))).clamp(0.0, 1.0);
            let cutoff_bias = if self.paper_backing {
                let threshold = (2.0 * erosion).min(1.0) + self.wear_bias[1] * wear;
                let paper = lerp(0.7, 0.2 + 0.4 * scratches, wear);
                let print = smoothstep(threshold, threshold + 0.1, scratches);
                colour = blend([paper; 3], colour, print);
                finish[0][0] *= print;
                0.5
            } else {
                f32::midpoint(
                    0.5,
                    self.wear_bias[1] * if self.wear_bias[1] > 0.0 { 0.5 } else { 0.25 },
                )
            };
            if !self.metallic
                && !self.preserve_roughness
                && scratches <= smoothstep(0.0, 0.35, wear)
            {
                roughness = 0.8;
            }
            let cutoff = (erosion * (1.0 + cutoff_bias) - cutoff_bias).clamp(0.0, 1.0);
            alpha *= smoothstep(cutoff, cutoff + 0.1, scratches);
            let scratch_tint = lerp(1.0, scratches, wear * 0.3);
            colour = colour.map(|channel| channel * scratch_tint);
            finish[0][0] *= scratch_tint;
        }
        normal[0] = lerp(u - 0.5, normal[0], alpha);
        normal[1] = lerp(v - 0.5, normal[1], alpha);
        let (sin, cos) = self.angle;
        normal = [
            normal[0] * cos - normal[1] * sin,
            normal[0] * sin + normal[1] * cos,
            normal[2],
        ];
        Texel {
            colour,
            normal,
            roughness,
            metalness,
            alpha: alpha * near_alpha,
            finish,
        }
    }

    fn albedo(&self, colour: [f32; 3], metalness: f32) -> [f32; 3] {
        if self.automatic_pbr {
            let tint = blend([1.0; 3], self.tint, metalness);
            let tint_amount = self.desaturation * metalness;
            let tinted = std::array::from_fn(|i| colour[i] * tint[i]);
            let (colour, hue) = if self.legacy_tint {
                let muted = blend(colour, [luma(colour); 3], tint_amount);
                let tinted = std::array::from_fn(|i| (muted[i] * tint[i]).clamp(0.0, 1.0));
                (tinted, tinted)
            } else {
                (colour, blend(tinted, tint, tint_amount))
            };
            let brightness = luma(colour.map(|channel| (channel * self.colour_boost).min(1.0)));
            let dark = smoothstep(0.55, 0.0156, brightness);
            let metallic = blend(self.metallic_levels, self.dark_metallic_levels, dark);
            let levels = blend(self.albedo_levels, metallic, metalness);
            return fit_albedo(
                colour,
                hue,
                levels,
                lerp(
                    self.albedo_levels[0],
                    self.dark_metallic_levels[0],
                    metalness,
                ),
                self.colour_boost,
                1.0,
            );
        }
        if self.metallic {
            let boost = if self.legacy_tint {
                self.colour_boost
            } else {
                1.0
            };
            return std::array::from_fn(|i| {
                lerp(colour[i], luma(colour), self.desaturation) * self.tint[i] * boost
            });
        }
        colour
    }
}

pub(super) fn lerp(a: f32, b: f32, weight: f32) -> f32 {
    a + (b - a) * weight
}

pub(super) fn blend(a: [f32; 3], b: [f32; 3], weight: f32) -> [f32; 3] {
    std::array::from_fn(|axis| lerp(a[axis], b[axis], weight))
}

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2125 * r + 0.7154 * g + 0.0721 * b
}

fn smoothstep(min: f32, max: f32, x: f32) -> f32 {
    let x = ((x - min) / (max - min)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub(in crate::native_actors) fn normalize(vector: [f32; 3]) -> [f32; 3] {
    let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    vector.map(|x| x / length.max(1e-6))
}

fn fit_albedo(
    colour: [f32; 3],
    hue: [f32; 3],
    levels: [f32; 3],
    min: f32,
    boost: f32,
    lift: f32,
) -> [f32; 3] {
    let hue = normalize(hue.map(|channel| channel.max(0.0003)));
    let brightness_luma = luma(colour.map(|channel| (channel * boost).clamp(0.0, 1.0)));
    let hue_luma = 1.06 * luma(hue);
    let brightness = (colour.into_iter().fold(0.0, f32::max) * boost)
        .powf(levels[1])
        .min(1.0);
    let value = lerp(levels[0], levels[2], brightness);
    let gain = (boost - 1.0).max(0.0) / 63.0;
    let fade = smoothstep(0.0003, min, brightness_luma).sqrt();
    hue.map(|channel| {
        let fitted = channel * (min * 1.732 / hue_luma).max(1.06 * value);
        lerp(
            min,
            lerp(
                fitted,
                (fitted + brightness_luma * lift).min(levels[2]),
                gain,
            ),
            fade,
        )
    })
}

pub(in crate::native_actors) fn decode_normal([r, g]: [f32; 2]) -> [f32; 3] {
    let x = r + g - 256.0 / 255.0;
    let y = g - r;
    normalize([x, y, 1.0 - x.abs() - y.abs()])
}

pub(in crate::native_actors) fn encode_normal([x, y, z]: [f32; 3]) -> [u8; 4] {
    let sum = x.abs() + y.abs() + z.abs();
    let red = (x - y) / (2.0 * sum) + 128.0 / 255.0;
    let green = (x + y) / (2.0 * sum) + 128.0 / 255.0;
    [byte(red), byte(green), 0, 255]
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped byte"
)]
pub(super) fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}
