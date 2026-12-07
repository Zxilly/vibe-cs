//! CPU color and metalness bake for weapon finish materials.
//!
//! The texture channels, wear curves and layer order are based on Valve's
//! Workshop Finishes guide and inspection of the installed Vulkan variants
//! of `csgo_customweapon` in `game/csgo/shaders_vulkan_dir.vpk`. The replay
//! preserves the substrate's normal separately from the paint surface.
use rayon::prelude::*;

use super::{
    recipe::{Params, Value},
    texture::{Image, linear_to_srgb, mix, srgb_to_linear},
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
    Patina,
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
    fn transform(self) -> Transform {
        let round = |value: f32| ((value + 0.005) * 100.0).floor() / 100.0;
        let scale = round(self.scale);
        let (sin, cos) = round(self.rotation).to_radians().sin_cos();
        // Source 2 constructs its transform around a pivot in unscaled
        // texture space before applying the authored offset.
        let pivot = 0.5
            / if scale.abs() < f32::EPSILON {
                1.0
            } else {
                scale
            };
        let pivot_u = pivot * (cos + sin);
        let pivot_v = pivot * cos - pivot_u * sin;
        let horizontal = scale * cos;
        let vertical = scale * sin;
        Transform {
            horizontal,
            vertical,
            offset: [
                horizontal * pivot_u - vertical * pivot_v + round(self.offset[0]) - 0.5,
                vertical * pivot_u + horizontal * pivot_v + round(self.offset[1]) - 0.5,
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Transform {
    horizontal: f32,
    vertical: f32,
    offset: [f32; 2],
}

impl Transform {
    fn apply(self, u: f32, v: f32) -> (f32, f32) {
        (
            u * self.horizontal - v * self.vertical + self.offset[0],
            u * self.vertical + v * self.horizontal + self.offset[1],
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

#[derive(Debug, Clone, PartialEq)]
pub(super) struct CaseHardening {
    pub(super) ramp: String,
    pub(super) normal: Option<String>,
    geometry: f32,
    pattern: f32,
    offset: f32,
    colours: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Halftone {
    transforms: [Transform; 3],
    levels: [f32; 3],
    thresholds: [f32; 2],
    cavity: bool,
    cutoff: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Overlay {
    pub(super) texture: String,
    pub(super) mask: Option<String>,
    placement: Transform,
    blend: u8,
    mask_mode: u8,
    strength: f32,
    brightness: f32,
    durability: f32,
    metal: f32,
    material_strength: f32,
}

/// Everything a bake reads, resolved from the colour generation's parameters.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Recipe {
    pub(super) style: Style,
    pub(super) base: String,
    pub(super) base_metalness: Option<String>,
    pub(super) paint_roughness_texture: Option<String>,
    paint_roughness: Option<f32>,
    pub(super) masks: Option<String>,
    pub(super) position: Option<String>,
    pub(super) pattern: Option<String>,
    pub(super) ambient_occlusion: Option<String>,
    pub(super) surface: Option<String>,
    pub(super) case_hardening: Option<CaseHardening>,
    pub(super) overlay: Option<Overlay>,
    halftone: Option<Halftone>,
    pub(super) wear: String,
    pub(super) grunge: String,
    pub(super) colours: [[f32; 3]; 4],
    pub(super) brightness: f32,
    pub(super) metalness: Metalness,
    durability: [f32; 4],
    wear_softness: f32,
    spray_bias: [f32; 2],
    spray_all_masks: bool,
    colour_adjustment: f32,
    pub(super) pattern_placement: Placement,
    pattern_transform: Transform,
    /// Whether the pattern's u and v are clamped rather than repeated.
    pub(super) clamp: [bool; 2],
    wear_transform: Transform,
    grunge_transform: Transform,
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

pub(super) fn vector<const N: usize>(params: &Params, name: &str, defaults: [f32; N]) -> [f32; N] {
    let values = numbers(params, name).unwrap_or_default();
    std::array::from_fn(|index| values.get(index).copied().unwrap_or(defaults[index]))
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is a small authored enum switch"
)]
fn choice(params: &Params, name: &str, default: u8) -> u8 {
    scalar(params, name, f32::from(default)) as u8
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

fn required_texture(params: &Params, name: &str) -> Result<String> {
    texture(params, name).ok_or_else(|| missing(name))
}

fn placement(params: &Params, kind: &str) -> Placement {
    Placement {
        scale: scalar(params, &format!("g_fl{kind}TexCoordScale"), 1.0),
        offset: vector(params, &format!("g_v{kind}TexCoordOffset"), [0.0; 2]),
        rotation: scalar(params, &format!("g_fl{kind}TexCoordRotation"), 0.0),
    }
}

impl Recipe {
    /// Resolves the recipe and just the textures its selected features need.
    pub(super) fn read(params: &Params) -> Result<Option<Self>> {
        let style = match choice(params, "F_PAINT_STYLE", 0) {
            0 => Style::Solid,
            1 => Style::Hydrographic,
            2 => Style::Spray,
            3 => Style::Anodized,
            4 => Style::AnodizedMulticolour,
            5 => Style::AnodizedAirbrushed,
            6 => Style::Custom,
            7 => Style::Patina,
            8 => Style::Gunsmith,
            _ => return Ok(None),
        };
        let colour = |index: usize| {
            vector(params, &format!("g_vColor{index}"), [1.0; 3]).map(srgb_to_linear)
        };
        let projected = matches!(style, Style::Spray | Style::AnodizedAirbrushed)
            || switch(params, "F_CASE_HARDENING_TRILINEAR");
        // One scale applies to the pattern, supporting overlay, and the
        // scratch and grunge placements.
        let size_factor = if switch(params, "g_bIgnoreWeaponSizeScale") {
            1.0
        } else if projected {
            scalar(params, "g_flWeaponLength1", 32.0) / 36.0
        } else {
            scalar(params, "g_flUvScale1", 1.0)
        };
        let scaled_placement = |kind| {
            let mut value = placement(params, kind);
            value.scale *= size_factor;
            value
        };
        let case_hardening = switch(params, "F_CASE_HARDENING")
            .then(|| {
                Ok::<_, SourceAssetError>(CaseHardening {
                    ramp: required_texture(params, "g_tCaseHardeningColorRamp")?,
                    normal: texture(params, "g_tNormal"),
                    geometry: scalar(params, "g_flCaseHardeningGeometricInfluence", 1.0),
                    pattern: scalar(params, "g_flCaseHardeningPatternInfluence", 0.5),
                    offset: scalar(params, "g_flCaseHardeningRampOffset", 0.0),
                    colours: vector(params, "g_vCaseHardening", [0.0, 1.0, 0.0, 0.0]),
                })
            })
            .transpose()?;
        let overlay = switch(params, "F_OVERLAY_TEXTURE")
            .then(|| {
                Ok::<_, SourceAssetError>(Overlay {
                    texture: required_texture(params, "g_tOverlay")?,
                    mask: texture(params, "g_tOverlayMask"),
                    placement: scaled_placement("Overlay").transform(),
                    blend: choice(params, "F_OVERLAY_BLEND_MODE", 0),
                    mask_mode: choice(params, "F_OVERLAY_MASK", 0),
                    strength: scalar(params, "g_fOverlayStrength", 1.0),
                    brightness: scalar(params, "g_fOverlayBrightness", 1.0),
                    durability: 1.0 - scalar(params, "g_fOverlayDurability", 0.0),
                    metal: scalar(params, "g_fOverlayMetalness", 0.0),
                    material_strength: scalar(params, "g_fOverlayMaterialStrength", 1.0),
                })
            })
            .transpose()?;
        let pattern_placement = scaled_placement("Pattern");
        let halftone = switch(params, "F_SPRAYPAINT_HALFTONE").then(|| Halftone {
            transforms: ["A", "B", "C"].map(|layer| {
                let mut placement = pattern_placement;
                placement.rotation +=
                    scalar(params, &format!("g_flHalftoneRotationOffset{layer}"), 0.0);
                placement.transform()
            }),
            levels: vector(params, "g_vHalftonePatternLevels", [0.0, 0.5, 1.0]),
            thresholds: vector(params, "g_vHalftoneThresholds", [0.45, 0.55]),
            cavity: scalar(params, "g_bHalftoneInCavity", 1.0) != 0.0,
            cutoff: scalar(params, "g_fHalftoneCavityCutoff", 1.0),
        });
        let metalness = match numbers(params, "g_vPaintMetalness") {
            Some(&[base, red, green, blue, ..]) if !switch(params, "F_METALNESS_TEXTURE") => {
                Metalness::PerColour([base, red, green, blue])
            }
            _ => Metalness::Constant(scalar(params, "g_flPaintMetalness", 0.0)),
        };
        // Only the textures the style samples.
        let when_needed =
            |name: &str, needed: bool| needed.then(|| required_texture(params, name)).transpose();
        Ok(Some(Self {
            style,
            base: required_texture(params, "g_tColor")?,
            base_metalness: texture(params, "g_tMetalness"),
            paint_roughness_texture: switch(params, "F_ROUGHNESS_TEXTURE")
                .then(|| texture(params, "g_tPaintRoughness"))
                .flatten(),
            paint_roughness: numbers(params, "g_flPaintRoughness")
                .and_then(|values| values.first().copied()),
            masks: texture(params, "g_tMasks"),
            position: when_needed("g_tPosition", projected)?,
            pattern: when_needed(
                "g_tPattern",
                case_hardening.is_some() || !matches!(style, Style::Solid | Style::Anodized),
            )?,
            ambient_occlusion: texture(params, "g_tAmbientOcclusion"),
            surface: projected.then(|| texture(params, "g_tSurface")).flatten(),
            case_hardening,
            overlay,
            halftone,
            wear: required_texture(params, "g_tWear")?,
            grunge: required_texture(params, "g_tGrunge")?,
            colours: [colour(0), colour(1), colour(2), colour(3)],
            brightness: scalar(params, "g_flColorBrightness", 1.0),
            metalness,
            durability: vector(params, "g_vPaintDurability", [0.0; 4]).map(|value| 1.0 - value),
            wear_softness: scalar(params, "g_fWearSoftness", 0.0),
            spray_bias: vector(params, "g_vSprayBlend", [1.0; 2]),
            spray_all_masks: switch(params, "F_USE_ALL_MASKS"),
            colour_adjustment: scalar(params, "g_nColorAdjustmentMode", 0.0),
            pattern_placement,
            pattern_transform: pattern_placement.transform(),
            clamp: [
                switch(params, "g_nPatternTextureHorizontalSampling"),
                switch(params, "g_nPatternTextureVerticalSampling"),
            ],
            wear_transform: scaled_placement("Wear").transform(),
            grunge_transform: scaled_placement("Grunge").transform(),
        }))
    }
}

/// The images a recipe samples.
#[derive(Debug)]
pub(super) struct Inputs {
    pub(super) base: Image,
    pub(super) base_metalness: Option<Image>,
    pub(super) paint_roughness: Option<Image>,
    pub(super) masks: Option<Image>,
    pub(super) position: Option<Image>,
    pub(super) pattern: Option<Image>,
    pub(super) ambient_occlusion: Option<Image>,
    pub(super) surface: Option<Image>,
    pub(super) case_ramp: Option<Image>,
    pub(super) case_normal: Option<Image>,
    pub(super) overlay: Option<Image>,
    pub(super) overlay_mask: Option<Image>,
    pub(super) wear: Image,
    pub(super) grunge: Image,
}

/// Picks between four values with three weights, like the paint's colours.
pub(super) fn pick<const N: usize>(values: [[f32; N]; 4], weights: [f32; 4]) -> [f32; N] {
    let first = mix(values[0], values[1], weights[0]);
    mix(mix(first, values[2], weights[1]), values[3], weights[2])
}

fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    if (low - high).abs() < f32::EPSILON {
        return f32::from(u8::from(value >= low));
    }
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn lerp(from: f32, to: f32, weight: f32) -> f32 {
    from + (to - from) * weight
}

fn rgb([red, green, blue, _]: [f32; 4]) -> [f32; 3] {
    [red, green, blue]
}

fn luminance([red, green, blue]: [f32; 3]) -> f32 {
    0.2125 * red + 0.7154 * green + 0.0721 * blue
}

fn multiply(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|channel| left[channel] * right[channel])
}

/// Worn paint follows the installed shader's dielectric and metallic albedo curves.
fn worn_albedo(gradient: [f32; 3], undirtied: [f32; 3], metal: f32, wear: f32) -> [f32; 3] {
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

fn accents<const N: usize>(pattern: [f32; N], colours: [[f32; N]; 4], masks: [f32; 4]) -> [f32; N] {
    mix(mix(pattern, colours[2], masks[1]), colours[3], masks[2])
}

/// The body channels for one surface point in the bake.
struct Surface {
    masks: [f32; 4],
    ambient: f32,
    cavity: f32,
    no_paint: f32,
    wear: f32,
    grunge: [f32; 4],
}

impl Surface {
    fn sample(recipe: &Recipe, inputs: &Inputs, u: f32, v: f32) -> Self {
        let [ambient, cavity, _, no_paint] = inputs
            .ambient_occlusion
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
            masks,
            ambient,
            cavity,
            no_paint,
            wear: inputs.wear.sample(wu, wv)[0],
            grunge: inputs.grunge.sample_srgb(gu, gv, [false; 2]),
        }
    }
}

struct Projection {
    position: [f32; 3],
    weights: [f32; 2],
}

impl Projection {
    fn sample(&self, placement: Transform, paint: &Image, clamp: [bool; 2]) -> [f32; 4] {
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
    fn sample(&self, inputs: &Inputs, surface: &Surface, uv: [f32; 2]) -> Option<[f32; 4]> {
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

    fn paint(&self, sample: [f32; 4], colour: [f32; 3], metal: f32, worn: f32) -> ([f32; 3], f32) {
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
                    Style::AnodizedMulticolour => exposed.max(1.0 - masks[0] - masks[1] - masks[2]),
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
    pub(super) fn composite(&self, inputs: &Inputs, wear: f32, edge: u32) -> (Vec<u8>, Vec<u8>) {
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

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the byte range"
)]
pub(super) fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// `level` and every level below it, each a box filter of the one before,
/// down to 1×1.
pub(super) fn mip_chain(level: Vec<u8>, edge: u32, srgb: bool) -> Vec<Vec<u8>> {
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
