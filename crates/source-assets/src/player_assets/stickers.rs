//! Project installed sticker materials into the UV islands authored on the weapon.
use std::sync::Arc;

use rayon::{iter::Either, prelude::*};

use crate::{
    Kv3Value, Resource, Result, SourceAssetError, VtexMip, decode_kv3, map_render::model::Mesh,
    vtex,
};

use super::{
    Source,
    skins::{
        PaintBake, SurfaceParams, sample_linear, surface_mips,
        texture::{Image, linear_to_srgb, srgb_to_linear},
    },
};

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent installed VMAT options"
)]
pub(super) struct Sticker {
    colour: Image,
    normal: Option<Image>,
    scratches: Option<Image>,
    effects: Option<Image>,
    spectrum: Option<Image>,
    glitter_normal: Option<Image>,
    metallic: bool,
    automatic_pbr: bool,
    legacy_tint: bool,
    clamp_spectrum: bool,
    foil_mask: bool,
    paper_backing: bool,
    preserve_roughness: bool,
    scratch_strength: f32,
    wear_bias: [f32; 2],
    tint: [f32; 3],
    saturation: f32,
    colour_boost: f32,
    sfx_boost: f32,
    albedo_levels: [f32; 3],
    metallic_levels: [f32; 3],
    dark_metallic_levels: [f32; 3],
    holo_levels: [f32; 3],
    boost_factor: f32,
    glitter_scale: f32,
    offset: [f32; 2],
    scale: f32,
    angle: (f32, f32),
    wear: f32,
    projection: Arc<[StickerDraw]>,
}

struct StickerDraw {
    material: String,
    triangles: Vec<StickerTriangle>,
}

struct StickerTriangle {
    paint: [[f32; 2]; 3],
    sticker: [[f32; 2]; 3],
}

pub(super) fn overlaps_sticker(triangle: [[f32; 2]; 3], stickers: &[Sticker]) -> bool {
    let min = [0, 1].map(|axis| {
        triangle[0][axis]
            .min(triangle[1][axis])
            .min(triangle[2][axis])
    });
    let max = [0, 1].map(|axis| {
        triangle[0][axis]
            .max(triangle[1][axis])
            .max(triangle[2][axis])
    });
    stickers.iter().any(|sticker| {
        let radius = std::f32::consts::FRAC_1_SQRT_2 / sticker.scale;
        (0..2).all(|axis| {
            min[axis] < sticker.offset[axis] + radius && max[axis] > sticker.offset[axis] - radius
        })
    })
}

pub(super) fn sticker_uvs(uvs: &[[f32; 2]], triangle: [u32; 3]) -> [[f32; 2]; 3] {
    // The weapon shader centers TEXCOORD2 before applying slot transforms.
    triangle.map(|vertex| uvs[vertex as usize].map(|uv| uv - 0.5))
}

// VMDL stores its authoring metadata as text KV3 inside binary DATA. Read
// only the sticker fields, with quoted text kept outside the delimiter counts.
fn block(input: &str, open: char, close: char) -> Option<(&str, &str)> {
    let start = input.find(open)?;
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, char) in input.char_indices().skip_while(|(index, _)| *index < start) {
        if escaped {
            escaped = false;
        } else if char == '\\' && quoted {
            escaped = true;
        } else if char == '"' {
            quoted = !quoted;
        } else if !quoted && char == open {
            depth += 1;
        } else if !quoted && char == close {
            depth -= 1;
            if depth == 0 {
                return Some((&input[start + 1..index], &input[index + 1..]));
            }
        }
    }
    None
}

fn value<'a>(markup: &'a str, key: &str) -> Option<&'a str> {
    markup.match_indices(key).find_map(|(index, _)| {
        if index > 0 && !markup.as_bytes()[index - 1].is_ascii_whitespace() {
            return None;
        }
        markup[index + key.len()..]
            .trim_start()
            .strip_prefix('=')
            .map(str::trim_start)
    })
}

fn scalar<T: std::str::FromStr>(input: &str) -> Option<T> {
    input
        .split_ascii_whitespace()
        .next()?
        .trim_end_matches(',')
        .parse()
        .ok()
}

fn numbers(input: &str) -> impl Iterator<Item = f32> + '_ {
    input
        .split(|char: char| char == ',' || char.is_ascii_whitespace())
        .filter_map(|number| number.parse::<f32>().ok().filter(|value| value.is_finite()))
}

struct Layout<'a> {
    slot: usize,
    mesh: &'a str,
    offset: [f32; 2],
    scale: f32,
    rotation: f32,
}

fn layout(markup: &str) -> Option<Layout<'_>> {
    let mut offset = numbers(block(value(markup, "Offset")?, '[', ']')?.0);
    let scale = scalar::<f32>(value(markup, "Scale")?)?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    Some(Layout {
        slot: scalar(value(markup, "Index")?)?,
        mesh: value(markup, "Mesh")?.strip_prefix('"')?.split_once('"')?.0,
        offset: [offset.next()?, offset.next()?],
        scale,
        rotation: value(markup, "Rotation")
            .and_then(scalar::<f32>)
            .filter(|value| value.is_finite())
            .unwrap_or_default(),
    })
}

fn stickermarkup(data: &Kv3Value) -> Vec<Layout<'_>> {
    let Some((mut body, _)) = data
        .get("m_modelInfo")
        .and_then(|info| info.get("m_keyValueText"))
        .and_then(|value| value.string().ok())
        .and_then(|text| value(text, "StickerMarkup"))
        .and_then(|text| block(text, '[', ']'))
    else {
        return Vec::new();
    };
    let mut layouts = Vec::new();
    while let Some((entry, rest)) = block(body, '{', '}') {
        layouts.extend(layout(entry));
        body = rest;
    }
    layouts
}

fn read_image(source: &Source, path: Option<&str>, edge: u32) -> Result<Option<Image>> {
    let Some(path) = path else { return Ok(None) };
    let compiled;
    let path = if path.ends_with("_c") {
        path
    } else {
        compiled = format!("{path}_c");
        &compiled
    };
    match vtex::read_vtex_archive_level(source.package, path, edge).and_then(Image::from_level) {
        Ok(image) => Ok(Some(image)),
        Err(SourceAssetError::EntryNotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Sticker {
    pub(super) fn read(
        source: &Source<'_>,
        model_bytes: &[u8],
        visible_meshes: &[&Mesh],
        slots: [Option<[u32; 7]>; 5],
        edge: u32,
    ) -> Result<Vec<Self>> {
        if slots.iter().all(Option::is_none) {
            return Ok(Vec::new());
        }
        let data = decode_kv3(Resource::parse(model_bytes)?.required(*b"DATA")?.data)?;
        let layouts = stickermarkup(&data);
        let active_layouts = layouts
            .iter()
            .filter(|layout| visible_meshes.iter().any(|mesh| mesh.name == layout.mesh));
        let projection: Arc<[_]> = visible_meshes
            .iter()
            .flat_map(|mesh| &mesh.draws)
            .filter(|draw| draw.has_uv && !draw.second_uvs.is_empty())
            .map(|draw| StickerDraw {
                material: draw.material.clone(),
                triangles: draw
                    .triangles
                    .iter()
                    .map(|triangle| StickerTriangle {
                        paint: triangle.map(|vertex| draw.uvs[vertex as usize]),
                        sticker: sticker_uvs(&draw.second_uvs, *triangle),
                    })
                    .collect(),
            })
            .collect();
        let schema = source.schema()?;
        let mut stickers = Vec::new();
        for (slot, spec) in slots.into_iter().enumerate() {
            let Some([id, schema_slot, offset_x, offset_y, scale, rotation, wear]) = spec else {
                continue;
            };
            let Some(path) = schema.stickers.get(&id) else {
                continue;
            };
            let dynamic = [f32::from_bits(offset_x), f32::from_bits(offset_y)];
            let custom = (offset_x != 0 || offset_y != 0)
                && dynamic.iter().all(|value| (-0.65..=0.65).contains(value));
            // A moved sticker uses the economy schema's authored anchor.
            // This also gives the fifth sticker a home on the four-anchor AK.
            let anchor = if custom { schema_slot as usize } else { slot };
            let Some(layout) = active_layouts.clone().find(|layout| layout.slot == anchor) else {
                continue;
            };
            let offset = if custom {
                [layout.offset[0] + dynamic[0], layout.offset[1] + dynamic[1]]
            } else {
                layout.offset
            };
            let authored_scale = layout.scale;
            let authored_rotation = layout.rotation;
            let scale = f32::from_bits(scale);
            let scale = authored_scale
                * if (0.25..=4.0).contains(&scale) {
                    scale.recip()
                } else {
                    1.0
                };
            let rotation = f32::from_bits(rotation);
            let angle = (authored_rotation
                + if rotation.is_finite() {
                    rotation.rem_euclid(360.0)
                } else {
                    0.0
                })
            .to_radians()
            .sin_cos();
            let wear = f32::from_bits(wear);
            let wear = if wear.is_finite() {
                wear.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let material = match source
                .read(&format!("stickers/{path}.vmat"))
                .and_then(|bytes| decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data))
            {
                Ok(material) => material,
                Err(SourceAssetError::EntryNotFound(_)) => continue,
                Err(error) => return Err(error),
            };
            let params = SurfaceParams::read(&material)?;
            let image = |name: &str| read_image(source, params.texture(name), edge);
            let Some(colour) = image("g_tSticker0")? else {
                continue;
            };
            let holo = params.enabled("g_bHolographicSticker0");
            let glitter = params.enabled("g_bGlitterSticker0");
            let foil_mask = params.enabled("g_bFoilUsingGlitterMaskSticker0");
            let number = |name: &str, default: f32| params.vector(name, [default])[0];
            let effects = if holo || glitter || foil_mask {
                image("g_tSfxMaskSticker0")?
            } else {
                None
            };
            stickers.push(Self {
                colour,
                normal: image("g_tNormalRoughnessSticker0")?,
                scratches: if wear > 0.0 {
                    image("g_tStickerScratches")?
                } else {
                    None
                },
                effects,
                spectrum: if holo {
                    image("g_tHoloSpectrumSticker0")?
                } else {
                    None
                },
                glitter_normal: if glitter {
                    image("g_tGlitterNormalSticker0")?
                } else {
                    None
                },
                metallic: params.enabled("g_bMetallicSticker0"),
                automatic_pbr: number("g_bAutomaticPBRColorFittingSticker0", 1.0) != 0.0,
                legacy_tint: params.enabled("g_bLegacyTintMultiplySticker0"),
                clamp_spectrum: number("g_bClampSpectrumVSticker0", 1.0) != 0.0,
                foil_mask,
                paper_backing: params.enabled("g_bPaperBackingSticker0"),
                preserve_roughness: params.enabled("g_bPreserveRoughnessSticker0"),
                scratch_strength: number("g_fWearScratchesSticker0", 1.0),
                wear_bias: params.vector("g_vWearBiasSticker0", [1.0; 2]),
                tint: params
                    .vector("g_vColorTintSticker0", [1.0; 3])
                    .map(srgb_to_linear),
                saturation: number("g_flTintSaturateSticker0", 1.0),
                colour_boost: number("g_flColorBoostSticker0", 1.0),
                sfx_boost: number("g_flSfxColorBoostSticker0", 1.0),
                albedo_levels: params.vector("g_vAlbedoLevels", [0.045, 0.737, 0.85]),
                metallic_levels: params.vector("g_vMetallicAlbedoLevels", [0.45, 0.737, 0.92]),
                dark_metallic_levels: params
                    .vector("g_vDarkMetallicAlbedoLevels", [0.1, 0.737, 0.92]),
                holo_levels: params.vector("g_vHoloAlbedoLevels", [0.05, 0.6215, 0.85]),
                boost_factor: number("g_fColorBoostFactor", 63.0),
                glitter_scale: number("g_flGlitterScaleSticker0", 1.0),
                offset,
                scale,
                angle,
                wear,
                projection: Arc::clone(&projection),
            });
        }
        Ok(stickers)
    }

    fn uv_at(&self, position: [f32; 2]) -> Option<[f32; 2]> {
        let (sin, cos) = self.angle;
        let x = (position[0] - self.offset[0]) * self.scale;
        let y = (position[1] - self.offset[1]) * self.scale;
        let uv = [x * cos - y * sin + 0.5, x * sin + y * cos + 0.5];
        uv.iter()
            .all(|axis| (0.0..1.0).contains(axis))
            .then_some(uv)
    }

    fn sample(&self, [u, v]: [f32; 2]) -> Texel {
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
            let tint_amount = self.saturation * metalness;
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
                lerp(colour[i], luma(colour), self.saturation) * self.tint[i] * boost
            });
        }
        colour
    }
}

#[derive(Default)]
struct Texel {
    colour: [f32; 3],
    normal: [f32; 3],
    roughness: f32,
    metalness: f32,
    alpha: f32,
    finish: [[f32; 4]; 2],
}

fn lerp(a: f32, b: f32, weight: f32) -> f32 {
    a + (b - a) * weight
}

fn blend(a: [f32; 3], b: [f32; 3], weight: f32) -> [f32; 3] {
    std::array::from_fn(|axis| lerp(a[axis], b[axis], weight))
}

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2125 * r + 0.7154 * g + 0.0721 * b
}

fn smoothstep(min: f32, max: f32, x: f32) -> f32 {
    let x = ((x - min) / (max - min)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub(super) fn normalize(vector: [f32; 3]) -> [f32; 3] {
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

pub(super) fn decode_normal([r, g]: [f32; 2]) -> [f32; 3] {
    let x = r + g - 256.0 / 255.0;
    let y = g - r;
    normalize([x, y, 1.0 - x.abs() - y.abs()])
}

pub(super) fn encode_normal([x, y, z]: [f32; 3]) -> [u8; 4] {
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
fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(super) struct Baked {
    pub(super) colour: PaintBake,
    pub(super) normal: PaintBake,
    pub(super) surface: PaintBake,
    /// VSKM sticker finish slot points at a descriptor followed by each
    /// effect's projected UV data and its authored texture levels.
    pub(super) finishes: Vec<Vec<VtexMip>>,
}

struct LiveFinish<'a> {
    sticker: usize,
    channel: usize,
    source: &'a Image,
    parameters: [f32; 8],
    colour: Option<&'a Image>,
}

#[allow(clippy::cast_precision_loss, reason = "bounded texture coordinates")]
#[expect(
    clippy::too_many_arguments,
    reason = "the bake combines paint, decal, and projection inputs for one material"
)]
pub(super) fn bake(
    source: &Source,
    material: &str,
    base_colour: Option<&str>,
    base_normal: Option<&str>,
    paint: Option<PaintBake>,
    surface: Option<PaintBake>,
    metalness_range: [f32; 2],
    stickers: &[Sticker],
    edge: u32,
) -> Result<Baked> {
    let colour = if let Some(paint) = paint {
        let pixels = paint.mips.into_iter().next().expect("paint base level");
        Some(Image::rgba8(paint.edge, paint.edge, pixels))
    } else {
        read_image(source, base_colour, edge)?
    };
    let base_normal = read_image(source, base_normal, edge)?;
    let base_surface = surface.map(|surface| {
        let pixels = surface.mips.into_iter().next().expect("surface base level");
        Image::rgba8(surface.edge, surface.edge, pixels)
    });
    let size = (edge * edge * 4) as usize;
    let mut albedo = vec![0; size];
    let mut normal = vec![0; size];
    let mut surface = vec![0; size];
    let live: Vec<_> = stickers
        .iter()
        .enumerate()
        .flat_map(|(index, sticker)| {
            let [lo, exponent, hi] = sticker.holo_levels;
            [
                sticker.spectrum.as_ref().map(|source| LiveFinish {
                    sticker: index,
                    channel: 0,
                    source,
                    parameters: [
                        0.0,
                        sticker.sfx_boost,
                        lo,
                        exponent,
                        hi,
                        sticker.boost_factor,
                        f32::from(u8::from(sticker.clamp_spectrum)),
                        0.0,
                    ],
                    colour: None,
                }),
                sticker.glitter_normal.as_ref().map(|source| LiveFinish {
                    sticker: index,
                    channel: 1,
                    source,
                    parameters: [
                        1.0,
                        sticker.sfx_boost,
                        sticker.albedo_levels[0],
                        sticker.albedo_levels[1],
                        sticker.albedo_levels[2],
                        0.0,
                        sticker.glitter_scale,
                        f32::from(u8::from(sticker.automatic_pbr)),
                    ],
                    colour: Some(&sticker.colour),
                }),
            ]
            .into_iter()
            .flatten()
        })
        .collect();
    let stride = 4 * live.len();
    let mut projected_effects = vec![0; size * live.len()];
    let finish_pixels = if stride == 0 {
        Either::Right((0..size / 4).into_par_iter().map(|_| None))
    } else {
        Either::Left(projected_effects.par_chunks_exact_mut(stride).map(Some))
    };
    let projection = sticker_projection(stickers, material, edge);
    albedo
        .par_chunks_exact_mut(4)
        .zip(normal.par_chunks_exact_mut(4))
        .zip(surface.par_chunks_exact_mut(4))
        .zip(finish_pixels)
        .enumerate()
        .for_each(|(index, (((albedo, normal), surface), finish_pixel))| {
            let u = ((index % edge as usize) as f32 + 0.5) / edge as f32;
            let v = ((index / edge as usize) as f32 + 0.5) / edge as f32;
            let [red, green, blue, alpha] = colour
                .as_ref()
                .map_or([1.0; 4], |image| image.sample_srgb(u, v, [false; 2]));
            let mut rgb = [red, green, blue];
            let mut encoded = base_normal.as_ref().map_or([128.0 / 255.0; 2], |image| {
                let [r, g, ..] = sample_linear(image, u, v, [false; 2]);
                [r, g]
            });
            let [mut roughness, raw_metal, mut ao, cloth] =
                base_surface.as_ref().map_or([0.5, 0.0, 1.0, 0.0], |image| {
                    sample_linear(image, u, v, [false; 2])
                });
            let mut metalness = lerp(metalness_range[0], metalness_range[1], raw_metal);
            let mut finish = [[0.0; 4]; 10];
            if let Some(position) = projection[index] {
                for (slot, sticker) in stickers.iter().enumerate() {
                    let Some(uv) = sticker.uv_at(position) else {
                        continue;
                    };
                    let decal = sticker.sample(uv);
                    if decal.alpha == 0.0 {
                        continue;
                    }
                    rgb = blend(rgb, decal.colour.map(|c| c.clamp(0.0, 1.0)), decal.alpha);
                    roughness = lerp(roughness, decal.roughness, decal.alpha);
                    metalness = lerp(metalness, decal.metalness, decal.alpha);
                    if finish_pixel.is_some() {
                        for (effect, pixel) in live.iter().zip(&mut finish) {
                            if effect.sticker == slot {
                                let [mask, horizontal, vertical, effect_alpha] =
                                    decal.finish[effect.channel];
                                let weight = mask * decal.alpha;
                                *pixel = [
                                    weight,
                                    horizontal * weight,
                                    vertical * weight,
                                    effect_alpha * weight,
                                ];
                            } else {
                                for channel in pixel.iter_mut() {
                                    *channel *= 1.0 - decal.alpha;
                                }
                            }
                        }
                    }
                    ao = lerp(ao, ao.powf(0.75), decal.alpha);
                    let base = decode_normal(encoded);
                    let relief =
                        std::array::from_fn(|i| base[i] + decal.normal[i] * decal.alpha * 2.0);
                    let [r, g, ..] = encode_normal(blend(base, normalize(relief), decal.alpha));
                    encoded = [f32::from(r) / 255.0, f32::from(g) / 255.0];
                }
            }
            let [red, green, blue] = rgb.map(|channel| byte(linear_to_srgb(channel)));
            albedo.copy_from_slice(&[red, green, blue, byte(alpha)]);
            normal.copy_from_slice(&[byte(encoded[0]), byte(encoded[1]), 0, 255]);
            surface.copy_from_slice(&[roughness, metalness, ao, cloth].map(byte));
            if let Some(pixel) = finish_pixel {
                for (dst, effect) in pixel.as_chunks_mut::<4>().0.iter_mut().zip(finish) {
                    dst.copy_from_slice(&effect.map(byte));
                }
            }
        });
    let mut descriptions = Vec::new();
    let mut finishes = Vec::new();
    for (slot, live) in live.into_iter().enumerate() {
        let offset = slot * 4;
        let pixels: Vec<_> = projected_effects
            .chunks_exact(stride)
            .flat_map(|pixel| pixel[offset..offset + 4].iter().copied())
            .collect();
        if !pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[0] != 0) {
            continue;
        }
        descriptions.extend(live.parameters.into_iter().flat_map(f32::to_le_bytes));
        finishes.push(
            super::skinned::baked_levels(surface_mips(edge, pixels))
                .into_iter()
                .filter(|mip| mip.width <= 1024)
                .collect(),
        );
        finishes.push(vec![live.source.rgba8_level()]);
        if let Some(colour) = live.colour {
            finishes.push(vec![colour.rgba8_level()]);
        }
    }
    if !descriptions.is_empty() {
        finishes.insert(
            0,
            vec![VtexMip {
                width: 8,
                height: u32::try_from(descriptions.len() / 32)
                    .expect("at most ten sticker effects"),
                data: descriptions,
            }],
        );
    }
    Ok(Baked {
        colour: PaintBake::with_mips(edge, albedo),
        normal: surface_mips(edge, normal),
        surface: surface_mips(edge, surface),
        finishes,
    })
}

/// Rasterize the weapon's second UV set into the first so the composited
/// colour, normals and surface still share one UV stream in VSKM.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "texture coordinates are clamped to the allocated raster"
)]
fn sticker_projection(stickers: &[Sticker], material: &str, edge: u32) -> Vec<Option<[f32; 2]>> {
    let mut raster = vec![None; edge as usize * edge as usize];
    let draws = stickers
        .first()
        .into_iter()
        .flat_map(|sticker| sticker.projection.iter());
    for triangle in draws
        .filter(|draw| draw.material == material)
        .flat_map(|draw| &draw.triangles)
    {
        if !overlaps_sticker(triangle.sticker, stickers) {
            continue;
        }
        let [a, b, c] = triangle.paint;
        let ab = [b[0] - a[0], b[1] - a[1]];
        let ac = [c[0] - a[0], c[1] - a[1]];
        let cross = |a: [f32; 2], b: [f32; 2]| a[0] * b[1] - a[1] * b[0];
        let determinant = cross(ab, ac);
        if determinant.abs() <= f32::EPSILON {
            continue;
        }
        let min = [0, 1].map(|axis| a[axis].min(b[axis]).min(c[axis]));
        let max = [0, 1].map(|axis| a[axis].max(b[axis]).max(c[axis]));
        // A chart can cross a repeat boundary, but a triangle which repeats
        // itself across a full tile cannot carry a unique baked decal.
        if (0..2).any(|axis| max[axis] - min[axis] > 1.0) {
            continue;
        }
        let bounds = |axis: usize, tile: f32| {
            let pixel = |uv: f32| ((uv - tile) * edge as f32).clamp(0.0, edge as f32);
            pixel(min[axis]).floor() as usize..pixel(max[axis]).ceil() as usize
        };
        for ty in min[1].floor() as i32..=max[1].floor() as i32 {
            for tx in min[0].floor() as i32..=max[0].floor() as i32 {
                for y in bounds(1, ty as f32) {
                    for x in bounds(0, tx as f32) {
                        let p = [
                            tx as f32 + (x as f32 + 0.5) / edge as f32 - a[0],
                            ty as f32 + (y as f32 + 0.5) / edge as f32 - a[1],
                        ];
                        let wb = cross(p, ac) / determinant;
                        let wc = cross(ab, p) / determinant;
                        let wa = 1.0 - wb - wc;
                        if wa >= 0.0 && wb >= 0.0 && wc >= 0.0 {
                            let position = std::array::from_fn(|axis| {
                                wa * triangle.sticker[0][axis]
                                    + wb * triangle.sticker[1][axis]
                                    + wc * triangle.sticker[2][axis]
                            });
                            if stickers
                                .iter()
                                .any(|sticker| sticker.uv_at(position).is_some())
                            {
                                raster[y * edge as usize + x] = Some(position);
                            }
                        }
                    }
                }
            }
        }
    }
    raster
}

#[cfg(test)]
mod tests {
    use super::super::{
        format::{MODEL, parse_model},
        skinned::ModelManifest,
    };
    use super::*;

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL"]
    fn real_fire_serpent_projects_five_recorded_stickers() {
        let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
        let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
        let slots = [
            [7294, 0, 3_188_486_988, 1_037_723_512, 0, 3_242_196_992, 0],
            [8261, 3, 1_047_686_024, 1_015_807_328, 0, 3_225_419_776, 0],
            [9654, 2, 1_042_716_654, 1_014_425_120, 0, 0, 1_060_991_140],
            [9658, 3, 1_043_149_394, 1_010_747_424, 0, 0, 0],
            [
                7595,
                3,
                1_039_489_928,
                1_021_232_256,
                0,
                1_106_247_680,
                1_054_615_798,
            ],
        ]
        .map(Some);
        super::super::with_source(&store, |source| {
            let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
            let model = super::super::read_model(source, path)?;
            let meshes = super::super::weapon_body(&model, Some(true));
            let stickers = Sticker::read(source, &source.read(path)?, &meshes, slots, 256)?;
            assert_eq!(stickers.len(), slots.len());
            let material = "materials/models/weapons/v_models/rif_ak47/ak47.vmat";
            for (slot, sticker) in stickers.iter().enumerate() {
                assert!(
                    sticker.spectrum.is_none() && sticker.glitter_normal.is_none(),
                    "paper sticker slot {slot}"
                );
                let raster = sticker_projection(std::slice::from_ref(sticker), material, 256);
                let texels = raster
                    .into_iter()
                    .flatten()
                    .filter_map(|point| sticker.uv_at(point))
                    .filter(|&uv| sticker.sample(uv).alpha > 0.0)
                    .count();
                assert!(texels > 0, "sticker slot {slot} has no visible texels");
                println!("Fire Serpent slot {slot}: {texels} covered texels at 256 px");
            }
            Ok(())
        })
        .expect("real Fire Serpent sticker projection");

        let anchor = [1_092_993_635, 1_054_731_433, 1_081_021_402].map(f32::from_bits);
        let bytes = store
            .build_first_person_weapon(
                7,
                Some((180, 572, 0.117_184_475)),
                slots,
                false,
                true,
                Some((10, Some(anchor))),
            )
            .expect("FalleN's Fire Serpent");
        let (manifest, _) = MODEL.open::<serde_json::Value>(&bytes).unwrap();
        assert!(manifest.get("stickerFinishMasks").is_none());
        write_weapon("weapon_7_fallen_FirstPerson.vskm", &bytes);
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL"]
    fn real_ak47_emits_holo_glitter_and_foil_mask() {
        let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
        let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
        let schema = store.item_schema().unwrap();
        let mut slots = [None; 5];
        for (slot, name) in [
            "alyx/big_hugs_holo",
            "antwerp2022/astr_glitter",
            "alyx/health_foil",
        ]
        .into_iter()
        .enumerate()
        {
            let id = schema
                .stickers
                .iter()
                .find_map(|(&id, path)| (path == name).then_some(id))
                .unwrap_or_else(|| panic!("missing installed sticker {name}"));
            slots[slot] = Some([id, 0, 0, 0, 0, 0, 0]);
        }
        let bytes = store
            .build_first_person_weapon(7, Some((180, 572, 0.1172)), slots, false, false, None)
            .unwrap();
        let (manifest, _) = MODEL.open::<ModelManifest>(&bytes).unwrap();
        let [slot] = manifest.sticker_finish_masks.as_slice() else {
            panic!("expected one decorated material with a finish mask");
        };
        let (model, binary) = parse_model(&bytes, true).unwrap();
        assert!(
            model
                .draws
                .iter()
                .any(|draw| draw.material == slot.material)
        );
        let texture = &model.textures[slot.texture];
        assert_eq!(texture.encoding, crate::container::Encoding::Rgba8);
        assert_eq!((texture.mips[0].width, texture.mips[0].height), (8, 2));
        let descriptions = super::super::format::ModelMip::level(&model, slot.texture, 0, binary);
        assert_eq!(&descriptions[..4], &0.0_f32.to_le_bytes());
        assert_eq!(&descriptions[32..36], &1.0_f32.to_le_bytes());
        for layer in [slot.texture + 1, slot.texture + 3] {
            let level = super::super::format::ModelMip::level(&model, layer, 0, binary);
            let pixels = level.as_chunks::<4>().0;
            let covered = pixels.iter().filter(|pixel| pixel[0] != 0).count();
            assert!(covered > 0 && covered < pixels.len());
            assert!(pixels.iter().any(|pixel| pixel[1] != 0 && pixel[2] != 0));
        }
        write_weapon("weapon_7_holo_glitter_foil_FirstPerson.vskm", &bytes);
    }

    fn write_weapon(name: &str, bytes: &[u8]) {
        if let Some(directory) = std::env::var_os("VIBE_PLAYER_OUT") {
            std::fs::write(std::path::Path::new(&directory).join(name), bytes).unwrap();
        }
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL"]
    fn real_ak47_projects_native_sticker_finishes_and_scratches() {
        let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
        let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
        super::super::with_source(&store, |source| {
            let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
            let model = super::super::read_model(source, path)?;
            let model_bytes = source.read(path)?;
            let meshes = super::super::weapon_body(&model, Some(true));
            let schema = source.schema()?;
            for (name, finish) in [
                ("antwerp2022/spir_gold", "gold"),
                ("alyx/health_foil", "foil"),
                ("alyx/big_hugs_holo", "holo"),
                ("antwerp2022/astr_glitter", "glitter"),
                ("csgo10/gotv_lenticular", "lenticular"),
            ] {
                let id = schema.stickers.iter().find_map(|(&id, path)| (path == name).then_some(id)).unwrap();
                let build = |wear: f32| {
                    let mut slots = [None; 5];
                    slots[0] = Some([id, 0, 0, 0, 0, 0, wear.to_bits()]);
                    Sticker::read(source, &model_bytes, &meshes, slots, 256)
                };
                let pristine = build(0.0)?;
                let worn = build(0.95)?;
                let [sticker] = pristine.as_slice() else { panic!("authored layout for {name}") };
                let [worn] = worn.as_slice() else { panic!("authored worn layout for {name}") };
                assert!(sticker.normal.is_some() && worn.scratches.is_some());
                assert_eq!(sticker.metallic, matches!(finish, "foil" | "gold"));
                assert_eq!(sticker.spectrum.is_some(), matches!(finish, "holo" | "lenticular"));
                assert_eq!(sticker.glitter_normal.is_some(), finish == "glitter");
                let mut clean_coverage = 0.0;
                let mut worn_coverage = 0.0;
                let mut largest_metal = 0.0f32;
                let mut relief = 0.0f32;
                let mut coverage = [0.0_f32; 2];
                for y in 0_u16..128 {
                    for x in 0_u16..128 {
                        let uv = [x, y].map(|axis| (f32::from(axis) + 0.5) / 128.0);
                        let clean = sticker.sample(uv);
                        clean_coverage += clean.alpha;
                        worn_coverage += worn.sample(uv).alpha;
                        for (peak, value) in coverage.iter_mut().zip(clean.finish) {
                            *peak = peak.max(value[0] * clean.alpha);
                        }
                        if clean.alpha > 0.9 {
                            largest_metal = largest_metal.max(clean.metalness);
                            relief = relief.max(clean.normal[0].hypot(clean.normal[1]));
                        }
                    }
                }
                assert!(clean_coverage > 0.0 && worn_coverage < clean_coverage * 0.98, "{name}");
                assert_eq!(
                    coverage.map(|value| value > 0.0),
                    [
                        matches!(finish, "holo" | "lenticular"),
                        finish == "glitter",
                    ],
                    "{name}"
                );
                match finish {
                    "foil" | "gold" => assert!(largest_metal > 0.99 && relief > 0.05),
                    "glitter" => assert!(largest_metal > 0.1 && relief > 0.005),
                    _ => {}
                }
                println!("{name}: clean coverage {clean_coverage:.1}, worn {worn_coverage:.1}, metalness {largest_metal:.3}, relief {relief:.3}");
            }
            Ok(())
        }).expect("CS2 sticker finishes");

        let args = (180, 572, 0.1172);
        let clean = store
            .build_first_person_weapon(7, Some(args), [None; 5], false, false, None)
            .unwrap();
        let mut slots = [None; 5];
        slots[0] = Some([5342, 0, 0, 0, 0, 0, 0]);
        let gold = store
            .build_first_person_weapon(7, Some(args), slots, false, false, None)
            .unwrap();
        let (plain, plain_binary) = super::super::parse_model(&clean, true).unwrap();
        let (marked, marked_binary) = super::super::parse_model(&gold, true).unwrap();
        let plain_body = plain.materials[0];
        let marked_body = marked.materials[marked.draws[0].material];
        let base_textures = [
            plain_body.texture,
            plain_body.surface.normal,
            plain_body.surface.roughness_metalness,
        ];
        let sticker_textures = [
            marked_body.texture,
            marked_body.surface.normal,
            marked_body.surface.roughness_metalness,
        ];
        for (base, marked_texture) in base_textures.into_iter().zip(sticker_textures) {
            let base = base.unwrap();
            let marked_texture = marked_texture.unwrap();
            let mip = &marked.textures[marked_texture].mips[0];
            assert_eq!(mip.width, super::super::WEAPON_FINISH_EDGE);
            assert_eq!(plain.textures[base].mips[0].width, mip.width);
            assert_ne!(
                super::super::format::ModelMip::level(&plain, base, 0, plain_binary),
                super::super::format::ModelMip::level(&marked, marked_texture, 0, marked_binary),
            );
        }
    }
}
