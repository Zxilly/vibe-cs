//! Glove color and textile surface response from the installed compositor.
//! Kits either pack a palette index in the layer mask's alpha or supply a
//! separate tint-ID image and paired surface and substrate textiles.

mod textile;

use std::collections::BTreeMap;

use rayon::prelude::*;

use super::{
    PaintBake, Source, SurfaceParams, attribute_names,
    composite::{Placement, Transform, lerp, pick, vector},
    material_params, procedures,
    recipe::{Composite, Params, Value},
    required,
    texture::{Image, linear_to_srgb, srgb_to_linear},
};
use crate::{
    ActorPackage, Result, SourceAssetError,
    native_actors::stickers::{decode_normal, encode_normal, normalize},
};

pub(in crate::native_actors) fn bake_glove_paint(
    source: &ActorPackage,
    material: &str,
    composite_path: &str,
    seed: u32,
    wear: f32,
    edge: u32,
) -> Result<Option<PaintBake>> {
    let target = required(source, material)?;
    let attributes = attribute_names(&target)?;
    if !attributes.contains(&"composite_target") {
        return Ok(None);
    }
    let mut found = Vec::new();
    if !procedures(source, composite_path, &mut found)? {
        return Ok(None);
    }
    let composite = Composite::for_target(&found, material, &attributes)?;
    let Some(paint) = composite.paint_material() else {
        return Ok(None);
    };
    let paint = required(source, paint)?;
    let shader = paint.field("m_shaderName")?.string()?;
    // The two flags are independent. The Specialist right material has both.
    let flag = |name: &str| {
        let value = f32::from(u8::from(attributes.contains(&name)));
        Params::from([(name.to_owned(), Value::Numbers(vec![value]))])
    };
    let params = BTreeMap::from([
        ("paint", material_params(&paint)?),
        ("target", material_params(&target)?),
        ("handedness", flag("left")),
        ("material_seed", flag("seed_offset")),
    ]);
    let Some(params) = composite.bake_params(&params, seed)? else {
        return Ok(None);
    };
    let target = SurfaceParams(params.target);
    let params = params.colour;
    let wear = wear.clamp(0.0, 1.0);
    let (colour, surface, normal) = match shader {
        "csgo_customglove.vfx" => {
            let glove = Glove::read(source, &params, wear, edge)?;
            render(edge, |u, v| glove.sample(u, v))
        }
        "csgo_customglove_preview.vfx" => {
            let glove = textile::TextileGlove::read(source, &params, wear, edge)?;
            render(edge, |u, v| glove.sample(u, v))
        }
        _ => return Ok(None),
    };
    let mut bake = PaintBake::with_mips(edge, colour);
    bake.surface = Some(surface);
    bake.normal = Some(normal);
    bake.target = Some(target);
    Ok(Some(bake))
}

/// `csgo_customglove` VCS compiled expression defaults for `g_vTextileAlbedoLevels`
/// (`[0.045, -log2(1 - 0.6), 2.0 - 1.0]`) and `g_vMetallicTextileAlbedoLevels`
/// (`[0.08, -log2(1 - 0.6), 2.0 - 1.08]`).
const DEFAULT_TEXTILE_LEVELS: [f32; 3] = [0.045, 1.321_928_1, 1.0];
const DEFAULT_METALLIC_LEVELS: [f32; 3] = [0.08, 1.321_928_1, 0.92];

struct Glove {
    masks: Image,
    surface: Option<Image>,
    base_normal: Option<Image>,
    pattern: Option<Image>,
    palette: [[f32; 3]; 8],
    metal: [f32; 4],
    damage: [f32; 4],
    damage_saturation: [f32; 4],
    detail_black_point: [f32; 4],
    detail_black_point_compensation: [f32; 4],
    detail_grunge: [f32; 4],
    grime_saturation: [f32; 4],
    grime_brightness: [f32; 4],
    grunge_max: [f32; 4],
    /// Textile and metallic albedo levels (`g_vTextileAlbedoLevels` /
    /// `g_vMetallicTextileAlbedoLevels` dynamic expressions in `csgo_customglove`).
    albedo_levels: [[f32; 3]; 2],
    detail: [Option<Image>; 4],
    detail_normal: [Option<Image>; 4],
    damage_normal: [Option<Image>; 4],
    grunge: [Option<Image>; 4],
    noise: Option<Image>,
    detail_scale: [f32; 4],
    detail_normal_contrast: [f32; 4],
    roughness_contrast: [f32; 4],
    roughness_brightness: [f32; 4],
    detail_cloth: [f32; 4],
    damage_cloth: [f32; 4],
    damage_level_min: [f32; 4],
    damage_level_max: [f32; 4],
    damage_roughness_contrast: [f32; 4],
    damage_roughness_brightness: [f32; 4],
    damage_edge_roughness: [f32; 4],
    damage_metalness: [f32; 4],
    damage_edge_metalness: [f32; 4],
    damage_edge_width: [f32; 4],
    damage_bleaching: [f32; 4],
    wear_bleaching: [f32; 4],
    curvature_power: [f32; 4],
    curvature_boost: [f32; 4],
    grunge_uv: Transform,
    grunge_rotation: (f32, f32),
    grunge_roughness_brightness: [f32; 4],
    colour_mask_blur: f32,
    pattern_palette: [usize; 4],
    pattern_mode: usize,
    pattern_region: usize,
    pattern_metal: f32,
    pattern_uv: Transform,
    pattern_flip: f32,
    pattern_detail: f32,
    paint_thickness: f32,
    paint_durability: f32,
    pattern_roughness: f32,
    wear: f32,
    /// One bake texel in UV, the CPU stand-in for screen-space derivatives.
    texel: f32,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "material selects a discrete authored palette or mode"
)]
fn integer(value: f32) -> usize {
    value as usize
}

impl Glove {
    #[allow(clippy::cast_precision_loss, reason = "small bounded bake edge")]
    fn read(source: &impl Source, params: &Params, wear: f32, edge: u32) -> Result<Self> {
        let scalar = |name: &str, default| vector(params, name, [default])[0];
        let texture = |name: &str| {
            params
                .get(name)
                .and_then(Value::text)
                .filter(|name| !name.is_empty())
                .map(|path| source.texture(path, edge))
                .transpose()
        };
        let masks = texture("g_tLayerMask")?
            .ok_or_else(|| SourceAssetError::InvalidKv3("glove without a layer mask".to_owned()))?;
        let surface = texture("g_tSurface")?;
        let pattern = if scalar("F_PATTERN", 0.0) == 0.0 {
            None
        } else {
            texture("g_tPattern")?
        };
        let palette = std::array::from_fn(|index| {
            vector(params, &format!("g_vColorTint{}", index + 1), [0.5; 3])
        });
        let layer_values = |name: &str, default| {
            std::array::from_fn(|layer| scalar(&format!("{name}{}", layer + 1), default))
        };
        let layer_textures = |name: &str| -> Result<[Option<Image>; 4]> {
            let mut textures = [None, None, None, None];
            for (layer, slot) in textures.iter_mut().enumerate() {
                *slot = texture(&format!("{name}{}", layer + 1))?;
            }
            Ok(textures)
        };
        let levels: [[f32; 2]; 4] = std::array::from_fn(|layer| {
            vector(params, &format!("g_vDamageLevels{}", layer + 1), [0.0, 1.0])
        });
        let textile = vector(params, "g_vTextileAlbedoLevels", DEFAULT_TEXTILE_LEVELS);
        let metallic = vector(
            params,
            "g_vMetallicTextileAlbedoLevels",
            if params.contains_key("g_vTextileAlbedoLevels") {
                textile
            } else {
                DEFAULT_METALLIC_LEVELS
            },
        );
        let albedo_levels = [textile, metallic];
        let detail_black_point = layer_values("g_fDetailBlackPoint", 0.047);
        let detail_black_point_compensation = std::array::from_fn(|layer| {
            let key = format!("g_fDetailBlackPointCompensation{}", layer + 1);
            vector(params, &key, [1.0 - detail_black_point[layer]])[0]
        });
        let pattern_palette = vector(params, "g_vPatternPaletteIndices", [1.0, 2.0, 3.0, 4.0])
            .map(|value| integer(value).clamp(1, 8) - 1);
        let pattern_flip = if scalar("g_bFlipFixup", 0.0) == 0.0 {
            1.0
        } else {
            -1.0
        };
        let grunge_angle = scalar("g_fGrungeTexCoordRotation", 0.0);
        Ok(Self {
            masks,
            surface,
            base_normal: texture("g_tNormal")?,
            pattern,
            palette,
            metal: layer_values("g_fDetailMetalness", 0.0),
            damage: layer_values("g_fDamageBrightness", -0.3),
            damage_saturation: layer_values("g_fDamageSaturation", 0.0),
            detail_black_point,
            detail_black_point_compensation,
            detail_grunge: layer_values("g_fDetailGrunge", 0.0),
            grime_saturation: layer_values("g_fGrimeSaturation", 0.0),
            grime_brightness: layer_values("g_fGrimeBrightness", 0.0),
            grunge_max: layer_values("g_fGrungeMax", 0.0),
            albedo_levels,
            detail: layer_textures("g_tDetail")?,
            detail_normal: layer_textures("g_tDetailNormal")?,
            damage_normal: layer_textures("g_tDamageNormal")?,
            grunge: layer_textures("g_tGrunge")?,
            noise: texture("g_tNoise")?,
            detail_scale: layer_values("g_fDetailScale", 4.0),
            detail_normal_contrast: layer_values("g_fDetailNormalContrast", 1.0),
            roughness_contrast: layer_values("g_fDetailRoughnessContrast", 1.0),
            roughness_brightness: layer_values("g_fDetailRoughnessBrightness", 1.0),
            detail_cloth: layer_values("g_fDetailCloth", 0.0),
            damage_cloth: layer_values("g_fDamageCloth", 0.0),
            damage_level_min: levels.map(|[min, _]| min),
            damage_level_max: levels.map(|[_, max]| max),
            damage_roughness_contrast: layer_values("g_fDamageRoughnessContrast", 0.0),
            damage_roughness_brightness: layer_values("g_fDamageRoughnessBrightness", 1.0),
            damage_edge_roughness: layer_values("g_fDamageEdgeRoughness", 0.8),
            damage_metalness: layer_values("g_fDamageMetalness", 0.0),
            damage_edge_metalness: layer_values("g_fDamageEdgeMetalness", 0.0),
            damage_edge_width: layer_values("g_fDamageNormalEdgeWidth", 1.0),
            damage_bleaching: layer_values("g_fDamageBleaching", 0.0),
            wear_bleaching: layer_values("g_fWearBleaching", 0.25),
            curvature_power: layer_values("g_fCurvaturePower", 1.0),
            curvature_boost: layer_values("g_fCurvatureWearBoost", 0.0),
            grunge_uv: Placement {
                scale: scalar("g_fGrungeTexCoordScale", 2.5),
                offset: vector(params, "g_fGrungeTexCoordOffset", [0.0; 2]),
                rotation: grunge_angle,
            }
            .exact_transform(),
            grunge_rotation: (-grunge_angle).to_radians().sin_cos(),
            grunge_roughness_brightness: layer_values("g_fGrungeRoughnessBrightness", 0.0),
            colour_mask_blur: scalar("g_fColorMaskBlur", 2.0),
            pattern_palette,
            wear: wear.powf(scalar("g_fWearExponent", 1.0)),
            pattern_mode: integer(scalar("g_nPatternMode", 0.0)),
            // Kits author the 1-based colour region; the shader indexes the 0-based coverage with it.
            pattern_region: integer(scalar("g_nPatternReplaceIndex", 1.0)).saturating_sub(1),
            pattern_metal: scalar("g_fPatternMetalness", 0.0),
            pattern_uv: Placement {
                scale: scalar("g_fPatternTexCoordScale", 2.5),
                offset: vector(params, "g_fPatternTexCoordOffset", [0.0; 2]),
                rotation: pattern_flip * scalar("g_fPatternTexCoordRotation", 0.0),
            }
            .exact_transform(),
            pattern_flip,
            pattern_detail: scalar("g_fPatternDetailInfluence", 0.0),
            paint_thickness: scalar("g_fPaintThickness", 1.0),
            paint_durability: scalar("g_fPaintDurability", 0.5),
            pattern_roughness: scalar("g_fPatternRoughnessBrightness", 1.0),
            texel: 1.0 / edge as f32,
        })
    }

    fn pattern_coordinates(&self, u: f32, v: f32, detail_green: f32) -> (f32, f32) {
        // g_bFlipFixup negates both texture X and the authored pattern rotation.
        let (x, y) = self.pattern_uv.apply(u * self.pattern_flip, v);
        let offset = (detail_green * 2.0 - 1.0) * self.pattern_detail / 1024.0;
        (x + offset, y + offset)
    }

    fn sample(&self, u: f32, v: f32) -> ([u8; 4], [u8; 4], [u8; 4]) {
        let mask = self.masks.sample(u, v);
        let layer = |values: [f32; 4]| blend(values, mask);
        // Alpha 1.0 lands on index 8, which selects no tint.
        let region_at =
            |u, v| Some(integer(self.masks.nearest(u, v)[3] * 8.0)).filter(|&index| index < 8);
        let blur = self.colour_mask_blur / 1024.0;
        let kernel = [0.319_728, 0.119_048, 0.051_02];
        let mut coverage = [0.0; 8];
        for y in -1_i16..=1 {
            for x in -1_i16..=1 {
                if let Some(region) = region_at(u + f32::from(x) * blur, v + f32::from(y) * blur) {
                    coverage[region] += kernel[usize::from(x.unsigned_abs() + y.unsigned_abs())];
                }
            }
        }
        // The compositor blurs the authored sRGB tints, then works in linear.
        let mut tint = [0.0; 3];
        for (weight, colour) in coverage.iter().zip(&self.palette) {
            for (out, channel) in tint.iter_mut().zip(colour) {
                *out += weight * channel;
            }
        }
        let tint = tint.map(srgb_to_linear);
        let mut detail = self.detail_at(u, v, mask);
        let mut paint = 0.0;
        let mut height = 1.0;
        let pattern = self.pattern.as_ref().map(|pattern| {
            let weight = if self.pattern_mode % 2 == 1 {
                1.0
            } else {
                coverage.get(self.pattern_region).copied().unwrap_or(0.0)
            };
            let (x, y) = self.pattern_coordinates(u, v, detail[1]);
            let texel = pattern.sample(x, y);
            let colour = if self.pattern_mode < 2 {
                let ink = texel[0] + texel[1] + texel[2];
                height = ink * self.paint_thickness;
                paint = ink.min(1.0)
                    * weight
                    * (self.paint_thickness - detail[2] * self.wear.powi(4)).clamp(0.0, 1.0);
                pick(self.pattern_palette.map(|index| self.palette[index]), texel)
            } else {
                [texel[0], texel[1], texel[2]]
            };
            (colour.map(srgb_to_linear), weight)
        });
        // Printed ink fills the textile grooves and shields the underlying fabric from damage.
        detail[1] = lerp(detail[1], 0.5, paint);
        let coating = paint * self.paint_thickness.min(1.0);
        let metal = pattern.map_or(layer(self.metal), |(_, weight)| {
            lerp(layer(self.metal), self.pattern_metal, weight)
        });
        let [surface_r, cavity_ao, wear_mask, damage] = self.surface_at(u, v);
        let damage = damage - coating * self.paint_durability;
        let curvature = surface_r.powf(layer(self.curvature_power));
        let (grunge_u, grunge_v) = self.grunge_uv.apply(u, v);
        let grunge_at = |u, v| {
            sample_layers(mask, |layer| {
                self.grunge[layer]
                    .as_ref()
                    .map_or([1.0; 4], |image| image.sample_srgb(u, v, [false; 2]))
            })
        };
        let grunge = grunge_at(grunge_u, grunge_v);
        let lo = layer(self.damage_level_min);
        let hi = layer(self.damage_level_max);
        let region_damage = |alpha: f32| {
            let amount = curvature * (damage * alpha + layer(self.curvature_boost));
            amount.clamp(0.0, 1.0)
        };
        let damage_at = |alpha| smoothstep(lo, hi, region_damage(alpha) * self.wear);
        let worn = damage_at(grunge[3]);
        // csgo_customglove Vulkan 0-0, detail B weights the early wear.
        let wear4x_mask = smoothstep(lo, hi, region_damage(grunge[3]) * (4.0 * self.wear));
        let detail_wear = (worn + wear4x_mask * (1.0 - worn) * detail[2]).clamp(0.0, 1.0);
        let edge_strength = layer(self.damage_edge_width);
        let width = (1.0 + height) * edge_strength / 1024.0;
        let mut edge_normal = [0.0; 2];
        let mut damage_edge = 0.0;
        for [x, y] in [[-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0], [1.0, -1.0]] {
            let offset_grunge = grunge_at(grunge_u + x * width, grunge_v + y * width);
            let delta = worn - damage_at(offset_grunge[3]);
            edge_normal[0] -= x * delta;
            edge_normal[1] -= y * delta;
            damage_edge += delta.abs();
        }
        let damage_edge = damage_edge * 0.25;
        // Rotate the grunge gradient back into tangent space.
        let (sin, cos) = self.grunge_rotation;
        let [edge_x, edge_y] = edge_normal;
        let edge_normal = [edge_x * cos - edge_y * sin, edge_x * sin + edge_y * cos]
            .map(|axis| axis * edge_strength * 0.25);
        let bleach = lerp(
            wear_mask
                * self.wear
                * layer(self.wear_bleaching)
                * detail[2]
                * (2.0 - height).clamp(0.0, 1.0),
            layer(self.damage_bleaching),
            worn,
        )
        .clamp(0.0, 1.0);
        let colour = pattern.map_or(tint, |(pattern, weight)| {
            mix(tint, mix(pattern, tint, detail_wear), weight)
        });
        // dFdx/dFdy of the curvature-weighted detail and summed surface, one bake texel apart.
        // Hold `mask` fixed across the finite difference so layer-mask seams do not inject
        // bright edge halos between adjacent textiles (e.g. blue fabric palm vs grey suede trim).
        let here = [
            detail[1] * curvature,
            detail[0] * curvature,
            surface_r + cavity_ao + wear_mask,
        ];
        let across = self.edge_fields(u + self.texel, v, mask, paint);
        let down = self.edge_fields(u, v + self.texel, mask, paint);
        let slope = |index: usize| [across[index] - here[index], down[index] - here[index]];
        let fibre = |[dx, dy]: [f32; 2]| {
            (1.0 - dx.abs()) * (1.0 - dy.abs()) * (dx.abs() + dy.abs()).min(1.0)
        };
        let [across_delta, down_delta] = slope(2);
        let fibre_edge = lerp(fibre(slope(0)), fibre(slope(1)), worn)
            * (1.0 - across_delta.abs().min(1.0))
            * (1.0 - down_delta.abs().min(1.0));
        let detail_luminance = (lerp(detail[1], detail[0], detail_wear) + fibre_edge).min(1.0);
        let gloss = detail[3];
        // The installed compositor blends alpha as gloss, then shapes perceptual roughness.
        let detail_roughness = (roughness(
            gloss,
            layer(self.roughness_contrast),
            layer(self.roughness_brightness),
        ) * lerp(1.0, self.pattern_roughness, coating))
        .min(1.0);
        let damage_roughness = roughness(
            detail[0],
            layer(self.damage_roughness_contrast),
            layer(self.damage_roughness_brightness),
        );
        let grunge_roughness =
            1.0 - luma([grunge[0], grunge[1], grunge[2]]) + layer(self.grunge_roughness_brightness);
        let roughness = lerp(
            lerp(
                lerp(detail_roughness, grunge_roughness, bleach),
                damage_roughness,
                worn,
            ),
            layer(self.damage_edge_roughness),
            damage_edge,
        );
        let metal = lerp(
            lerp(metal, layer(self.damage_metalness), worn),
            layer(self.damage_edge_metalness),
            damage_edge,
        );
        let cloth = lerp(
            layer(self.detail_cloth),
            layer(self.damage_cloth),
            detail_wear.max(damage_edge),
        ) * (1.0 - metal);
        let sample_normal = |image: &Option<Image>, u, v| {
            image.as_ref().map_or([128.0 / 255.0; 2], |image| {
                let [r, g, ..] = image.sample(u, v);
                [r, g]
            })
        };
        let scale = layer(self.detail_scale);
        let textile_normal = |images: &[Option<Image>; 4]| {
            decode_normal(sample_layers(mask, |layer| {
                sample_normal(&images[layer], u * scale, v * scale)
            }))
        };
        let detail_normal = mix(
            textile_normal(&self.detail_normal),
            [0.0, 0.0, 1.0],
            coating,
        );
        let damage_normal = textile_normal(&self.damage_normal);
        let textile = mix(detail_normal, damage_normal, worn);
        let detail_strength = layer(self.detail_normal_contrast);
        let base = decode_normal(sample_normal(&self.base_normal, u, v));
        let normal = encode_normal(normalize([
            base[0] + textile[0] * detail_strength + edge_normal[0],
            base[1] + textile[1] * detail_strength + edge_normal[1],
            base[2],
        ]));
        let colour = Albedo {
            colour,
            curvature,
            detail_luminance,
            grunge: [grunge[0], grunge[1], grunge[2]],
            noise: self
                .noise
                .as_ref()
                .map_or([0.0; 4], |image| image.sample(u * 2.0, v * 2.0)),
            surface: [surface_r, cavity_ao],
            wear: self.wear,
            worn,
            bleach,
            metal,
            detail_grunge: layer(self.detail_grunge),
            grime_saturation: layer(self.grime_saturation),
            grime_brightness: layer(self.grime_brightness),
            damage_saturation: layer(self.damage_saturation),
            damage_brightness: layer(self.damage),
            grunge_max: layer(self.grunge_max),
            levels: Some(self.albedo_levels),
        }
        .shade()
        .map(linear_to_srgb);
        // Output mode 3 folds the textile's normal and frayed edges into the cavity map.
        let occlusion = cavity_ao * textile[2].max(0.0).powf(0.2) * (1.0 - damage_edge * 0.2);
        (
            [colour[0], colour[1], colour[2], metal].map(byte),
            [roughness, metal, occlusion, cloth].map(byte),
            normal,
        )
    }

    fn surface_at(&self, u: f32, v: f32) -> [f32; 4] {
        self.surface
            .as_ref()
            .map_or([0.75, 1.0, 0.0, 0.0], |image| image.sample(u, v))
    }

    /// The shader shares a blended scale across the detail and textile normal maps.
    /// After the per-textile black points it applies layer one's levels to the mix.
    fn detail_at(&self, u: f32, v: f32, mask: [f32; 4]) -> [f32; 4] {
        let levels = |layer: usize, [r, g, b, a]: [f32; 4]| {
            let black = self.detail_black_point[layer];
            let compensation = self.detail_black_point_compensation[layer];
            [black + r * compensation, black + g * compensation, b, a]
        };
        let scale = blend(self.detail_scale, mask);
        let detail = sample_layers(mask, |layer| {
            levels(
                layer,
                self.detail[layer]
                    .as_ref()
                    .map_or([0.5, 0.5, 0.0, 0.5], |image| {
                        image.sample(u * scale, v * scale)
                    }),
            )
        });
        levels(0, detail)
    }

    /// The curvature-weighted detail G and R and the summed surface channels
    /// whose derivatives brighten fibre edges within the current material layer.
    fn edge_fields(&self, u: f32, v: f32, mask: [f32; 4], paint: f32) -> [f32; 3] {
        let [red, green, blue, _] = self.surface_at(u, v);
        let curvature = red.powf(blend(self.curvature_power, mask));
        let detail = self.detail_at(u, v, mask);
        [
            lerp(detail[1], 0.5, paint) * curvature,
            detail[0] * curvature,
            red + green + blue,
        ]
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "small bounded image coordinates"
)]
fn render(
    edge: u32,
    sample: impl Fn(f32, f32) -> ([u8; 4], [u8; 4], [u8; 4]) + Sync,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let stride = edge as usize * 4;
    let mut colour = vec![0; edge as usize * stride];
    let mut surface = vec![0; colour.len()];
    let mut normal = vec![0; colour.len()];
    colour
        .par_chunks_mut(stride)
        .zip(surface.par_chunks_mut(stride))
        .zip(normal.par_chunks_mut(stride))
        .enumerate()
        .for_each(|(y, ((colours, surfaces), normals))| {
            let v = (y as f32 + 0.5) / edge as f32;
            let pixels = colours
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(surfaces.as_chunks_mut::<4>().0)
                .zip(normals.as_chunks_mut::<4>().0);
            for (x, ((colour, surface), normal)) in pixels.enumerate() {
                (*colour, *surface, *normal) = sample((x as f32 + 0.5) / edge as f32, v);
            }
        });
    (colour, surface, normal)
}

fn roughness(gloss: f32, contrast: f32, brightness: f32) -> f32 {
    ((0.5 + contrast * (0.85 * (1.0 - gloss).powi(2) - 0.35)) * brightness).clamp(0.0, 1.0)
}

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2125 * r + 0.7154 * g + 0.0721 * b
}

/// Per-texel inputs of the `csgo_customglove` albedo (static combo 0, output
/// mode 0), colours in linear space.
struct Albedo {
    /// Blurred tint, blended with the pattern where it applies.
    colour: [f32; 3],
    curvature: f32,
    detail_luminance: f32,
    grunge: [f32; 3],
    noise: [f32; 4],
    /// Raw `g_tSurface` R and G.
    surface: [f32; 2],
    wear: f32,
    worn: f32,
    bleach: f32,
    metal: f32,
    detail_grunge: f32,
    grime_saturation: f32,
    grime_brightness: f32,
    damage_saturation: f32,
    damage_brightness: f32,
    grunge_max: f32,
    levels: Option<[[f32; 3]; 2]>,
}

impl Albedo {
    fn shade(&self) -> [f32; 3] {
        let boosted = self
            .colour
            .map(|channel| channel.max(channel * (1.0 + self.curvature * 0.5)));
        // The tint supplies the hue; the detail texture supplies the luminance.
        let hue = unit(boosted.map(|channel| channel.max(0.001)));
        let luminance = self.detail_luminance;
        let level = (luminance / luma(hue)).min(3.0 * luminance * max_channel(boosted));
        let albedo = hue.map(|channel| (channel * level).clamp(0.0, 1.0));
        let grunged = product(albedo, self.grunge).map(|channel| channel * 2.0);
        let grungy = mix(
            albedo,
            grunged,
            self.detail_grunge * (1.0 + self.wear * self.detail_grunge) * (1.0 - self.worn),
        );
        let grime = tone(
            self.grunge,
            self.grunge,
            luma(self.grunge),
            self.grime_saturation,
        )
        .map(|channel| channel * (1.0 + self.grime_brightness) * luminance);
        let bleached = mix(grungy, grime, self.bleach);
        let damaged = tone(
            bleached,
            self.colour,
            luma(bleached),
            self.damage_saturation,
        )
        .map(|channel| channel * (1.0 + self.damage_brightness));
        let damaged = mix(bleached, damaged, self.worn);
        let [cavity, sheen] = self.surface;
        let soiling = smoothstep(0.45, 0.75, (1.0 - cavity * sheen * sheen) * self.wear)
            * (1.0 - luma(self.colour) * 0.5)
            * self.grunge_max;
        let soiled = mix(damaged, product(self.grunge, damaged), soiling);
        let varied = vary(soiled, luma(self.colour), sheen.powi(8), self.noise);
        let Some([textile, metallic]) = self.levels else {
            return varied;
        };
        let [black, contrast, white] =
            std::array::from_fn(|axis| lerp(textile[axis], metallic[axis], self.metal));
        let hue = unit(varied.map(|channel| channel.max(0.0003)));
        let target = lerp(
            black.min(luma(mix(albedo, grunged, self.detail_grunge))),
            white,
            max_channel(varied).powf(contrast).clamp(0.0, 1.0),
        ) / max_channel(hue);
        mix(varied, hue.map(|channel| channel * target), self.wear)
    }
}

/// Moves `colour` toward the hue of `hue` at `luminance` for positive
/// amounts and toward grey for negative ones.
fn tone(colour: [f32; 3], hue: [f32; 3], luminance: f32, amount: f32) -> [f32; 3] {
    if amount <= 0.0 {
        return mix(colour, [luma(colour); 3], -amount);
    }
    let offset = unit(hue.map(|channel| channel * luma(hue))).map(|channel| channel - 0.577);
    let weight = (amount * (0.577 * offset.iter().sum::<f32>()).abs().powf(0.2)).clamp(0.0, 1.0);
    if weight <= 0.0 {
        return colour;
    }
    let target = unit(offset).map(|channel| (channel * 2.0 + 1.0).clamp(0.0, 1.0));
    let scale = luminance / luma(target);
    mix(colour, target.map(|channel| channel * scale), weight)
}

/// The compositor's hue variation, applied at every wear level: two
/// half-luminance targets derived from the dominant channel, chosen by noise.
fn vary(colour: [f32; 3], tint_luminance: f32, sheen: f32, noise: [f32; 4]) -> [f32; 3] {
    let half = luma(colour) * 0.5;
    let amount = (1.0 - tint_luminance).max(0.0).powf(3.5) * 0.3
        + length(colour.map(|channel| channel - half)) * 0.15
        + 0.05;
    let [r, g, b] = colour;
    let (warm, cool) = if r > g && r > b {
        ([0.6 + b, 1.0 + r, g], [0.2 + b, 0.6 + g, 1.0 + r])
    } else if g > r && g > b {
        ([0.6 + b, 1.0 + r, g], [0.2 + g, 0.6 + b, 1.0 + r])
    } else {
        ([0.6, 1.0, 0.0], [0.2, 0.6, 1.0])
    };
    let shifted = mix(
        tone(colour, cool, half, amount),
        tone(colour, warm, half, amount),
        (sheen * noise[0]).clamp(0.0, 1.0),
    );
    mix(
        shifted,
        colour,
        (noise[2] * (0.5 + sheen * 0.5)).clamp(0.0, 1.0),
    )
    .map(|channel| channel.clamp(0.0, 1.0))
}

/// Blend in the same order as `pick`, without decoding textures whose
/// weight is zero. A glove samples this stack for several neighbours.
fn sample_layers<const N: usize>(mask: [f32; 4], sample: impl Fn(usize) -> [f32; N]) -> [f32; N] {
    let mut result = sample(0);
    for (index, &weight) in mask[..3].iter().enumerate() {
        if weight != 0.0 {
            result = super::texture::mix(result, sample(index + 1), weight);
        }
    }
    result
}

fn blend(values: [f32; 4], mask: [f32; 4]) -> f32 {
    pick(values.map(|value| [value]), mask)[0]
}

fn mix(from: [f32; 3], to: [f32; 3], weight: f32) -> [f32; 3] {
    std::array::from_fn(|axis| lerp(from[axis], to[axis], weight))
}

fn product(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| left[axis] * right[axis])
}

fn length(vector: [f32; 3]) -> f32 {
    vector.iter().map(|axis| axis * axis).sum::<f32>().sqrt()
}

fn unit(vector: [f32; 3]) -> [f32; 3] {
    let length = length(vector);
    if length > 0.0 {
        vector.map(|axis| axis / length)
    } else {
        vector
    }
}

fn max_channel([r, g, b]: [f32; 3]) -> f32 {
    r.max(g).max(b)
}

fn smoothstep(lo: f32, hi: f32, value: f32) -> f32 {
    let t = ((value - lo) / (hi - lo).max(f32::EPSILON)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded byte"
)]
fn byte(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_weight_textiles_need_no_samples() {
        let mask = [0.0, 0.35, 0.0, 1.0];
        let values = [[0.1, 0.2], [0.7, 0.8], [0.5, 0.4], [0.3, 0.6]];
        let blended = sample_layers(mask, |index| {
            assert!(matches!(index, 0 | 2));
            values[index]
        });
        assert_eq!(blended, pick(values, mask));
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn real_glove_composite_bakes_nested_textiles() {
        let store =
            crate::Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
        let archive = store.actor_package().unwrap();
        let schema = store.item_schema().unwrap();
        let kit = &schema.paint_kits[&1410];
        assert_eq!(kit.name, "glove_sport_tech_gradient_bright");
        let path = kit.composite_material_path.as_deref().unwrap();
        assert_eq!(
            path,
            "gloves/paints/volatile_02/glove_sport_tech_gradient_bright.vcompmat"
        );
        let colours = ["left", "right"].map(|side| {
            let material = format!(
                "characters/models/shared/arms/glove_sporty/materials/glove_sporty_{side}.vmat"
            );
            let bake = bake_glove_paint(&archive, &material, path, 743, 0.12832, 128)
                .unwrap()
                .expect("sport glove with a nested paint material");
            assert_eq!(bake.mips.len(), 8);
            assert_eq!(bake.mips.last().unwrap().len(), 4);
            assert_eq!(bake.surface.unwrap().len(), 128 * 128 * 4);
            assert_eq!(bake.normal.unwrap().len(), 128 * 128 * 4);
            let pixels = bake.mips[0].as_chunks::<4>().0.iter();
            let blue = pixels
                .clone()
                .filter(|p| p[2].saturating_sub(p[1]) > 40)
                .count();
            let yellow = pixels
                .filter(|p| p[0].min(p[1]).saturating_sub(p[2]) > 40)
                .count();
            assert!(
                blue > 100 && yellow > 100,
                "{side} blue={blue} yellow={yellow}"
            );
            crc32fast::hash(&bake.mips[0])
        });
        assert_ne!(
            colours[0], colours[1],
            "the two seed inputs must produce distinct gradients"
        );
    }

    struct GloveTextures;

    impl Source for GloveTextures {
        fn data(&self, _: &str) -> Result<Option<crate::Kv3Value>> {
            Ok(None)
        }

        fn texture(&self, name: &str, _: u32) -> Result<Image> {
            let texels = match name {
                "layers" => [0; 8],
                "surface" => [255, 64, 0, 255, 255, 255, 0, 255],
                // Colour-mask alpha 32/255 and 64/255 floor to coverage slots 1 and 2.
                "region2" => [0, 0, 0, 32, 0, 0, 0, 32],
                "region3" => [0, 0, 0, 64, 0, 0, 0, 64],
                "pattern" => [255, 128, 0, 255, 255, 128, 0, 255],
                // Linear 128/255 ≈ 0.502 beside the 0.5 missing-detail default.
                "detail_mid" => [128, 128, 0, 128, 128, 128, 0, 128],
                // sRGB-authored grunge RGB (128/255 ≈ 0.216 linear) with linear alpha 255.
                "grunge_mid" => [128, 128, 128, 255, 128, 128, 128, 255],
                "grunge_white" => [255, 255, 255, 255, 255, 255, 255, 255],
                _ => panic!("unexpected glove texture {name}"),
            };
            Ok(Image::rgba8(2, 1, texels.to_vec()))
        }
    }

    /// Independent evaluation of the installed glove shader's texture matrix
    /// expressions with the Pandora kit scale, angle and detail displacement.
    #[test]
    fn glove_pattern_and_grunge_rotate_about_the_shader_pivot() {
        for (flip, expected) in [
            (0.0, [0.200_238_21, 3.196_370_4]),
            (1.0, [-0.006_865_92, 3.138_357_6]),
        ] {
            let params = Params::from([
                ("g_tLayerMask".into(), Value::Text("layers".into())),
                ("g_bFlipFixup".into(), Value::Numbers(vec![flip])),
                (
                    "g_fPatternDetailInfluence".into(),
                    Value::Numbers(vec![25.0]),
                ),
                ("g_fPatternTexCoordScale".into(), Value::Numbers(vec![3.8])),
                (
                    "g_fPatternTexCoordRotation".into(),
                    Value::Numbers(vec![30.0]),
                ),
                (
                    "g_fPatternTexCoordOffset".into(),
                    Value::Numbers(vec![0.12564, 0.97132]),
                ),
                (
                    "g_fGrungeTexCoordRotation".into(),
                    Value::Numbers(vec![90.0]),
                ),
                (
                    "g_fGrungeTexCoordOffset".into(),
                    Value::Numbers(vec![0.15, 0.25]),
                ),
            ]);
            let glove = Glove::read(&GloveTextures, &params, 0.0, 2).unwrap();
            let (x, y) = glove.pattern_coordinates(0.314_159, 0.522_533, 0.25);
            assert!((x - expected[0]).abs() < 1e-5 && (y - expected[1]).abs() < 1e-5);
            let (x, y) = glove.grunge_uv.apply(0.2, 0.4);
            assert!((x + 0.85).abs() < 1e-5 && (y - 0.75).abs() < 1e-5);
        }
    }

    #[test]
    fn glove_print_fills_textile_and_modulates_roughness() {
        let params = Params::from([
            ("g_tLayerMask".into(), Value::Text("layers".into())),
            ("F_PATTERN".into(), Value::Numbers(vec![1.0])),
            ("g_tPattern".into(), Value::Text("pattern".into())),
            ("g_fPaintThickness".into(), Value::Numbers(vec![1.0])),
            (
                "g_fPatternRoughnessBrightness".into(),
                Value::Numbers(vec![0.6]),
            ),
            ("g_tDetailNormal1".into(), Value::Text("pattern".into())),
        ]);
        let mut glove = Glove::read(&GloveTextures, &params, 0.0, 2).unwrap();
        let (_, printed, normal) = glove.sample(0.25, 0.25);
        glove.paint_thickness = 0.0;
        let (_, bare, bare_normal) = glove.sample(0.25, 0.25);
        assert_eq!((printed[0], bare[0]), (55, 92));
        assert_eq!(printed[2], 255);
        assert!(bare[2] < printed[2]);
        assert_eq!(&normal[..2], &[128, 128]);
        assert_ne!(normal, bare_normal);
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn real_pandora_gloves_use_paint_sheen_scale() {
        let store =
            crate::Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
        let glove = crate::GloveSpec {
            item_def: 5030,
            paint: crate::PaintSpec {
                kit: 10037,
                seed: 999,
                wear: 0.363_303_78,
            },
        };
        let model = store
            .load_native_agent(5037, None, Some(glove), true)
            .unwrap();
        let hands = model.materials.iter().filter(|material| {
            material
                .cloth_sheen
                .is_some_and(|sheen| (sheen[3] - 2.0).abs() < 1e-6)
        });
        assert_eq!(hands.count(), 2);
    }

    #[test]
    fn glove_cavity_changes_only_packed_occlusion() {
        let params = Params::from([
            ("g_tLayerMask".into(), Value::Text("layers".into())),
            ("g_tSurface".into(), Value::Text("surface".into())),
            ("g_vColorTint1".into(), Value::Numbers(vec![0.6, 0.4, 0.2])),
        ]);
        for (wear, roughness) in [(0.0, 92), (0.5, 110)] {
            let glove = Glove::read(&GloveTextures, &params, wear, 2).unwrap();
            let (albedo, surface, normal) = render(2, |u, v| glove.sample(u, v));
            // Both columns share the same baked albedo while carrying distinct cavity_ao (64 vs 255).
            assert_eq!(&albedo[..4], &albedo[4..8]);
            assert_eq!(&albedo[..8], &albedo[8..16]);
            assert_eq!(
                surface,
                [roughness, 0, 64, 0, roughness, 0, 255, 0].repeat(2)
            );
            assert_eq!(&normal[..4], &normal[4..8]);
        }
    }

    /// `g_nPatternReplaceIndex` is authored 1-based like the tints: `specialist_fade`'s
    /// index 2 patterns tint-2 texels and leaves the navy tint-3 palm untouched.
    #[test]
    fn glove_pattern_replaces_authored_one_based_region() {
        let bake = |mask: &str, pattern: f32| {
            let params = Params::from([
                ("g_tLayerMask".into(), Value::Text(mask.into())),
                ("F_PATTERN".into(), Value::Numbers(vec![pattern])),
                ("g_tPattern".into(), Value::Text("pattern".into())),
                ("g_nPatternMode".into(), Value::Numbers(vec![2.0])),
                ("g_nPatternReplaceIndex".into(), Value::Numbers(vec![2.0])),
                (
                    "g_vColorTint2".into(),
                    Value::Numbers(vec![0.27, 0.27, 0.3]),
                ),
                (
                    "g_vColorTint3".into(),
                    Value::Numbers(vec![0.15, 0.15, 0.38]),
                ),
            ]);
            let glove = Glove::read(&GloveTextures, &params, 0.0, 2).unwrap();
            render(2, |u, v| glove.sample(u, v)).0
        };
        assert_eq!(bake("region3", 1.0), bake("region3", 0.0));
        assert_ne!(bake("region2", 1.0), bake("region2", 0.0));
    }

    /// `g_tDetail` is sampled linearly (per `csgo_customglove` channel processor) so raw
    /// `128/255` matches the `0.5` missing-detail default, while `g_tGrunge` decodes its
    /// sRGB colour channels so mid-grey `128/255` grunge (`~0.216` linear, `* 2 = 0.43`)
    /// darkens the textile rather than leaving it neutral (`0.5 * 2 = 1.0`).
    #[test]
    fn glove_detail_is_linear_and_grunge_decodes_srgb() {
        let bake = |detail: Option<&str>, grunge: Option<&str>, detail_grunge: f32| {
            let mut params = Params::from([
                ("g_tLayerMask".into(), Value::Text("layers".into())),
                ("g_tSurface".into(), Value::Text("surface".into())),
                ("g_vColorTint1".into(), Value::Numbers(vec![0.6, 0.4, 0.2])),
                (
                    "g_fDetailGrunge1".into(),
                    Value::Numbers(vec![detail_grunge]),
                ),
            ]);
            if let Some(name) = detail {
                params.insert("g_tDetail1".into(), Value::Text(name.into()));
            }
            if let Some(name) = grunge {
                params.insert("g_tGrunge1".into(), Value::Text(name.into()));
            }
            let glove = Glove::read(&GloveTextures, &params, 0.0, 2).unwrap();
            let (albedo, surface, _) = render(2, |u, v| glove.sample(u, v));
            (albedo, surface)
        };
        let (linear_detail, linear_surface) = bake(Some("detail_mid"), None, 0.0);
        let (default_detail, default_surface) = bake(None, None, 0.0);
        for (left, right) in linear_detail
            .iter()
            .zip(&default_detail)
            .chain(linear_surface.iter().zip(&default_surface))
        {
            assert!(
                left.abs_diff(*right) <= 1,
                "{linear_detail:?} vs {default_detail:?}"
            );
        }

        let (no_grunge, _) = bake(Some("detail_mid"), Some("grunge_white"), 0.0);
        let (mid_grunge, _) = bake(Some("detail_mid"), Some("grunge_mid"), 0.8);
        assert!(
            mid_grunge[0] + 20 < no_grunge[0],
            "sRGB mid-grey grunge should noticeably darken linear albedo: {mid_grunge:?} vs {no_grunge:?}"
        );
    }

    /// Expected values come from an independent evaluation of the
    /// `csgo_customglove` static combo 0 GLSL (glove0.vfx main, output mode 0).
    #[test]
    fn glove_albedo_matches_customglove_combo0() {
        let navy = [0.2, 0.2, 0.6].map(srgb_to_linear);
        let cases = [
            (
                Albedo {
                    colour: navy,
                    curvature: 0.75,
                    detail_luminance: 0.5,
                    grunge: [0.5, 0.45, 0.3],
                    noise: [0.3, 0.0, 0.4, 0.0],
                    surface: [0.75, 0.9],
                    wear: 0.0,
                    worn: 0.0,
                    bleach: 0.0,
                    metal: 0.0,
                    detail_grunge: 0.25,
                    grime_saturation: 0.005,
                    grime_brightness: 0.557,
                    damage_saturation: 0.042,
                    damage_brightness: 318.0 / 1000.0,
                    grunge_max: 0.567,
                    levels: None,
                },
                [0.056_646, 0.065_314, 0.493_829],
            ),
            (
                Albedo {
                    colour: [0.5, 0.2, 0.1],
                    curvature: 0.6,
                    detail_luminance: 0.7,
                    grunge: [0.6, 0.5, 0.4],
                    noise: [0.8, 0.1, 0.2, 0.0],
                    surface: [0.4, 0.95],
                    wear: 0.6,
                    worn: 0.4,
                    bleach: 0.3,
                    metal: 0.25,
                    detail_grunge: 0.615,
                    grime_saturation: -0.369,
                    grime_brightness: -0.4,
                    damage_saturation: 0.08,
                    damage_brightness: -0.124,
                    grunge_max: 0.796,
                    levels: Some([[0.2, 1.2, 0.8], [0.1, 0.9, 0.6]]),
                },
                [0.620_029, 0.330_604, 0.177_023],
            ),
            (
                Albedo {
                    colour: [0.1, 0.5, 0.2],
                    curvature: 0.3,
                    detail_luminance: 0.4,
                    grunge: [0.3, 0.5, 0.2],
                    noise: [0.5, 0.6, 0.1, 0.0],
                    surface: [0.2, 0.7],
                    wear: 0.9,
                    worn: 0.2,
                    bleach: 0.6,
                    metal: 0.0,
                    detail_grunge: 0.464,
                    grime_saturation: 0.989,
                    grime_brightness: 0.0,
                    damage_saturation: -0.2,
                    damage_brightness: 1.694,
                    grunge_max: 1.085,
                    levels: None,
                },
                [0.054_610, 0.234_254, 0.049_847],
            ),
        ];
        for (albedo, expected) in cases {
            let shaded = albedo.shade();
            for (channel, expected) in shaded.into_iter().zip(expected) {
                assert!(
                    (channel - expected).abs() < 1e-4,
                    "{shaded:?} != {expected:?}"
                );
            }
        }
    }
}
